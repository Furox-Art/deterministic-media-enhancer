//! Explicit high-precision resize path; no restoration filter or tone mapping.
use crate::media::*;
use std::collections::BTreeMap;
type Tags = BTreeMap<String, String>;
const KEYS: &[&str] = &[
    "color_range",
    "color_space",
    "color_transfer",
    "color_primaries",
    "chroma_location",
];
fn metadata(path: &str) -> Result<Tags> {
    let mut c = probe(path)?;
    c.args(["-select_streams","v:0","-show_entries","stream=pix_fmt,color_range,color_space,color_transfer,color_primaries,chroma_location:stream_side_data=side_data_type","-of","default=noprint_wrappers=1",path]);
    let data = String::from_utf8(capture(&mut c, 1024 * 1024)?)?;
    let mut tags = Tags::new();
    for line in data.lines() {
        if let Some((key, val)) = line.split_once('=') {
            if key == "side_data_type" {
                return err("Precision mode does not support stream side-data metadata");
            }
            if (key == "pix_fmt" || KEYS.contains(&key))
                && tags.insert(key.into(), val.into()).is_some()
            {
                return err("Ambiguous color metadata");
            }
        }
    }
    if !tags.contains_key("pix_fmt") {
        return err("Missing source pixel format");
    }
    Ok(tags)
}
fn format(tags: &Tags, image: bool) -> Result<String> {
    let Some(f) = tags.get("pix_fmt").map(String::as_str) else {
        return err("Missing source pixel format");
    };
    if image {
        return Ok(match f {
            "rgba64be" | "rgba64le" => "rgba64be",
            "rgb48be" | "rgb48le" => "rgb48be",
            "gray16be" | "gray16le" => "gray16be",
            "ya16be" | "ya16le" => "ya16be",
            _ => return err("Precision image requires 16-bit RGB/RGBA/gray PNG-compatible source"),
        }
        .into());
    }
    if [
        "gbrp10le",
        "gbrp12le",
        "gbrp16le",
        "gbrap10le",
        "gbrap12le",
        "gbrap16le",
        "gray10le",
        "gray12le",
        "gray16le",
    ]
    .contains(&f)
    {
        return Ok(f.into());
    }
    for prefix in ["yuv420p", "yuv422p", "yuv444p", "yuva444p"] {
        for depth in ["10le", "12le", "16le"] {
            if f == format!("{prefix}{depth}") {
                return Ok(f.into());
            }
        }
    }
    err("Precision video requires supported planar 10/12/16-bit source")
}
fn frame_side_data(path: &str) -> Result<()> {
    let mut c = probe(path)?;
    c.args([
        "-select_streams",
        "v:0",
        "-show_entries",
        "frame=side_data_list:frame_side_data=side_data_type",
        "-of",
        "default=noprint_wrappers=1",
        path,
    ]);
    let data = String::from_utf8(capture(&mut c, 16 * 1024 * 1024)?)?;
    if data.lines().any(|line| !line.trim().is_empty()) {
        return err(
            "Precision mode rejects frame side data (including mastering/HDR dynamic metadata)",
        );
    }
    Ok(())
}
pub(crate) fn digest(path: &str, pix: &str) -> Result<Vec<u8>> {
    scaled_digest(path, pix, 1)
}
pub(crate) fn scaled_digest(path: &str, pix: &str, scale: usize) -> Result<Vec<u8>> {
    let mut c = ff();
    c.arg("-noautorotate");
    input(&mut c, path)?;
    if scale > 1 {
        c.args(["-vf", &resize(scale)]);
    }
    c.args([
        "-map",
        "0:v:0",
        "-an",
        "-filter_threads",
        "1",
        "-threads",
        "1",
        "-pix_fmt",
        pix,
        "-fps_mode",
        "passthrough",
        "-c:v",
        "rawvideo",
        "-f",
        "hash",
        "-hash",
        "sha256",
        "pipe:1",
    ]);
    capture(&mut c, 1024)
}
pub fn encode_precision(path: &str, out: &str, image: bool, scale: usize) -> Result<()> {
    if !image && ext(out) != "mkv" {
        return err("Precision video output must be MKV");
    }
    let before = metadata(path)?;
    let pix = format(&before, image)?;
    frame_side_data(path)?;
    let mut c = ff();
    c.args(["-n", "-noautorotate"]);
    input(&mut c, path)?;
    c.args([
        "-map",
        "0:v:0",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-filter_threads",
        "1",
        "-threads",
        "1",
        "-flags:v",
        "+bitexact",
    ]);
    if !image {
        c.args(["-map", "0:a?"]);
    }
    if scale > 1 {
        c.args(["-vf", &resize(scale)]);
    }
    c.args(["-pix_fmt", &pix]);
    if image {
        c.args(["-frames:v", "1", "-an", "-c:v", "png"]);
    } else {
        c.args([
            "-c:v",
            "ffv1",
            "-level",
            "3",
            "-c:a",
            "flac",
            "-flags:a",
            "+bitexact",
            "-fflags",
            "+bitexact",
            "-fps_mode",
            "passthrough",
        ]);
    }
    for (key, option) in [
        ("color_range", "-color_range"),
        ("color_space", "-colorspace"),
        ("color_transfer", "-color_trc"),
        ("color_primaries", "-color_primaries"),
        ("chroma_location", "-chroma_sample_location"),
    ] {
        if let Some(val) = before.get(key) {
            if val != "unknown" && val != "unspecified" && val != "N/A" {
                // FFprobe values only, no shell interpolation.
                if !val
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                {
                    return err("Invalid color metadata");
                }
                c.args([
                    option,
                    if key == "color_space" && val == "gbr" {
                        "rgb"
                    } else {
                        val
                    },
                ]);
            }
        }
    }
    c.arg(out);
    run(&mut c)?;
    let after = metadata(out)?;
    if after.get("pix_fmt").map(String::as_str) != Some(pix.as_str()) {
        return err("Precision pixel format changed");
    }
    for key in KEYS {
        if before.get(*key) != after.get(*key) {
            return err("Precision color metadata changed");
        }
    }
    frame_side_data(out)?;
    if scale == 1 && digest(path, &pix)? != digest(out, &pix)? {
        return err("Precision decoded sample mismatch");
    }
    eprintln!(
        r#"{{"precision":"native_depth_resize","pixel_format":"{pix}","color_tags_match":true,"sample_exact":{}}}"#,
        scale == 1
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tags(pix: &str) -> Tags {
        let mut t = Tags::new();
        t.insert("pix_fmt".into(), pix.into());
        t
    }
    #[test]
    fn image_pixel_formats() {
        assert_eq!(format(&tags("rgba64le"), true).unwrap(), "rgba64be");
        assert_eq!(format(&tags("rgb48be"), true).unwrap(), "rgb48be");
        assert_eq!(format(&tags("gray16le"), true).unwrap(), "gray16be");
        assert_eq!(format(&tags("ya16be"), true).unwrap(), "ya16be");
        assert!(format(&tags("yuv420p10le"), true).is_err());
    }
    #[test]
    fn video_pixel_formats() {
        assert_eq!(format(&tags("gray10le"), false).unwrap(), "gray10le");
        assert_eq!(format(&tags("yuv422p12le"), false).unwrap(), "yuv422p12le");
        assert_eq!(format(&tags("yuv444p16le"), false).unwrap(), "yuv444p16le");
        assert_eq!(format(&tags("gbrap16le"), false).unwrap(), "gbrap16le");
        assert!(format(&tags("yuv420p"), false).is_err());
        assert!(format(&tags("rgb48be"), false).is_err());
    }
    #[cfg(unix)]
    fn metadata_output(text: &str) -> Result<Tags> {
        let script = format!("#!/bin/sh\ncat <<'DME'\n{text}DME\n");
        let shim = crate::testutil::Shim::new(&[("ffprobe", &script)]);
        metadata(shim.path().join("in.mkv").to_str().unwrap())
    }
    #[cfg(unix)]
    #[test]
    fn metadata_parsing_and_rejections() {
        let good = "pix_fmt=yuv444p16le\ncolor_range=tv\ncolor_space=bt709\n\
                    color_transfer=bt709\ncolor_primaries=bt709\nchroma_location=left\n\
                    not_a_field\n";
        let tags = metadata_output(good).unwrap();
        assert_eq!(tags.len(), 6);
        assert_eq!(tags["pix_fmt"], "yuv444p16le");
        assert_eq!(tags["chroma_location"], "left");
        let mixed = metadata_output("pix_fmt=yuv444p16le\nother_field=zzz\n").unwrap();
        assert_eq!(mixed.len(), 1);
        assert_eq!(
            metadata_output("pix_fmt=yuv444p16le\nside_data_type=Mastering display metadata\n")
                .unwrap_err()
                .to_string(),
            "Precision mode does not support stream side-data metadata"
        );
        assert_eq!(
            metadata_output("pix_fmt=yuv444p16le\npix_fmt=yuv420p10le\n")
                .unwrap_err()
                .to_string(),
            "Ambiguous color metadata"
        );
        assert_eq!(
            metadata_output("color_range=tv\n").unwrap_err().to_string(),
            "Missing source pixel format"
        );
    }
    #[cfg(unix)]
    fn encode_shims(input: &str, output: &str, ffmpeg: &str) -> crate::testutil::Shim {
        let probe = format!(
            "#!/bin/sh\ncase \"$*\" in\n  *frame=side_data_list*) exit 0 ;;\n  \
             *out.mkv*) cat <<'DME'\n{output}DME\n  ;;\n  *) cat <<'DME'\n{input}DME\n  ;;\nesac\n"
        );
        crate::testutil::Shim::new(&[("ffprobe", &probe), ("ffmpeg", ffmpeg)])
    }
    #[test]
    fn format_rejects_missing_pix_fmt() {
        assert!(format(&Tags::new(), false).is_err());
        assert!(format(&Tags::new(), true).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn precision_encode_validates_tags_and_digest() {
        const TAGS: &str = "pix_fmt=yuv444p10le\ncolor_range=tv\ncolor_space=bt709\n\
                            color_transfer=bt709\ncolor_primaries=bt709\n";
        const OK: &str = "#!/bin/sh\nexit 0\n";
        const HASH: &str = "#!/bin/sh\ncase \"$*\" in\n  *\"-f hash\"*)\n    \
                            case \"$*\" in\n      *out.mkv*) printf 'bbbb' ;;\n      *) printf 'aaaa' ;;\n    \
                            esac ;;\nesac\n";
        let shim = encode_shims(TAGS, TAGS, OK);
        encode_precision("in.mkv", "out.mkv", false, 1).unwrap();
        drop(shim);
        let shim = encode_shims(TAGS, TAGS, OK);
        encode_precision("in.mkv", "out.mkv", false, 4).unwrap();
        drop(shim);
        let bad = "pix_fmt=yuv444p10le\ncolor_space=bt709!\n";
        let shim = encode_shims(bad, bad, OK);
        assert_eq!(
            encode_precision("in.mkv", "out.mkv", false, 1)
                .unwrap_err()
                .to_string(),
            "Invalid color metadata"
        );
        drop(shim);
        let changed_pix = "pix_fmt=yuv422p10le\n";
        let shim = encode_shims(TAGS, changed_pix, OK);
        assert_eq!(
            encode_precision("in.mkv", "out.mkv", false, 1)
                .unwrap_err()
                .to_string(),
            "Precision pixel format changed"
        );
        drop(shim);
        let changed_color = TAGS.replace("color_range=tv", "color_range=pc");
        let shim = encode_shims(TAGS, &changed_color, OK);
        assert_eq!(
            encode_precision("in.mkv", "out.mkv", false, 1)
                .unwrap_err()
                .to_string(),
            "Precision color metadata changed"
        );
        drop(shim);
        let side_probe = format!(
            "#!/bin/sh\ncase \"$*\" in\n  *\"frame=side_data_list\"*) \
             printf 'side_data_type=Mastering display metadata\\n' ;;\n  \
             *) cat <<'DME'\n{TAGS}DME\n  ;;\nesac\n"
        );
        let shim = crate::testutil::Shim::new(&[("ffprobe", &side_probe), ("ffmpeg", OK)]);
        assert_eq!(
            encode_precision("in.mkv", "out.mkv", false, 1)
                .unwrap_err()
                .to_string(),
            "Precision mode rejects frame side data (including mastering/HDR dynamic metadata)"
        );
        drop(shim);
        let _shim = encode_shims(TAGS, TAGS, HASH);
        assert_eq!(
            encode_precision("in.mkv", "out.mkv", false, 1)
                .unwrap_err()
                .to_string(),
            "Precision decoded sample mismatch"
        );
    }
}
