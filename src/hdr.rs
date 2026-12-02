//! Strict static HDR10 metadata preservation for a limited lossless HEVC path.
use crate::media::*;
use std::collections::BTreeMap;
type Fields = BTreeMap<String, String>;
#[derive(Debug, Clone, PartialEq, Eq)]
struct StaticHdr {
    coords: [u32; 8],
    luminance: [u32; 2],
    light: [u32; 2],
}
fn scaled(s: &str, scale: u64, max: u64) -> Result<u32> {
    let (a, b) = s.split_once('/').ok_or("Invalid HDR rational")?;
    let a: u64 = a.parse()?;
    let b: u64 = b.parse()?;
    let p = a.checked_mul(scale).ok_or("HDR rational overflow")?;
    if b == 0 || p % b != 0 || p / b > max {
        return err("HDR value outside exact representable range");
    }
    Ok((p / b) as u32)
}
fn value<'a>(m: &'a Fields, key: &str) -> Result<&'a str> {
    m.get(key)
        .map(String::as_str)
        .ok_or_else(|| format!("Missing HDR field {key}").into())
}
fn parse_side(
    m: &Fields,
    master: &mut Option<([u32; 8], [u32; 2])>,
    light: &mut Option<[u32; 2]>,
) -> Result<()> {
    match value(m, "side_data_type")? {
        "H.26[45] User Data Unregistered SEI message" => {} // non-HDR vendor SEI explicitly not preserved
        "Mastering display metadata" => {
            let mut c = [0; 8];
            for (i, key) in [
                "green_x",
                "green_y",
                "blue_x",
                "blue_y",
                "red_x",
                "red_y",
                "white_point_x",
                "white_point_y",
            ]
            .iter()
            .enumerate()
            {
                c[i] = scaled(value(m, key)?, 50000, 50000)?
            }
            let l = [
                scaled(value(m, "max_luminance")?, 10000, u32::MAX as u64)?,
                scaled(value(m, "min_luminance")?, 10000, u32::MAX as u64)?,
            ];
            if l[0] == 0
                || l[1] >= l[0]
                || m.len() != 11
                || c.chunks_exact(2).any(|v| v[0] + v[1] > 50000)
                || master.replace((c, l)).is_some()
            {
                return err("Invalid/duplicate mastering display metadata");
            }
        }
        "Content light level metadata" => {
            let l = [
                value(m, "max_content")?.parse::<u16>()? as u32,
                value(m, "max_average")?.parse::<u16>()? as u32,
            ];
            if m.len() != 3 || l[1] > l[0] || light.replace(l).is_some() {
                return err("Invalid/duplicate content light metadata");
            }
        }
        _ => return err("Unsupported HDR side data; refusing metadata loss"),
    }
    Ok(())
}
fn parse_frames(data: &str) -> Result<(StaticHdr, usize)> {
    let (mut frame, mut side) = (false, false);
    let mut fields = Fields::new();
    let (mut master, mut light) = (None, None);
    let (mut first, mut count) = (None, 0usize);
    for line in data.lines() {
        match line {
            "[FRAME]" if !frame && !side => {
                frame = true;
                master = None;
                light = None;
            }
            "[SIDE_DATA]" if frame && !side => {
                side = true;
                fields.clear();
            }
            "[/SIDE_DATA]" if frame && side => {
                parse_side(&fields, &mut master, &mut light)?;
                side = false;
            }
            "[/FRAME]" if frame && !side => {
                let (c, l) = master.ok_or("Missing per-frame mastering metadata")?;
                let h = StaticHdr {
                    coords: c,
                    luminance: l,
                    light: light.ok_or("Missing per-frame light metadata")?,
                };
                if first.as_ref().is_some_and(|f| f != &h) {
                    return err("Changing HDR metadata is unsupported");
                }
                first = Some(h);
                count += 1;
                frame = false;
            }
            "" => {}
            _ if side => {
                let (k, v) = line.split_once('=').ok_or("Malformed HDR field")?;
                if fields.insert(k.into(), v.into()).is_some() {
                    return err("Duplicate HDR field");
                }
            }
            _ => return err("Malformed HDR frame sections"),
        }
    }
    if frame || side {
        return err("Incomplete HDR metadata");
    }
    Ok((first.ok_or("No HDR frames")?, count))
}
const STATIC_HDR_TYPES: &[&str] = &["Mastering display metadata", "Content light level metadata"];
const STATIC_HDR_FIELDS: &[&str] = &[
    "red_x",
    "red_y",
    "green_x",
    "green_y",
    "blue_x",
    "blue_y",
    "white_point_x",
    "white_point_y",
    "min_luminance",
    "max_luminance",
    "max_content",
    "max_average",
];
// Static HDR metadata is also written at track level by newer Matroska muxers;
// its values are verified per frame, so only the stream color fields are kept.
fn stream_fields(raw: &str) -> Result<Fields> {
    let mut tags = Fields::new();
    let mut static_hdr = false;
    for line in raw.lines() {
        let (k, v) = line.split_once('=').ok_or("Malformed color field")?;
        if k == "side_data_type" {
            if !STATIC_HDR_TYPES.contains(&v) {
                return err("Unsupported stream side data");
            }
            static_hdr = true;
        } else if static_hdr && STATIC_HDR_FIELDS.contains(&k) {
            continue;
        } else if tags.insert(k.into(), v.into()).is_some() {
            return err("Duplicate color field");
        }
    }
    Ok(tags)
}
fn read(path: &str) -> Result<(Fields, StaticHdr, usize)> {
    let mut p = probe(path)?;
    p.args(["-select_streams","v:0","-show_entries","stream=pix_fmt,color_range,color_space,color_transfer,color_primaries,chroma_location:stream_side_data=side_data_type","-of","default=noprint_wrappers=1",path]);
    let tags = stream_fields(&String::from_utf8(capture(&mut p, 1024 * 1024)?)?)?;
    for (k, v) in [
        ("color_range", "tv"),
        ("color_space", "bt2020nc"),
        ("color_transfer", "smpte2084"),
        ("color_primaries", "bt2020"),
    ] {
        if value(&tags, k)? != v {
            return err("HDR10 requires limited-range BT.2020 PQ");
        }
    }
    if !["yuv420p10le", "yuv422p10le", "yuv444p10le"].contains(&value(&tags, "pix_fmt")?) {
        return err("HDR10 requires planar 10-bit YUV");
    }
    let mut p = probe(path)?;
    p.args([
        "-select_streams",
        "v:0",
        "-show_entries",
        "frame=side_data_list:frame_side_data",
        "-of",
        "default",
        path,
    ]);
    let (hdr, count) = parse_frames(&String::from_utf8(capture(&mut p, 16 * 1024 * 1024)?)?)?;
    Ok((tags, hdr, count))
}
pub fn encode(path: &str, out: &str, scale: usize) -> Result<()> {
    if ext(out) != "mkv" {
        return err("HDR10 output must be MKV");
    }
    let (tags, hdr, count) = read(path)?;
    let pix = value(&tags, "pix_fmt")?;
    let [g1, g2, b1, b2, r1, r2, w1, w2] = hdr.coords;
    let [max, min] = hdr.luminance;
    let [cll, fall] = hdr.light;
    let params=format!("lossless=1:pools=none:frame-threads=1:log-level=error:asm=0:hdr10=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G({g1},{g2})B({b1},{b2})R({r1},{r2})WP({w1},{w2})L({max},{min}):max-cll={cll},{fall}");
    let mut c = ff();
    c.args(["-n", "-noautorotate"]);
    input(&mut c, path)?;
    c.args([
        "-map",
        "0:v:0",
        "-map",
        "0:a?",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-c:v",
        "libx265",
        "-pix_fmt",
        pix,
        "-x265-params",
        &params,
        "-color_range",
        "tv",
        "-colorspace",
        "bt2020nc",
        "-color_trc",
        "smpte2084",
        "-color_primaries",
        "bt2020",
        "-c:a",
        "flac",
        "-flags:a",
        "+bitexact",
        "-fflags",
        "+bitexact",
        "-fps_mode",
        "passthrough",
    ]);
    if let Some(ch) = tags.get("chroma_location") {
        if ["left", "center", "topleft", "top", "bottomleft", "bottom"].contains(&ch.as_str()) {
            c.args(["-chroma_sample_location", ch]);
        }
    }
    if scale > 1 {
        c.args(["-vf", &resize(scale)]);
    }
    c.arg(out);
    run(&mut c)?;
    if read(out)? != (tags.clone(), hdr, count) {
        return err("HDR10 output metadata mismatch");
    }
    if crate::precision::scaled_digest(path, pix, scale)? != crate::precision::digest(out, pix)? {
        return err("HDR10 decoded sample mismatch");
    }
    eprintln!(
        r#"{{"hdr10":"static_metadata","frames":{count},"sample_exact":{},"metadata_exact":true,"scaled_sample_exact":true}}"#,
        scale == 1
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rational() {
        assert_eq!(scaled("17/25", 50000, 50000).unwrap(), 34000);
        assert!(scaled("1/3", 50000, 50000).is_err());
        assert!(scaled("1/0", 50000, 50000).is_err());
        assert!(parse_frames("[FRAME]\n[/FRAME]").is_err());
    }
    #[test]
    fn stream_side_data() {
        let base = "pix_fmt=yuv420p10le\ncolor_range=tv\ncolor_space=bt2020nc\ncolor_transfer=smpte2084\ncolor_primaries=bt2020\nchroma_location=left\n";
        let track = format!("{base}side_data_type=Content light level metadata\nmax_content=1000\nmax_average=400\nside_data_type=Mastering display metadata\nred_x=17/25\nred_y=8/25\nmin_luminance=1/10000\nmax_luminance=1000/1\n");
        assert_eq!(stream_fields(base).unwrap(), stream_fields(&track).unwrap());
        assert!(stream_fields(&format!("{base}side_data_type=Spherical mapping\n")).is_err());
        assert!(stream_fields(&format!("{base}pix_fmt=yuv444p10le\n")).is_err());
    }
    const MASTER: &str = "green_x=17/25\ngreen_y=8/25\nblue_x=8/25\nblue_y=17/25\nred_x=17/25\nred_y=8/25\nwhite_point_x=3127/10000\nwhite_point_y=3290/10000\nmax_luminance=1000/1\nmin_luminance=1/10000\n";
    const LIGHT: &str = "max_content=1000\nmax_average=400\n";
    fn frame(master: &str, light: &str) -> String {
        format!(
            "[FRAME]\n[SIDE_DATA]\nside_data_type=Mastering display metadata\n{master}[/SIDE_DATA]\n[SIDE_DATA]\nside_data_type=Content light level metadata\n{light}[/SIDE_DATA]\n[/FRAME]\n"
        )
    }
    #[test]
    fn frame_parsing() {
        let (h, n) = parse_frames(&frame(MASTER, LIGHT)).unwrap();
        assert_eq!(n, 1);
        assert_eq!(h.coords[0], 34000);
        assert_eq!(h.light, [1000, 400]);
        assert_eq!(parse_frames(&frame(MASTER, LIGHT).repeat(2)).unwrap().1, 2);
        let with_sei = frame(MASTER, LIGHT).replace(
            "[/FRAME]\n",
            "[SIDE_DATA]\nside_data_type=H.26[45] User Data Unregistered SEI message\n[/SIDE_DATA]\n[/FRAME]\n",
        );
        assert_eq!(parse_frames(&with_sei).unwrap().1, 1);
        let blank = frame(MASTER, LIGHT).replace("[FRAME]\n", "[FRAME]\n\n");
        assert_eq!(parse_frames(&blank).unwrap().1, 1);
        let changed = format!(
            "{}{}",
            frame(MASTER, LIGHT),
            frame(MASTER, "max_content=900\nmax_average=400\n")
        );
        assert!(parse_frames(&changed).is_err());
        assert!(parse_frames("").is_err());
        assert!(parse_frames("[FRAME]\n").is_err());
        assert!(parse_frames("[FRAME]\n[SIDE_DATA]\n").is_err());
        let stray = frame(MASTER, LIGHT).replace("[/FRAME]\n", "[/FRAME]\nstray\n");
        assert!(parse_frames(&stray).is_err());
    }
    #[test]
    fn metadata_rejections() {
        assert!(parse_frames(&frame("green_x=17/25\n", LIGHT)).is_err());
        assert!(parse_frames(&frame(&format!("{MASTER}extra=1\n"), LIGHT)).is_err());
        assert!(parse_frames(&frame(MASTER, "max_content=400\nmax_average=500\n")).is_err());
        let spherical =
            frame(MASTER, LIGHT).replace("Content light level metadata", "Spherical mapping");
        assert!(parse_frames(&spherical).is_err());
        let dup =
            frame(MASTER, LIGHT).replace("max_average=400\n", "max_average=400\nmax_average=401\n");
        assert!(parse_frames(&dup).is_err());
        let malformed = frame(MASTER, LIGHT).replace("max_average=400\n", "max_average 400\n");
        assert!(parse_frames(&malformed).is_err());
        let double_master = frame(MASTER, LIGHT).replace(
            "[/SIDE_DATA]\n[SIDE_DATA]\nside_data_type=Content light level metadata",
            &format!("[/SIDE_DATA]\n[SIDE_DATA]\nside_data_type=Mastering display metadata\n{MASTER}[/SIDE_DATA]\n[SIDE_DATA]\nside_data_type=Content light level metadata"),
        );
        assert!(parse_frames(&double_master).is_err());
    }
    #[test]
    fn rational_edge_cases() {
        assert!(scaled("18446744073709551615/1", 50000, 50000).is_err());
        assert!(scaled("60000/1", 50000, 50000).is_err());
        assert!(scaled("abc/1", 50000, 50000).is_err());
        assert!(value(&Fields::new(), "missing").is_err());
    }
    #[cfg(unix)]
    fn encode_shims(input: &str, output: &str, ffmpeg: &str) -> crate::testutil::Shim {
        let frames = frame(MASTER, LIGHT);
        let probe = format!(
            "#!/bin/sh\ncase \"$*\" in\n  *frame=side_data_list*) cat <<'DME'\n{frames}DME\n  ;;\n  \
             *out.mkv*) cat <<'DME'\n{output}DME\n  ;;\n  *) cat <<'DME'\n{input}DME\n  ;;\nesac\n"
        );
        crate::testutil::Shim::new(&[("ffprobe", &probe), ("ffmpeg", ffmpeg)])
    }
    #[cfg(unix)]
    #[test]
    fn encode_verifies_static_metadata() {
        const STREAM: &str = "pix_fmt=yuv420p10le\ncolor_range=tv\ncolor_space=bt2020nc\n\
                              color_transfer=smpte2084\ncolor_primaries=bt2020\nchroma_location=left\n";
        const OK: &str = "#!/bin/sh\nexit 0\n";
        let shim = encode_shims(STREAM, STREAM, OK);
        encode("in.mkv", "out.mkv", 1).unwrap();
        drop(shim);
        let shim = encode_shims(STREAM, STREAM, OK);
        encode("in.mkv", "out.mkv", 2).unwrap();
        drop(shim);
        let eight = STREAM.replace("yuv420p10le", "yuv420p");
        let shim = encode_shims(&eight, &eight, OK);
        assert_eq!(
            encode("in.mkv", "out.mkv", 1).unwrap_err().to_string(),
            "HDR10 requires planar 10-bit YUV"
        );
        drop(shim);
        let odd_chroma = STREAM.replace("chroma_location=left", "chroma_location=unspecified");
        let shim = encode_shims(&odd_chroma, &odd_chroma, OK);
        encode("in.mkv", "out.mkv", 1).unwrap();
        drop(shim);
        let no_chroma = STREAM.replace("chroma_location=left\n", "");
        let shim = encode_shims(&no_chroma, &no_chroma, OK);
        encode("in.mkv", "out.mkv", 1).unwrap();
        drop(shim);
        let shim = encode_shims(STREAM, STREAM, OK);
        encode("in.mkv", "out.mkv", 2).unwrap();
        drop(shim);
        let changed = STREAM.replace("chroma_location=left", "chroma_location=center");
        let shim = encode_shims(STREAM, &changed, OK);
        assert_eq!(
            encode("in.mkv", "out.mkv", 1).unwrap_err().to_string(),
            "HDR10 output metadata mismatch"
        );
        drop(shim);
        const HASH: &str = "#!/bin/sh\ncase \"$*\" in\n  *\"-f hash\"*)\n    \
                            case \"$*\" in\n      *out.mkv*) printf 'bbbb' ;;\n      *) printf 'aaaa' ;;\n    \
                            esac ;;\nesac\n";
        let _shim = encode_shims(STREAM, STREAM, HASH);
        assert_eq!(
            encode("in.mkv", "out.mkv", 1).unwrap_err().to_string(),
            "HDR10 decoded sample mismatch"
        );
    }
}
