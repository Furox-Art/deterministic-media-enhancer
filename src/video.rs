use crate::media::*;
use std::collections::BTreeMap;
#[derive(Default, Debug)]
pub struct Timeline {
    pub width: usize,
    pub height: usize,
    pub pts: Vec<i64>,
    pub tail: i64,
}
impl Timeline {
    pub fn duration(&self) -> i64 {
        self.pts[self.pts.len() - 1] - self.pts[0] + self.tail
    }
}
pub fn timestamp(s: &str) -> Result<i64> {
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    let sec: i64 = whole.parse()?;
    if !(-1_000_000_000..=1_000_000_000).contains(&sec) || !frac.bytes().all(|b| b.is_ascii_digit())
    {
        return err("Timestamp out of range");
    }
    let frac = format!("{:0<6}", &frac[..frac.len().min(6)]).parse::<i64>()?;
    Ok(sec * 1_000_000 + if s.starts_with('-') { -frac } else { frac })
}
pub fn inspect(path: &str) -> Result<Timeline> {
    let mut c = probe(path)?;
    c.args([
        "-select_streams",
        "v:0",
        "-show_entries",
        "frame=best_effort_timestamp_time,pkt_duration_time,width,height",
        "-of",
        "compact=p=0:nk=0",
        path,
    ]);
    let data = capture(&mut c, 64 * 1024 * 1024)?;
    let raw = std::str::from_utf8(&data)?;
    let mut t = Timeline::default();
    for line in raw.lines() {
        let fields: BTreeMap<_, _> = line.split('|').filter_map(|s| s.split_once('=')).collect();
        let Some(pts) = fields.get("best_effort_timestamp_time") else {
            continue;
        };
        let pts = timestamp(pts)?;
        let w: usize = fields.get("width").ok_or("Missing width")?.parse()?;
        let h: usize = fields.get("height").ok_or("Missing height")?.parse()?;
        if w == 0 || h == 0 {
            return err("Invalid video dimensions");
        }
        if t.pts.is_empty() {
            t.width = w;
            t.height = h
        }
        if w != t.width || h != t.height {
            return err("Changing video dimensions unsupported");
        }
        if t.pts.last().is_some_and(|p| pts <= *p) {
            return err("Non-increasing video timestamps");
        }
        t.pts.push(pts);
        t.tail = match fields.get("pkt_duration_time") {
            Some(s) if *s != "N/A" => timestamp(s)?,
            _ => 0,
        };
    }
    if t.pts.is_empty() {
        return err("No decoded video frames");
    }
    if t.tail <= 0 && t.pts.len() > 1 {
        t.tail = t.pts[t.pts.len() - 1] - t.pts[t.pts.len() - 2]
    }
    if t.tail <= 0 {
        return err("Unknown final frame duration");
    }
    Ok(t)
}
pub fn cfr(t: &Timeline) -> bool {
    if t.pts.len() < 3 {
        return false;
    }
    let span = t.pts[t.pts.len() - 1] - t.pts[0];
    if span <= 0 {
        return false;
    }
    let step = span / (t.pts.len() - 1) as i64;
    (t.tail - step).abs() <= 2000 && t.pts.windows(2).all(|v| (v[1] - v[0] - step).abs() <= 2000)
}
pub fn target_frames(t: &Timeline, fps: i64) -> i64 {
    ((t.duration() as i128 * fps as i128 + 500_000) / 1_000_000) as i64
}
pub fn interpolate(t: &Timeline, fps: i64, source_rate: &str) -> Result<String> {
    if !cfr(t) || t.pts[0].abs() > 2000 || t.width < 32 || t.height < 32 {
        return err("Motion interpolation requires near-zero-start CFR video, at least 3 frames and 32x32 pixels");
    }
    let (n, d) = parse_rate(source_rate)?;
    // Rounded frame counts and quantized timestamps cannot establish the source rate.
    if !matches!(fps, 30 | 60 | 120) || (fps as i128 * d as i128) < n as i128 {
        return err("Target FPS is lower than source FPS or invalid");
    }
    let count = target_frames(t, fps);
    if count < 1 || count < t.pts.len() as i64 {
        return err("Target FPS is lower than source FPS or invalid");
    }
    Ok(format!("format=yuv444p,tpad=stop_mode=clone:stop=3,minterpolate=fps={fps}:mi_mode=mci:mc_mode=aobmc:me_mode=bilat:me=epzs:vsbmc=1:scd=fdiff:scd_threshold=10,trim=end_frame={count}"))
}
pub fn validate(a: &Timeline, b: &Timeline, scale: usize, fps: i64) -> Result<()> {
    if a.pts.is_empty() || b.pts.is_empty() {
        return err("Video timeline has no frames");
    }
    if a.width.checked_mul(scale) != Some(b.width) || a.height.checked_mul(scale) != Some(b.height)
    {
        return err("Video output dimensions mismatch");
    }
    let want = if fps > 0 {
        target_frames(a, fps)
    } else {
        a.pts.len() as i64
    };
    if b.pts.len() as i64 != want {
        return err("Video output frame count mismatch");
    }
    if (a.duration() - b.duration()).abs() > a.tail.max(b.tail) + 2000 {
        return err("Video output duration mismatch");
    }
    for (i, &p) in b.pts.iter().enumerate() {
        let expected = if fps > 0 {
            i as i64 * 1_000_000 / fps
        } else {
            a.pts[i] - a.pts[0]
        };
        if (p - b.pts[0] - expected).abs() > 2000 {
            return err("Video output timestamp cadence mismatch");
        }
    }
    Ok(())
}
pub fn report(a: &Timeline, b: &Timeline, fps: i64) -> String {
    format!(
        r#"{{"video_guard":"timeline","accepted":true,"input_frames":{},"output_frames":{},"input_duration_us":{},"output_duration_us":{},"target_fps":{fps}}}"#,
        a.pts.len(),
        b.pts.len(),
        a.duration(),
        b.duration()
    )
}
pub fn native_rate(path: &str, t: &Timeline) -> Result<String> {
    let mut c = probe(path)?;
    c.args([
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=avg_frame_rate",
        "-of",
        "csv=p=0",
        path,
    ]);
    let raw = String::from_utf8(capture(&mut c, 4096)?)?;
    let (n, d) = parse_rate(&raw)?;
    for (i, p) in t.pts.iter().enumerate() {
        let expect = (i as i128 * 1_000_000 * d as i128 / n as i128) as i64;
        if (p - t.pts[0] - expect).abs() > 2000 {
            return err("Native rate does not match timeline");
        }
    }
    Ok(format!("{n}/{d}"))
}
fn parse_rate(raw: &str) -> Result<(i64, i64)> {
    let rate = raw
        .lines()
        .next()
        .ok_or("Invalid native rate")?
        .split(',')
        .next()
        .unwrap_or("")
        .trim();
    let (n, d) = rate.split_once('/').ok_or("Invalid native rate")?;
    let n: i64 = n.parse()?;
    let d: i64 = d.parse()?;
    if n <= 0 || d <= 0 || n > 1_000_000 || d > 1_000_000 || n > 120 * d {
        return err("Unsupported native rate");
    }
    Ok((n, d))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeline() {
        let mut a = Timeline {
            width: 160,
            height: 120,
            pts: vec![0, 41667, 83333, 125000],
            tail: 41667,
        };
        assert!(cfr(&a));
        assert_eq!(target_frames(&a, 60), 10);
        let mut b = Timeline {
            width: 320,
            height: 240,
            pts: (0..10).map(|i| i * 1_000_000 / 60).collect(),
            tail: 16667,
        };
        validate(&a, &b, 2, 60).unwrap();
        let empty = Timeline::default();
        assert!(validate(&empty, &b, 2, 60).is_err());
        assert!(validate(&a, &empty, 2, 60).is_err());
        let last = b.pts.pop().unwrap();
        assert!(validate(&a, &b, 2, 60).is_err());
        b.pts.push(last);
        b.pts[4] += 9000;
        assert!(validate(&a, &b, 2, 60).is_err());
        a.pts[2] += 10000;
        assert!(!cfr(&a));
        assert!(interpolate(&a, 60, "24/1").is_err());
        assert_eq!(timestamp("-0.125000").unwrap(), -125000);
    }
    #[test]
    fn native_rate_parse() {
        assert_eq!(parse_rate("24/1\n").unwrap(), (24, 1));
        assert_eq!(parse_rate("24/1,\r\n").unwrap(), (24, 1));
        assert_eq!(parse_rate("30000/1001\r\n").unwrap(), (30000, 1001));
        assert!(parse_rate("0/0\n").is_err());
        assert!(parse_rate("121/1\n").is_err());
        assert!(parse_rate("abc/1\n").is_err());
        assert!(parse_rate("").is_err());
    }
    #[test]
    fn timestamp_edges() {
        assert_eq!(timestamp("1").unwrap(), 1_000_000);
        assert_eq!(timestamp("0.1234567").unwrap(), 123_456);
        assert_eq!(timestamp("-0.5").unwrap(), -500_000);
        assert_eq!(timestamp("1000000000").unwrap(), 1_000_000_000_000_000);
        assert!(timestamp("1000000001").is_err());
        assert!(timestamp("abc").is_err());
        assert!(timestamp("1.2x").is_err());
    }
    #[test]
    fn cfr_and_interpolate_guards() {
        let two = Timeline {
            pts: vec![0, 16667],
            ..Default::default()
        };
        assert!(!cfr(&two));
        let flat = Timeline {
            pts: vec![0, 0, 0],
            tail: 1000,
            ..Default::default()
        };
        assert!(!cfr(&flat));
        let src = Timeline {
            width: 160,
            height: 120,
            pts: vec![0, 41667, 83333, 125000],
            tail: 41667,
        };
        assert!(cfr(&src));
        assert!(interpolate(&src, 20, "24/1").is_err());
        let tiny = Timeline {
            width: 16,
            height: 120,
            pts: vec![0, 41667, 83333, 125000],
            tail: 41667,
        };
        assert!(interpolate(&tiny, 60, "24/1").is_err());
        let late = Timeline {
            width: 160,
            height: 120,
            pts: vec![3000, 46667, 88333],
            tail: 41667,
        };
        assert!(interpolate(&late, 60, "24/1").is_err());
        assert!(interpolate(&src, 60, "24/1")
            .unwrap()
            .contains("trim=end_frame=10"));
    }
    fn rate_timeline(n: i64, d: i64) -> Timeline {
        Timeline {
            width: 64,
            height: 48,
            pts: (0..3).map(|i| i * 1_000_000 * d / n).collect(),
            tail: 1_000_000 * d / n,
        }
    }
    #[test]
    fn interpolation_uses_exact_source_rate() {
        for (n, d, fps, allowed) in [
            (35, 1, 30, false),
            (24, 1, 30, true),
            (30, 1, 30, true),
            (29999, 1000, 30, true),
            (30001, 1000, 30, false),
            (30000, 1001, 30, true),
            (30030, 1001, 30, true),
            (30031, 1001, 30, false),
            (60000, 1001, 60, true),
            (60060, 1001, 60, true),
            (60061, 1001, 60, false),
            (120000, 1001, 120, true),
            (120, 1, 120, true),
            (1000000, 33334, 30, true),
            (1000000, 33333, 30, false),
        ] {
            let src = rate_timeline(n, d);
            // These short clips have enough rounded target frames even for down-conversion.
            assert!(target_frames(&src, fps) >= src.pts.len() as i64);
            let result = interpolate(&src, fps, &format!("{n}/{d}"));
            assert_eq!(result.is_ok(), allowed, "{n}/{d} -> {fps}: {result:?}");
            if !allowed {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "Target FPS is lower than source FPS or invalid"
                );
            }
        }
    }
    #[test]
    fn interpolation_rejects_invalid_rates() {
        let src = rate_timeline(30, 1);
        for fps in [i64::MIN, -1, 0, 1, 29, 31, 121, i64::MAX] {
            assert!(interpolate(&src, fps, "30/1").is_err(), "target {fps}");
        }
        for rate in [
            "",
            "30",
            "0/1",
            "-1/1",
            "30/0",
            "30/-1",
            "NaN/1",
            "121/1",
            "1000001/10000",
            "30/1000001",
        ] {
            assert!(interpolate(&src, 30, rate).is_err(), "source {rate}");
        }
    }
    #[test]
    fn interpolation_retains_frame_count_guard() {
        for step in [1, 10000] {
            let src = Timeline {
                width: 64,
                height: 48,
                pts: vec![0, step, 2 * step],
                tail: step,
            };
            // Even when the supplied rate passes, an inconsistent duration must fail.
            assert!(cfr(&src));
            assert!(target_frames(&src, 30) < src.pts.len() as i64);
            assert_eq!(
                interpolate(&src, 30, "30/1").unwrap_err().to_string(),
                "Target FPS is lower than source FPS or invalid"
            );
        }
    }
    #[test]
    fn validate_guards() {
        let a = Timeline {
            width: 160,
            height: 120,
            pts: vec![0, 33333, 66667],
            tail: 33333,
        };
        let b = Timeline {
            width: 320,
            height: 240,
            pts: vec![0, 16667, 33333, 50000, 66667, 83333],
            tail: 16667,
        };
        validate(&a, &b, 2, 60).unwrap();
        let dims = Timeline {
            width: 321,
            height: 240,
            pts: b.pts.clone(),
            tail: b.tail,
        };
        assert!(validate(&a, &dims, 2, 60).is_err());
        let mut short = b.pts.clone();
        short.pop();
        let short = Timeline {
            width: 320,
            height: 240,
            pts: short,
            tail: b.tail,
        };
        assert!(validate(&a, &short, 2, 60).is_err());
        let flat = Timeline {
            width: 320,
            height: 240,
            pts: vec![0, 1000, 2000, 3000, 4000, 5000],
            tail: 16667,
        };
        assert!(validate(&a, &flat, 2, 60).is_err());
    }
    #[cfg(unix)]
    fn probe_output(text: &str) -> crate::testutil::Shim {
        let script = format!("#!/bin/sh\ncat <<'DME'\n{text}DME\n");
        crate::testutil::Shim::new(&[("ffprobe", &script)])
    }
    #[cfg(unix)]
    #[test]
    fn inspect_parses_stream_metadata() {
        let shim = probe_output(
            "width=64|height=64\n\
             best_effort_timestamp_time=0.000000|width=64|height=64|pkt_duration_time=N/A\n\
             best_effort_timestamp_time=0.033333|width=64|height=64|pkt_duration_time=N/A\n",
        );
        let t = inspect(shim.path().join("v.mkv").to_str().unwrap()).unwrap();
        assert_eq!((t.width, t.height), (64, 64));
        assert_eq!(t.pts, vec![0, 33333]);
        assert_eq!(t.tail, 33333);
        drop(shim);
        let with_duration = probe_output(
            "best_effort_timestamp_time=0.000000|width=64|height=64|pkt_duration_time=0.040000\n",
        );
        let t = inspect(with_duration.path().join("v.mkv").to_str().unwrap()).unwrap();
        assert_eq!(t.tail, 40000);
    }
    #[cfg(unix)]
    #[test]
    fn inspect_rejects_inconsistent_streams() {
        let cases: &[(&str, &str)] = &[
            (
                "best_effort_timestamp_time=0.000000|width=0|height=64\n",
                "Invalid video dimensions",
            ),
            (
                "best_effort_timestamp_time=0.000000|width=64|height=64\n\
                 best_effort_timestamp_time=0.033333|width=65|height=64\n",
                "Changing video dimensions unsupported",
            ),
            (
                "best_effort_timestamp_time=0.060000|width=64|height=64\n\
                 best_effort_timestamp_time=0.030000|width=64|height=64\n",
                "Non-increasing video timestamps",
            ),
            ("width=64|height=64\n", "No decoded video frames"),
            (
                "best_effort_timestamp_time=0.000000|width=64|height=64|pkt_duration_time=N/A\n",
                "Unknown final frame duration",
            ),
            (
                "best_effort_timestamp_time=0.000000|height=64\n",
                "Missing width",
            ),
        ];
        for (text, message) in cases {
            let shim = probe_output(text);
            let error = inspect(shim.path().join("v.mkv").to_str().unwrap()).unwrap_err();
            assert_eq!(error.to_string(), *message);
        }
    }
    #[cfg(unix)]
    #[test]
    fn native_rate_checks_timeline_alignment() {
        let shim = probe_output("24/1\n");
        let path = shim.path().join("v.mkv");
        let path = path.to_str().unwrap();
        let good = Timeline {
            width: 64,
            height: 64,
            pts: vec![0, 41667, 83333],
            tail: 41667,
        };
        assert_eq!(native_rate(path, &good).unwrap(), "24/1");
        let bad = Timeline {
            width: 64,
            height: 64,
            pts: vec![0, 45000, 90000],
            tail: 45000,
        };
        assert_eq!(
            native_rate(path, &bad).unwrap_err().to_string(),
            "Native rate does not match timeline"
        );
    }
}
