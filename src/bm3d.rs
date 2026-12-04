//! Two-stage block matching and collaborative filtering using exact integer
//! Walsh-Hadamard transforms. A bounded BM3D variant, not the reference DCT implementation.
use crate::{
    media::*,
    video::{self, Timeline},
};
use std::{
    io::{Read, Write},
    process::Stdio,
};

const B: usize = 8;
const P: usize = B * B;
const GROUP: usize = 4;
const LIMIT: usize = 1920 * 1080;

fn round_div(x: i64, d: i64) -> i64 {
    if x < 0 {
        -((-x + d / 2) / d)
    } else {
        (x + d / 2) / d
    }
}

// Robust diagonal residual MAD, lower quartile over 32x32 tiles.
// For independent Gaussian noise the median absolute residual is ~1.349 sigma.
fn estimate(src: &[u8], w: usize, h: usize) -> i64 {
    let mut estimates = Vec::new();
    for y in (0..h).step_by(32) {
        for x in (0..w).step_by(32) {
            let mut hist = [0usize; 511];
            let mut n = 0;
            for j in (y..(y + 32).min(h).saturating_sub(1)).step_by(2) {
                for i in (x..(x + 32).min(w).saturating_sub(1)).step_by(2) {
                    let k = j * w + i;
                    let d = (src[k] as i32 - src[k + 1] as i32 - src[k + w] as i32
                        + src[k + w + 1] as i32)
                        .unsigned_abs() as usize;
                    hist[d] += 1;
                    n += 1;
                }
            }
            if n < 32 {
                continue;
            }
            let mut sum = 0;
            let mut med = 0;
            for (i, c) in hist.iter().enumerate() {
                sum += c;
                if sum * 2 >= n {
                    med = i;
                    break;
                }
            }
            estimates.push((med as i64 * 1000 + 674) / 1349);
        }
    }
    if estimates.is_empty() {
        return 0;
    }
    estimates.sort_unstable();
    estimates[estimates.len() / 4].clamp(0, 25)
}

fn hadamard(v: &mut [i64]) {
    let mut s = 1;
    while s < v.len() {
        for i in (0..v.len()).step_by(2 * s) {
            for j in 0..s {
                let a = v[i + j];
                let b = v[i + j + s];
                v[i + j] = a + b;
                v[i + j + s] = a - b;
            }
        }
        s *= 2;
    }
}

fn starts(n: usize) -> Vec<usize> {
    let mut v: Vec<_> = (0..=n - B).step_by(4).collect();
    if v.last() != Some(&(n - B)) {
        v.push(n - B)
    }
    v
}

fn matching(
    guide: &[u8],
    w: usize,
    h: usize,
    x: usize,
    y: usize,
    sigma: i64,
    final_pass: bool,
) -> Vec<(usize, usize)> {
    let mut ranked = Vec::with_capacity(25);
    let limit = P as i64 * sigma * sigma * if final_pass { 3 } else { 5 };
    // Fixed grid and lexicographic tie breaks. Always retain the reference block.
    for dy in [-8isize, -4, 0, 4, 8] {
        for dx in [-8isize, -4, 0, 4, 8] {
            let xx = (x as isize + dx).clamp(0, (w - B) as isize) as usize;
            let yy = (y as isize + dy).clamp(0, (h - B) as isize) as usize;
            if (xx, yy) == (x, y) || ranked.iter().any(|&(_, a, b)| a == xx && b == yy) {
                continue;
            }
            let mut d = 0i64;
            for j in 0..B {
                for i in 0..B {
                    let z = guide[(y + j) * w + x + i] as i64 - guide[(yy + j) * w + xx + i] as i64;
                    d += z * z;
                }
            }
            if d <= limit {
                ranked.push((d, xx, yy))
            }
        }
    }
    ranked.sort_unstable();
    let mut group = vec![(x, y)];
    let n = (ranked.len() + 1).min(GROUP);
    let n = if n >= 4 {
        4
    } else if n >= 2 {
        2
    } else {
        1
    };
    group.extend(ranked.into_iter().take(n - 1).map(|(_, x, y)| (x, y)));
    group
}

fn transform(src: &[u8], w: usize, group: &[(usize, usize)]) -> Vec<i64> {
    let mut v = Vec::with_capacity(group.len() * P);
    for &(x, y) in group {
        for j in 0..B {
            for i in 0..B {
                v.push(src[(y + j) * w + x + i] as i64)
            }
        }
    }
    // Flattened separable spatial and group transform, self-inverse up to N.
    hadamard(&mut v);
    v
}

fn pass(src: &[u8], guide: &[u8], w: usize, h: usize, sigma: i64, final_pass: bool) -> Vec<u8> {
    let mut accum = vec![0i64; w * h];
    let mut weights = vec![0i64; w * h];
    let xs = starts(w);
    let ys = starts(h);
    for &y in &ys {
        for &x in &xs {
            let group = matching(guide, w, h, x, y, sigma, final_pass);
            let n = (group.len() * P) as i64;
            let var = n * sigma * sigma;
            let mut v = transform(src, w, &group);
            let weight = if final_pass {
                let pilot = transform(guide, w, &group);
                let mut gain2 = 0i64;
                for (z, b) in v.iter_mut().zip(pilot) {
                    let power = b * b;
                    let gain = (power * 1024 + (power + var) / 2) / (power + var);
                    *z = round_div(*z * gain, 1024);
                    gain2 += gain * gain;
                }
                (n * 1024 * 1024 * 16 / gain2.max(1)).clamp(1, 1024)
            } else {
                let mut kept = 0;
                for z in &mut v {
                    if *z * *z * 100 < 729 * var {
                        *z = 0
                    } else {
                        kept += 1
                    }
                }
                (n * 16 / kept.max(1)).clamp(1, 1024)
            };
            hadamard(&mut v);
            for (k, &(xx, yy)) in group.iter().enumerate() {
                for j in 0..B {
                    for i in 0..B {
                        let idx = (yy + j) * w + xx + i;
                        // Separable integer taper avoids visible patch boundaries.
                        let taper = (i + 1).min(B - i) * (j + 1).min(B - j);
                        let a = weight * taper as i64;
                        accum[idx] += round_div(v[k * P + j * B + i], n).clamp(0, 255) * a;
                        weights[idx] += a;
                    }
                }
            }
        }
    }
    // Every pixel lies under at least one grid tile, so weights are positive;
    // keeping the source where a weight is absent makes that invariant explicit.
    combine(src, &accum, &weights)
}

fn combine(src: &[u8], accum: &[i64], weights: &[i64]) -> Vec<u8> {
    let mut out = src.to_vec();
    for (o, (&a, &b)) in out.iter_mut().zip(accum.iter().zip(weights)) {
        if b > 0 {
            *o = round_div(a, b).clamp(0, 255) as u8
        }
    }
    out
}
pub fn restore(src: &[u8], w: usize, h: usize) -> Result<(Vec<u8>, i64)> {
    if w < 32 || h < 32 || w.checked_mul(h) != Some(src.len()) || src.len() > LIMIT {
        return err("Native BM3D requires 32x32 minimum and at most 2073600 source pixels");
    }
    let sigma = estimate(src, w, h);
    if sigma < 2 {
        return Ok((src.to_vec(), sigma));
    }
    let basic = pass(src, src, w, h, sigma, false);
    Ok((pass(src, &basic, w, h, sigma, true), sigma))
}

pub fn soften(src: &[u8], filtered: &[u8]) -> Vec<u8> {
    src.iter()
        .zip(filtered)
        .map(|(&a, &b)| (a as u16 + b as u16).div_ceil(2) as u8)
        .collect()
}

/// Read one length-prefixed frame body: one lead byte then the remainder.
fn read_frame(r: &mut impl Read, buffer: &mut [u8]) -> Result<bool> {
    loop {
        match r.read(&mut buffer[..1]) {
            Ok(0) => return Ok(false),
            Ok(_) => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e.into()),
        }
    }
    r.read_exact(&mut buffer[1..])?;
    Ok(true)
}

/// One native BM3D-family encode request. Geometry, timeline and rate travel
/// together so the entry point keeps a single argument.
pub struct NativeJob<'a> {
    pub path: &'a str,
    pub out: &'a str,
    pub w: usize,
    pub h: usize,
    pub timeline: Option<&'a Timeline>,
    pub scale: usize,
    pub fps: i64,
    pub preset: &'a str,
}

pub fn encode_native(job: NativeJob<'_>) -> Result<()> {
    let NativeJob {
        path,
        out,
        w,
        h,
        timeline: t,
        scale,
        fps,
        preset,
    } = job;
    let n = w.checked_mul(h).ok_or("Pixel count overflow")?;
    if w < 32 || h < 32 || n > LIMIT {
        return err("Native BM3D requires 32x32 minimum and at most 2073600 source pixels");
    }
    let rate = if let Some(t) = t {
        if !video::cfr(t) || t.pts[0].abs() > 2000 {
            return err("Native BM3D video requires near-zero-start CFR");
        }
        video::native_rate(path, t)?
    } else {
        "1".into()
    };
    let mut enc = ff();
    enc.arg("-n").args([
        "-f",
        "rawvideo",
        "-pixel_format",
        "yuv444p",
        "-video_size",
        &format!("{w}x{h}"),
        "-framerate",
        &rate,
        "-i",
        "pipe:0",
    ]);
    if t.is_some() {
        enc.args(["-threads", "1"]);
        input(&mut enc, path)?
    }
    enc.args(["-map", "0:v:0"]);
    if t.is_some() {
        enc.args(["-map", "1:a?"]);
    }
    let mut chain = resize(scale);
    if fps > 0 {
        chain = format!(
            "{},{}",
            video::interpolate(t.ok_or("Video required")?, fps, &rate)?,
            chain
        )
    }
    enc.args(["-vf", &chain]);
    encoding(&mut enc, out, t.is_none());
    let mut writer = ChildGuard(enc.stdin(Stdio::piped()).spawn()?);
    let mut dst = writer.0.stdin.take().ok_or("Missing encoder stdin")?;
    let mut dec = ff();
    if t.is_some() {
        dec.arg("-noautorotate");
    }
    input(&mut dec, path)?;
    dec.args([
        "-map",
        "0:v:0",
        "-an",
        "-filter_threads",
        "1",
        "-threads",
        "1",
        "-pix_fmt",
        "yuv444p",
        "-fps_mode",
        "passthrough",
    ]);
    if t.is_none() {
        dec.args(["-frames:v", "1"]);
    }
    dec.args(["-f", "rawvideo", "pipe:1"]);
    let mut reader = ChildGuard(dec.stdout(Stdio::piped()).spawn()?);
    let mut src = reader.0.stdout.take().ok_or("Missing decoder stdout")?;
    let mut buffer = vec![0; n * 3];
    let mut frames = 0u64;
    let mut processed = 0u64;
    let mut sigma_sum = 0i64;
    loop {
        if !read_frame(&mut src, &mut buffer)? {
            break;
        }
        let (restored, sigma) = if matches!(preset, "bm3d" | "bm3d-soft") {
            let (p, s) = restore(&buffer[..n], w, h)?;
            (
                if preset == "bm3d-soft" {
                    soften(&buffer[..n], &p)
                } else {
                    p
                },
                s,
            )
        } else {
            if preset == "blind" {
                crate::blind::blind(&buffer[..n], w, h)?
            } else {
                crate::direction::restore(&buffer[..n], w, h)?
            }
        };
        buffer[..n].copy_from_slice(&restored);
        dst.write_all(&buffer)?;
        frames += 1;
        sigma_sum += sigma;
        if sigma
            >= if matches!(preset, "bm3d" | "bm3d-soft") {
                2
            } else {
                1
            }
        {
            processed += 1
        }
    }
    drop(src);
    drop(dst);
    if !reader.0.wait()?.success()
        || !writer.0.wait()?.success()
        || frames != t.map_or(1, |v| v.pts.len() as u64)
    {
        return err("Native BM3D encode failed or frame count differs");
    }
    if matches!(preset, "bm3d" | "bm3d-soft") {
        let strength = if preset == "bm3d-soft" { 50 } else { 100 };
        eprintln!(
            r#"{{"bm3d":"integer_wht_two_stage","frames":{frames},"processed_frames":{processed},"sigma_sum":{sigma_sum},"strength_percent":{strength}}}"#
        );
    } else {
        eprintln!(
            r#"{{"deconvolution":"{preset}","frames":{frames},"processed_frames":{processed},"kernel_id_sum":{sigma_sum}}}"#
        );
    }
    Ok(())
}

// Portable integer-only fixture: no floating point, codecs or random library.
pub fn fixture() -> Result<Vec<u8>> {
    let mut seed = 9u32;
    let mut pixels = Vec::with_capacity(64 * 64);
    for y in 0..64 {
        for x in 0..64 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let v = 64 + x * 2 + (y / 16) * 8 + ((seed >> 24) % 25) as i32 - 12;
            pixels.push(v.clamp(0, 255) as u8);
        }
    }
    Ok(restore(&pixels, 64, 64)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transform_is_exact() {
        let mut v: Vec<i64> = (0..256).map(|x| x - 128).collect();
        let original = v.clone();
        hadamard(&mut v);
        hadamard(&mut v);
        assert_eq!(v, original.iter().map(|x| x * 256).collect::<Vec<_>>());
    }
    #[test]
    fn flat_identity() {
        let f = vec![123; 64 * 64];
        let (out, sigma) = restore(&f, 64, 64).unwrap();
        assert_eq!(out, f);
        assert_eq!(sigma, 0)
    }
    #[test]
    fn integer_noise_reduction() {
        let w = 64;
        let h = 64;
        let refp: Vec<_> = (0..w * h)
            .map(|i| if i % w < 32 { 80u8 } else { 160u8 })
            .collect();
        let mut seed = 9u32;
        let noisy: Vec<_> = refp
            .iter()
            .map(|&x| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                (x as i32 + ((seed >> 24) % 25) as i32 - 12).clamp(0, 255) as u8
            })
            .collect();
        let (out, sigma) = restore(&noisy, w, h).unwrap();
        assert!(sigma >= 2);
        let sse = |p: &[u8]| {
            p.iter()
                .zip(&refp)
                .map(|(&a, &b)| (a as i64 - b as i64).pow(2))
                .sum::<i64>()
        };
        assert!(sse(&out) < sse(&noisy));
        assert_eq!(out, restore(&noisy, w, h).unwrap().0);
    }
    #[test]
    fn estimate_small_and_starts() {
        assert_eq!(estimate(&[9u8; 64], 8, 8), 0);
        assert_eq!(starts(32), [0usize, 4, 8, 12, 16, 20, 24]);
        let unaligned = starts(33);
        assert_eq!(unaligned.len(), 8);
        assert_eq!(*unaligned.last().unwrap(), 25);
    }
    #[test]
    fn size_and_mode_guards() {
        assert!(restore(&vec![0u8; 31 * 32], 31, 32).is_err());
        assert!(restore(&[0u8; 100], 32, 32).is_err());
        assert!(restore(&[0u8; 42], 6, 7).is_err());
        let flat = vec![128u8; 32 * 32];
        assert_eq!(restore(&flat, 32, 32).unwrap(), (flat.clone(), 0));
        assert!(encode_native(NativeJob {
            path: "in.png",
            out: "out.png",
            w: 31,
            h: 32,
            timeline: None,
            scale: 2,
            fps: 0,
            preset: "bm3d"
        })
        .is_err());
        let short = crate::video::Timeline {
            width: 64,
            height: 64,
            pts: vec![0, 16667],
            tail: 16667,
        };
        assert!(encode_native(NativeJob {
            path: "in.mkv",
            out: "out.mkv",
            w: 64,
            h: 64,
            timeline: Some(&short),
            scale: 2,
            fps: 0,
            preset: "bm3d"
        })
        .is_err());
        let late = crate::video::Timeline {
            width: 64,
            height: 64,
            pts: vec![3000, 19667, 36333],
            tail: 16667,
        };
        assert!(encode_native(NativeJob {
            path: "in.mkv",
            out: "out.mkv",
            w: 64,
            h: 64,
            timeline: Some(&late),
            scale: 2,
            fps: 0,
            preset: "bm3d"
        })
        .is_err());
    }
    #[test]
    fn fixture_is_portable_and_deterministic() {
        let a = fixture().unwrap();
        assert_eq!(a.len(), 64 * 64);
        assert_eq!(a, fixture().unwrap());
    }
    struct Flaky {
        data: Vec<u8>,
        pos: usize,
        interrupted: bool,
    }
    impl Read for Flaky {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted));
            }
            let n = buf.len().min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }
    struct Failing;
    impl Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from(std::io::ErrorKind::Other))
        }
    }
    #[test]
    fn frame_read_handles_interrupts_errors_and_eof() {
        let mut buffer = [0u8; 4];
        let mut flaky = Flaky {
            data: vec![1, 2, 3, 4],
            pos: 0,
            interrupted: false,
        };
        assert!(read_frame(&mut flaky, &mut buffer).unwrap());
        assert_eq!(buffer, [1, 2, 3, 4]);
        assert!(!read_frame(&mut flaky, &mut buffer).unwrap());
        assert!(read_frame(&mut Failing, &mut buffer).is_err());
        let mut empty: &[u8] = &[];
        assert!(!read_frame(&mut empty, &mut buffer).unwrap());
        let mut short: &[u8] = &[9, 1];
        assert!(read_frame(&mut short, &mut buffer).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn native_encode_counts_frames_and_errors() {
        let script = |bytes: usize| {
            format!(
                "#!/bin/sh\ncase \" $* \" in\n  *\" pipe:0 \"*) cat >/dev/null; exit 0 ;;\n  \
                 *\" pipe:1 \"*) head -c {bytes} /dev/zero ;;\nesac\n"
            )
        };
        let shim = crate::testutil::Shim::new(&[("ffmpeg", &script(6144))]);
        let base = shim.path().join("in.png");
        let out = shim.path().join("out.png");
        let error = encode_native(NativeJob {
            path: base.to_str().unwrap(),
            out: out.to_str().unwrap(),
            w: 32,
            h: 32,
            timeline: None,
            scale: 2,
            fps: 0,
            preset: "bm3d",
        })
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Native BM3D encode failed or frame count differs"
        );
        drop(shim);
        let shim = crate::testutil::Shim::new(&[("ffmpeg", &script(3072))]);
        let base = shim.path().join("in.png");
        let out = shim.path().join("out.png");
        encode_native(NativeJob {
            path: base.to_str().unwrap(),
            out: out.to_str().unwrap(),
            w: 32,
            h: 32,
            timeline: None,
            scale: 2,
            fps: 0,
            preset: "bm3d",
        })
        .unwrap();
    }
    #[test]
    fn combine_keeps_uncovered_pixels() {
        assert_eq!(combine(&[5, 7, 9], &[0, 12, 0], &[0, 2, 0]), vec![5, 6, 9]);
        assert_eq!(combine(&[200], &[900], &[4]), vec![225]);
    }
    #[cfg(unix)]
    #[test]
    fn native_video_rejects_lower_target_fps_before_encoding() {
        let script = "#!/bin/sh\nprintf invoked > \"$(dirname \"$0\")/ffmpeg-called\"\nexit 1\n";
        let probe = "#!/bin/sh\nprintf '35/1\\n'\n";
        let shim = crate::testutil::Shim::new(&[("ffmpeg", script), ("ffprobe", probe)]);
        let base = shim.path().join("in.mkv");
        let out = shim.path().join("out.mkv");
        let timeline = crate::video::Timeline {
            width: 32,
            height: 32,
            pts: vec![0, 28571, 57142],
            tail: 28571,
        };
        let error = encode_native(NativeJob {
            path: base.to_str().unwrap(),
            out: out.to_str().unwrap(),
            w: 32,
            h: 32,
            timeline: Some(&timeline),
            scale: 1,
            fps: 30,
            preset: "bm3d",
        })
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Target FPS is lower than source FPS or invalid"
        );
        assert!(!out.exists());
        assert!(!shim.path().join("ffmpeg-called").exists());
    }
    #[cfg(unix)]
    #[test]
    fn native_video_encode_interpolates_to_target_fps() {
        let script = "#!/bin/sh\ncase \" $* \" in\n  *\" pipe:0 \"*) cat >/dev/null; exit 0 ;;\n  \
                      *\" pipe:1 \"*) head -c 9216 /dev/zero ;;\nesac\n";
        let probe = "#!/bin/sh\ncase \"$*\" in\n  *avg_frame_rate*) printf '60/1\\n' ;;\nesac\n";
        let shim = crate::testutil::Shim::new(&[("ffmpeg", script), ("ffprobe", probe)]);
        let base = shim.path().join("in.mkv");
        let out = shim.path().join("out.mkv");
        let timeline = crate::video::Timeline {
            width: 32,
            height: 32,
            pts: vec![0, 16667, 33333],
            tail: 16667,
        };
        encode_native(NativeJob {
            path: base.to_str().unwrap(),
            out: out.to_str().unwrap(),
            w: 32,
            h: 32,
            timeline: Some(&timeline),
            scale: 2,
            fps: 60,
            preset: "blind",
        })
        .unwrap();
    }
}
