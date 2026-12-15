use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub fn err<T>(s: &str) -> Result<T> {
    Err(s.to_owned().into())
}
pub fn ext(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}
pub fn still(path: &str) -> bool {
    matches!(
        ext(path).as_str(),
        "png" | "jpg" | "jpeg" | "bmp" | "tif" | "tiff" | "webp"
    )
}
pub fn formats(path: &str) -> Result<&'static str> {
    Ok(match ext(path).as_str() {
        "png" => "png_pipe",
        "jpg" | "jpeg" => "jpeg_pipe",
        "bmp" => "bmp_pipe",
        "tif" | "tiff" => "tiff_pipe",
        "webp" => "webp_pipe",
        "mkv" | "webm" => "matroska,webm",
        "mp4" | "mov" => "mov,mp4,m4a,3gp,3g2,mj2",
        "avi" => "avi",
        _ => return err("Unsupported input demuxer"),
    })
}
pub fn ff() -> Command {
    let mut c = Command::new("ffmpeg");
    c.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-xerror",
        "-cpuflags",
        "0",
        "-threads",
        "1",
        "-fflags",
        "+bitexact",
    ])
    .stdin(Stdio::null());
    c
}
pub fn input(c: &mut Command, path: &str) -> Result<()> {
    c.args([
        "-protocol_whitelist",
        "file,pipe",
        "-format_whitelist",
        formats(path)?,
        "-i",
        path,
    ]);
    Ok(())
}
pub fn probe(path: &str) -> Result<Command> {
    let mut c = Command::new("ffprobe");
    c.args([
        "-v",
        "error",
        "-protocol_whitelist",
        "file,pipe",
        "-format_whitelist",
        formats(path)?,
        "-threads",
        "1",
    ]);
    Ok(c)
}
pub fn run(c: &mut Command) -> Result<()> {
    if !c.status()?.success() {
        return err("Media subprocess failed");
    }
    Ok(())
}
pub fn capture(c: &mut Command, limit: usize) -> Result<Vec<u8>> {
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::inherit()).spawn()?;
    let mut data = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or("Missing stdout")?
        .take(limit as u64 + 1)
        .read_to_end(&mut data);
    if read.is_err() || data.len() > limit {
        let _ = child.kill();
        let _ = child.wait();
        return err("Media capture limit or read failure");
    }
    if !child.wait()?.success() {
        return err("Analysis decode failed");
    }
    Ok(data)
}
pub struct ChildGuard(pub Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
#[derive(Clone, Debug)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<u8>,
}
pub const MAX_PIXELS: usize = 64 * 1024 * 1024;
fn token<'a>(data: &'a [u8], p: &mut usize) -> Result<&'a str> {
    while *p < data.len() && data[*p].is_ascii_whitespace() {
        *p += 1
    }
    let start = *p;
    while *p < data.len() && !data[*p].is_ascii_whitespace() {
        *p += 1
    }
    Ok(std::str::from_utf8(&data[start..*p])?)
}
pub fn pgm(data: &[u8], max_dim: usize, max_pixels: usize) -> Result<Vec<Frame>> {
    let mut frames = Vec::new();
    let mut p = 0;
    while p < data.len() {
        if token(data, &mut p)? != "P5" {
            return err("Invalid PGM frame");
        }
        let w: usize = token(data, &mut p)?.parse()?;
        let h: usize = token(data, &mut p)?.parse()?;
        if token(data, &mut p)? != "255"
            || w == 0
            || h == 0
            || w > max_dim
            || h > max_dim
            || data.get(p) != Some(&b'\n')
        {
            return err("Invalid PGM header");
        }
        p += 1;
        let n = w.checked_mul(h).ok_or("Pixel count overflow")?;
        if n > max_pixels || n > data.len() - p {
            return err("PGM exceeds limit or truncated");
        }
        frames.push(Frame {
            w,
            h,
            pixels: data[p..p + n].to_vec(),
        });
        p += n;
    }
    if frames.is_empty() {
        return err("No decoded frames");
    }
    Ok(frames)
}
pub fn samples(path: &str, still: bool, size: usize, count: usize) -> Result<Vec<Frame>> {
    let mut vf = if still {
        String::new()
    } else {
        r"select=not(mod(n\,15)),".into()
    };
    vf += &format!(
        r"crop=min(iw\,{size}):min(ih\,{size}):trunc((iw-ow)/16)*8:trunc((ih-oh)/16)*8:exact=1"
    );
    vf += ",format=gray";
    let mut c = ff();
    c.args(["-t", "10"]);
    input(&mut c, path)?;
    c.args([
        "-map",
        "0:v:0",
        "-filter_threads",
        "1",
        "-vf",
        &vf,
        "-frames:v",
        &if still { 1 } else { count }.to_string(),
        "-fps_mode",
        "passthrough",
        "-threads",
        "1",
        "-c:v",
        "pgm",
        "-f",
        "image2pipe",
        "pipe:1",
    ]);
    pgm(&capture(&mut c, 4 * 1024 * 1024)?, size, size * size)
}
/// Decode the source once and run every candidate chain over the same
/// frames via a filter-graph split, so candidate scoring cannot diverge
/// through repeated demux/decode variance and costs one decode total.
pub fn candidate_samples(
    path: &str,
    still: bool,
    size: usize,
    count: usize,
    chains: &[String],
) -> Result<Vec<Vec<Frame>>> {
    if chains.is_empty() {
        return err("No candidate chains");
    }
    let stage = Stage::new(&std::env::temp_dir().join("dme-optimize.bin"))?;
    let mut graph = String::from("[0:v]");
    if !still {
        graph += r"select=not(mod(n\,15)),";
    }
    graph += &format!(
        r"crop=min(iw\,{size}):min(ih\,{size}):trunc((iw-ow)/16)*8:trunc((ih-oh)/16)*8:exact=1,split={}",
        chains.len()
    );
    for i in 0..chains.len() {
        graph += &format!("[b{i}]");
    }
    graph += ";";
    for (i, chain) in chains.iter().enumerate() {
        graph += &format!("[b{i}]");
        if !chain.is_empty() {
            graph += chain;
            graph += ",";
        }
        graph += &format!("format=gray[o{i}];");
    }
    graph.pop();
    let mut c = ff();
    c.args(["-t", "10"]);
    input(&mut c, path)?;
    c.args(["-filter_complex", &graph, "-filter_threads", "1"]);
    for i in 0..chains.len() {
        c.args([
            "-map",
            &format!("[o{i}]"),
            "-frames:v",
            &if still { 1 } else { count }.to_string(),
            "-fps_mode",
            "passthrough",
            "-threads",
            "1",
            "-c:v",
            "pgm",
            "-f",
            "image2pipe",
            &stage.file(&format!("branch{i}.pgm"))?,
        ]);
    }
    run(&mut c)?;
    let mut results = Vec::with_capacity(chains.len());
    for i in 0..chains.len() {
        let data = fs::read(stage.file(&format!("branch{i}.pgm"))?)?;
        if data.len() > 4 * 1024 * 1024 {
            return err("Media capture limit or read failure");
        }
        results.push(pgm(&data, size, size * size)?);
    }
    Ok(results)
}
pub fn full(path: &str) -> Result<Frame> {
    let mut c = ff();
    c.args(["-max_pixels", "67108864"]);
    input(&mut c, path)?;
    c.args([
        "-map",
        "0:v:0",
        "-filter_threads",
        "1",
        "-vf",
        "format=gray",
        "-frames:v",
        "1",
        "-threads",
        "1",
        "-c:v",
        "pgm",
        "-f",
        "image2pipe",
        "pipe:1",
    ]);
    let mut f = pgm(&capture(&mut c, MAX_PIXELS + 1024)?, MAX_PIXELS, MAX_PIXELS)?;
    if f.len() != 1 {
        return err("Expected one image frame");
    }
    Ok(f.remove(0))
}
#[cfg(unix)]
fn private_dir(p: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new().mode(0o700).create(p)
}
#[cfg(not(unix))]
fn private_dir(p: &Path) -> io::Result<()> {
    fs::DirBuilder::new().create(p)
}
static SEQ: AtomicU64 = AtomicU64::new(0);
pub struct Stage(pub PathBuf);
impl Stage {
    pub fn new(output: &Path) -> Result<Self> {
        let parent = output.parent().ok_or("Missing output parent")?;
        for _ in 0..1024 {
            let seq = SEQ.fetch_add(1, Ordering::Relaxed);
            let p = parent.join(format!(".dme-stage-{}-{seq}", std::process::id()));
            match private_dir(&p) {
                Ok(()) => return Ok(Self(p)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        err("Cannot create private staging directory")
    }
    pub fn file(&self, name: &str) -> Result<String> {
        Ok(self.0.join(name).to_str().ok_or("Non-UTF8 path")?.into())
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
pub fn resize(scale: usize) -> String {
    format!("scale=iw*{scale}:ih*{scale}:flags=lanczos+accurate_rnd+bitexact")
}
pub const REGIONAL: &str = "format=yuv444p,smartblur=lr=1.2:ls=0.65:lt=8:cr=0.8:cs=0.4:ct=6";
pub const DEBLUR:&str="format=yuv444p,convolution=0m='-1 -2 -1 -2 44 -2 -1 -2 -1':0rdiv=0.03125,unsharp=7:7:0.12:5:5:0";
pub const WAVELET:&str="format=yuv444p,vaguedenoiser=threshold=2:method=garrote:nsteps=3:percent=75:planes=1:type=universal";
pub const PATCH:&str="format=yuv444p,bm3d=sigma=48:block=8:bstep=4:group=1:range=9:mstep=2:thmse=0:estim=basic:planes=1";
pub const TEMPORAL: &str =
    "format=yuv444p,atadenoise=0a=0.015:0b=0.03:1a=0.012:1b=0.025:2a=0.012:2b=0.025:s=5:a=s";
pub const STABILIZE: &str =
    "format=yuv444p,deshake=rx=16:ry=16:edge=mirror:blocksize=8:contrast=80:search=exhaustive";
pub fn encoding(c: &mut Command, out: &str, image: bool) {
    c.args([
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
    if image {
        c.args([
            "-frames:v",
            "1",
            "-an",
            "-c:v",
            "png",
            "-pix_fmt",
            "rgba64be",
        ]);
    } else if ext(out) == "mkv" {
        c.args([
            "-c:v",
            "ffv1",
            "-level",
            "3",
            "-pix_fmt",
            "yuv444p16le",
            "-c:a",
            "flac",
            "-flags:a",
            "+bitexact",
            "-fflags",
            "+bitexact",
        ]);
    } else {
        c.args([
            "-c:v",
            "libx264",
            "-preset",
            "slow",
            "-crf",
            "16",
            "-pix_fmt",
            "yuv444p",
            "-x264-params",
            "threads=1:lookahead-threads=1:asm=0",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-flags:a",
            "+bitexact",
            "-fflags",
            "+bitexact",
        ]);
    }
    if !image {
        c.args(["-fps_mode", "passthrough"]);
    }
    c.arg(out);
}
pub fn encode(path: &str, out: &str, chain: &str, image: bool) -> Result<()> {
    let mut c = ff();
    c.arg("-n");
    if !image {
        c.arg("-noautorotate");
    }
    input(&mut c, path)?;
    c.args(["-map", "0:v:0"]);
    if !image {
        c.args(["-map", "0:a?"]);
    }
    c.args(["-vf", chain]);
    encoding(&mut c, out, image);
    run(&mut c)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(c: &Command) -> Vec<String> {
        c.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }
    fn frame_bytes(w: usize, h: usize, fill: u8) -> Vec<u8> {
        let mut v = format!("P5\n{w} {h}\n255\n").into_bytes();
        v.extend_from_slice(&vec![fill; w * h]);
        v
    }
    #[test]
    fn extension_and_format_table() {
        assert_eq!(ext("clip.MP4"), "mp4");
        assert_eq!(ext("noext"), "");
        assert!(still("a.png") && still("a.JPEG") && !still("a.mkv"));
        assert_eq!(formats("a.png").unwrap(), "png_pipe");
        assert_eq!(formats("a.jpeg").unwrap(), "jpeg_pipe");
        assert_eq!(formats("a.bmp").unwrap(), "bmp_pipe");
        assert_eq!(formats("a.tif").unwrap(), "tiff_pipe");
        assert_eq!(formats("a.webp").unwrap(), "webp_pipe");
        assert_eq!(formats("a.webm").unwrap(), "matroska,webm");
        assert_eq!(formats("a.mov").unwrap(), "mov,mp4,m4a,3gp,3g2,mj2");
        assert_eq!(formats("a.avi").unwrap(), "avi");
        assert!(formats("a.xyz").is_err());
        assert!(formats("a").is_err());
        assert_eq!(
            resize(8),
            "scale=iw*8:ih*8:flags=lanczos+accurate_rnd+bitexact"
        );
    }
    #[test]
    fn subprocess_command_builders() {
        let mut c = ff();
        input(&mut c, "in.mkv").unwrap();
        let a = args(&c);
        assert!(a.contains(&"matroska,webm".to_string()));
        assert_eq!(a.last().map(String::as_str), Some("in.mkv"));
        assert!(input(&mut ff(), "in.xyz").is_err());
        let p = probe("v.mp4").unwrap();
        assert!(p.get_program().to_string_lossy().contains("ffprobe"));
        assert!(probe("v.xyz").is_err());
        let mut img = Command::new("encode");
        encoding(&mut img, "out.png", true);
        let a = args(&img);
        assert!(a.contains(&"rgba64be".to_string()));
        assert!(!a.contains(&"-fps_mode".to_string()));
        let mut mkv = Command::new("encode");
        encoding(&mut mkv, "out.mkv", false);
        let a = args(&mkv);
        assert!(a.contains(&"ffv1".to_string()) && a.contains(&"flac".to_string()));
        assert!(a.contains(&"-fps_mode".to_string()));
        let mut mp4 = Command::new("encode");
        encoding(&mut mp4, "out.mp4", false);
        assert!(args(&mp4).contains(&"libx264".to_string()));
    }
    #[test]
    fn pgm_frames_and_limits() {
        let one = frame_bytes(4, 3, 7);
        let f = pgm(&one, 8, 64).unwrap();
        assert_eq!((f[0].w, f[0].h), (4, 3));
        assert!(f[0].pixels.iter().all(|&p| p == 7));
        let two = [frame_bytes(2, 2, 1), frame_bytes(2, 2, 2)].concat();
        assert_eq!(pgm(&two, 8, 64).unwrap().len(), 2);
        assert!(pgm(b"", 8, 64).is_err());
        assert!(pgm(b"P6\n2 2\n255\nabcd", 8, 64).is_err());
        assert!(pgm(b"P5\n0 2\n255\nab", 8, 64).is_err());
        assert!(pgm(b"P5\n9 2\n255\nab", 8, 64).is_err());
        assert!(pgm(b"P5\n2 2\n254\nabcd", 8, 64).is_err());
        assert!(pgm(b"P5\n2 2\n255 abcd", 8, 64).is_err());
        assert!(pgm(b"P5\n2 2\n255\nabc", 8, 64).is_err());
        assert!(pgm(&frame_bytes(4, 4, 0), 8, 15).is_err());
        assert!(pgm(&[one, b" ".to_vec()].concat(), 8, 64).is_err());
        let overflow = b"P5\n18446744073709551615 18446744073709551615\n255\n";
        assert!(pgm(overflow, usize::MAX, usize::MAX).is_err());
        assert!(pgm(b"P5\n\xFF 2\n255\nab", 8, 64).is_err());
    }
    #[test]
    fn staging_directory_lifecycle() {
        let _guard = STAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root =
            std::env::temp_dir().join(format!("dme-stage-{}-{}", std::process::id(), line!()));
        fs::create_dir_all(&root).unwrap();
        let stage = Stage::new(&root.join("out.png")).unwrap();
        assert!(stage.0.is_dir());
        assert!(stage
            .file("candidate.png")
            .unwrap()
            .ends_with("candidate.png"));
        let dir = stage.0.clone();
        drop(stage);
        assert!(!dir.exists());
        assert!(Stage::new(&root.join("missing").join("out.png")).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
    static STAGE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    #[test]
    fn staging_exhaustion_reports_error() {
        let _guard = STAGE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let root =
            std::env::temp_dir().join(format!("dme-stage-full-{}-{}", std::process::id(), line!()));
        fs::create_dir_all(&root).unwrap();
        let start = SEQ.load(Ordering::Relaxed);
        for i in 0..1024 {
            fs::create_dir(root.join(format!(".dme-stage-{}-{}", std::process::id(), start + i)))
                .unwrap();
        }
        let error = Stage::new(&root.join("out.png"))
            .err()
            .expect("staging must be exhausted");
        assert_eq!(error.to_string(), "Cannot create private staging directory");
        fs::remove_dir_all(&root).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn full_requires_exactly_one_frame() {
        let shim = crate::testutil::Shim::new(&[(
            "ffmpeg",
            "#!/bin/sh\nprintf 'P5\\n2 2\\n255\\nabcdP5\\n2 2\\n255\\nefgh'\n",
        )]);
        let path = shim.path().join("in.png");
        assert_eq!(
            full(path.to_str().unwrap()).unwrap_err().to_string(),
            "Expected one image frame"
        );
        drop(shim);
        let shim = crate::testutil::Shim::new(&[(
            "ffmpeg",
            "#!/bin/sh\nprintf 'P5\\n2 2\\n255\\nabcd'\n",
        )]);
        let path = shim.path().join("in.png");
        let f = full(path.to_str().unwrap()).unwrap();
        assert_eq!((f.w, f.h), (2, 2));
        assert_eq!(f.pixels, b"abcd".to_vec());
    }
    #[cfg(unix)]
    #[test]
    fn subprocess_status_and_capture_limits() {
        assert!(run(&mut Command::new("false")).is_err());
        run(&mut Command::new("true")).unwrap();
        let mut ok = Command::new("sh");
        ok.args(["-c", "printf abc"]);
        assert_eq!(capture(&mut ok, 10).unwrap(), b"abc".to_vec());
        let mut big = Command::new("sh");
        big.args(["-c", "printf 0123456789"]);
        assert!(capture(&mut big, 5).is_err());
        assert!(capture(&mut Command::new("false"), 10).is_err());
    }
    #[test]
    fn candidate_samples_rejects_empty_chain_list() {
        assert_eq!(
            candidate_samples("in.png", true, 384, 4, &[])
                .unwrap_err()
                .to_string(),
            "No candidate chains"
        );
    }
    #[cfg(unix)]
    #[test]
    fn candidate_samples_rejects_oversized_branch() {
        let script = r#"#!/bin/sh
exec python3 - "$@" <<'PYEOF'
import sys
args = sys.argv[1:]
for i, a in enumerate(args):
    if a == "image2pipe":
        open(args[i + 1], "wb").write(b"x" * (4 * 1024 * 1024 + 1))
PYEOF
"#;
        let shim = crate::testutil::Shim::new(&[("ffmpeg", script)]);
        let path = shim.path().join("in.png");
        assert_eq!(
            candidate_samples(path.to_str().unwrap(), true, 384, 4, &["".to_string()])
                .unwrap_err()
                .to_string(),
            "Media capture limit or read failure"
        );
    }
}
