//! End-to-end CLI surface tests driving the built `dme` binary.
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_dme"))
}

fn run(args: &[&str]) -> Output {
    bin().args(args).output().unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("dme-cli-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write_input(root: &Path, name: &str) -> String {
    let path = root.join(name);
    std::fs::write(&path, b"fixture").unwrap();
    path.to_str().unwrap().to_string()
}

#[cfg(unix)]
fn shim_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("dme-cli-shim-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
fn add_shim(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
fn run_path(dir: &Path, args: &[&str]) -> Output {
    let old = std::env::var_os("PATH").unwrap_or_default();
    let joined =
        std::env::join_paths(std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(&old)))
            .unwrap();
    bin().env("PATH", joined).args(args).output().unwrap()
}

#[cfg(unix)]
fn pgm_file(path: &Path, w: usize, h: usize, f: impl Fn(usize, usize) -> u8) {
    let mut v = format!("P5\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for x in 0..w {
            v.push(f(x, y))
        }
    }
    std::fs::write(path, v).unwrap();
}

#[test]
fn version_and_usage() {
    let out = run(&["--version"]);
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout).unwrap().starts_with("DME "));
    let out = run(&[]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("Usage: dme"));
    let out = run(&["only-one"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("Usage: dme"));
}

#[test]
fn kernel_fixture_stdout() {
    let out = run(&["--kernel-fixture"]);
    assert!(out.status.success());
    assert_eq!(out.stdout.len(), 64 * 64);
}

#[test]
fn synthetic_benchmark_guards_and_run() {
    let out = run(&["--synthetic-benchmark", "0"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("Invalid benchmark count"));
    let out = run(&["--synthetic-benchmark", "x"]);
    assert_eq!(out.status.code(), Some(2));
    let out = run(&["--synthetic-benchmark", "1"]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("\"image_cases\":1"));
    assert!(text.contains("\"sequence_cases\":1"));
}

#[test]
fn reference_benchmark_modes() {
    let root = temp_root("ref");
    let data: Vec<u8> = (0..32 * 32).map(|i| (40 + (i * 7) % 120) as u8).collect();
    let path = root.join("ref.bin");
    std::fs::write(&path, &data).unwrap();
    let p = path.to_str().unwrap();
    let out = run(&["--reference-benchmark", p, "32", "1", "bogus"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("Invalid reference benchmark mode"));
    let out = run(&["--reference-benchmark", p, "32", "1", "noise"]);
    assert!(out.status.success());
    assert!(String::from_utf8(out.stdout)
        .unwrap()
        .contains("\"index\":0"));
    let out = run(&["--reference-benchmark", p, "32", "1", "motion"]);
    assert!(out.status.success());
    let out = run(&["--reference-benchmark", p, "31", "1", "noise"]);
    assert!(stderr(&out).contains("Invalid reference sweep size/count"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn argument_validation_errors() {
    let root = temp_root("args");
    let png = write_input(&root, "in.png");
    let mkv = write_input(&root, "in.mkv");
    let out = root.join("out.png");
    let o = out.to_str().unwrap();
    let video = |name: &str| root.join(name).to_str().unwrap().to_string();
    let out2 = video("out2.mkv");
    let out3 = video("out3.mkv");
    let out4 = video("out4.mkv");
    let out_mkv = video("image-to-mkv.mkv");
    let out5 = video("out5.png");
    let cases: &[(&[&str], &str)] = &[
        (&[&png, o, "2", "nope"], "Invalid preset"),
        (&[&png, o, "3", "clean"], "Invalid scale"),
        (&[&png, o, "2", "clean", "45"], "Invalid target FPS"),
        (
            &[&png, &out_mkv, "2", "clean"],
            "Unsupported output extension",
        ),
        (
            &[&png, o, "2", "temporal"],
            "Video-only operation requested for image",
        ),
        (
            &[&mkv, &out2, "2", "hdr10", "60"],
            "HDR10 is video-only and requires original FPS",
        ),
        (
            &[&mkv, &out3, "2", "precision", "30"],
            "Precision mode requires original FPS",
        ),
        (
            &[&mkv, &out4, "4", "multiframe"],
            "Multiframe requires 2x scale and keep FPS",
        ),
    ];
    for (args, message) in cases {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(stderr(&out).contains(message), "{args:?}: {}", stderr(&out));
    }
    std::fs::write(&out, b"exists").unwrap();
    let out = run(&[&png, o, "2", "clean"]);
    assert!(stderr(&out).contains("Output already exists"));
    let missing = root.join("missing.png");
    let out = run(&[missing.to_str().unwrap(), &out5, "2", "clean"]);
    assert!(stderr(&out).contains("Input must be a regular file"));
    std::fs::remove_dir_all(&root).unwrap();
}

fn short_video(root: &Path, rate: &str) -> PathBuf {
    let source = root.join("source.mkv");
    let out = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-n",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size=64x48:rate={rate}"),
            "-frames:v",
            "3",
            "-threads",
            "1",
            "-c:v",
            "ffv1",
        ])
        .arg(&source)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(std::fs::metadata(&source).unwrap().len() < 64 * 1024);
    source
}

#[test]
fn short_clip_rejects_lower_target_fps() {
    for (tag, rate) in [("35", "35"), ("fractional", "30001/1000")] {
        let root = temp_root(&format!("short-lower-{tag}"));
        let source = short_video(&root, rate);
        for preset in ["resize", "bm3d"] {
            let target = root.join(format!("{preset}.mkv"));
            let out = run(&[
                source.to_str().unwrap(),
                target.to_str().unwrap(),
                "1",
                preset,
                "30",
            ]);
            assert_eq!(
                out.status.code(),
                Some(2),
                "{rate} {preset}: {}",
                stderr(&out)
            );
            assert!(
                stderr(&out).contains("Target FPS is lower than source FPS or invalid"),
                "{rate} {preset}: {}",
                stderr(&out)
            );
            assert!(!target.exists());
            assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[test]
fn short_clip_allows_equal_and_higher_target_fps() {
    for (tag, rate) in [("24", "24"), ("30", "30"), ("fractional", "30000/1001")] {
        let root = temp_root(&format!("short-allowed-{tag}"));
        let source = short_video(&root, rate);
        for preset in ["resize", "bm3d"] {
            let target = root.join(format!("{preset}.mkv"));
            let out = run(&[
                source.to_str().unwrap(),
                target.to_str().unwrap(),
                "1",
                preset,
                "30",
            ]);
            assert!(out.status.success(), "{rate} {preset}: {}", stderr(&out));
            assert!(stderr(&out).contains(r#""video_guard":"timeline","accepted":true"#));
            if preset == "bm3d" {
                assert!(stderr(&out).contains(r#""bm3d":"integer_wht_two_stage""#));
            }
            assert!(target.is_file());
            assert!(std::fs::metadata(&target).unwrap().len() < 64 * 1024);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn analyze_reports_optimizer_json() {
    let root = temp_root("analyze");
    let png = write_input(&root, "in.png");
    let dir = shim_dir("analyze");
    let noisy = dir.join("noisy.pgm");
    pgm_file(
        &noisy,
        8,
        8,
        |x, y| if (x + y) % 2 == 0 { 128 } else { 132 },
    );
    add_shim(
        &dir,
        "ffmpeg",
        &format!(
            "#!/bin/sh\nexec python3 - \"$@\" <<'PYEOF'\nimport sys\nargs = sys.argv[1:]\ndata = open('{}', 'rb').read()\nif '-filter_complex' in args:\n    outs = [args[i + 1] for i, a in enumerate(args) if a == 'image2pipe']\n    for out in outs:\n        open(out, 'wb').write(data)\nelse:\n    sys.stdout.buffer.write(data)\nPYEOF\n",
            noisy.display()
        ),
    );
    let out = run_path(&dir, &["--analyze", &png, "2"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("\"frames\":1"));
    assert!(text.contains("\"selected\":"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[test]
fn auto_falls_back_to_baseline_after_guard_rejection() {
    let root = temp_root("auto");
    let png = write_input(&root, "in.png");
    let out_file = root.join("enhanced.png");
    let dir = shim_dir("auto");
    pgm_file(&dir.join("noisy.pgm"), 8, 8, |x, y| {
        if (x + y) % 2 == 0 {
            128
        } else {
            132
        }
    });
    pgm_file(&dir.join("clean.pgm"), 8, 8, |_, _| 132);
    pgm_file(&dir.join("candidate.pgm"), 16, 16, |_, _| 160);
    pgm_file(&dir.join("baseline.pgm"), 16, 16, |_, _| 60);
    add_shim(
        &dir,
        "ffmpeg",
        &format!(
            "#!/bin/sh\nexec python3 - \"$@\" <<'PYEOF'\nimport pathlib\nimport sys\nargs = sys.argv[1:]\nroot = pathlib.Path('{}')\nif '-filter_complex' in args:\n    graph = args[args.index('-filter_complex') + 1]\n    segments = graph.split(';')\n    outs = [args[i + 1] for i, a in enumerate(args) if a == 'image2pipe']\n    for idx, out in enumerate(outs):\n        seg = next((s for s in segments if s.rstrip().endswith('[o%d]' % idx)), '')\n        src = 'clean.pgm' if 'hqdn3d' in seg else 'noisy.pgm'\n        pathlib.Path(out).write_bytes((root / src).read_bytes())\nelif 'pipe:1' in args:\n    joined = ' '.join(args)\n    if 'candidate.png' in joined:\n        sys.stdout.buffer.write((root / 'candidate.pgm').read_bytes())\n    elif 'baseline.png' in joined:\n        sys.stdout.buffer.write((root / 'baseline.pgm').read_bytes())\n    elif 'hqdn3d' in joined:\n        sys.stdout.buffer.write((root / 'clean.pgm').read_bytes())\n    else:\n        sys.stdout.buffer.write((root / 'noisy.pgm').read_bytes())\nelse:\n    last = args[-1]\n    if 'candidate.png' in last:\n        pathlib.Path(last).write_bytes((root / 'candidate.pgm').read_bytes())\n    elif 'baseline.png' in last:\n        pathlib.Path(last).write_bytes((root / 'baseline.pgm').read_bytes())\nPYEOF\n",
            dir.display()
        ),
    );
    let out = run_path(&dir, &[&png, out_file.to_str().unwrap(), "2", "auto"]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(stderr(&out).contains(r#""fallback":"baseline""#));
    assert!(out_file.is_file());
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[test]
fn image_output_dimensions_mismatch_is_rejected() {
    let root = temp_root("dims");
    let png = write_input(&root, "in.png");
    let out_file = root.join("enhanced.png");
    let dir = shim_dir("dims");
    pgm_file(&dir.join("input.pgm"), 4, 4, |_, _| 100);
    pgm_file(&dir.join("candidate.pgm"), 6, 6, |_, _| 160);
    add_shim(
        &dir,
        "ffmpeg",
        &format!(
            "#!/bin/sh\ncase \" $* \" in\n  *\" pipe:1 \"*)\n    case \"$*\" in\n      \
             *candidate.png*) cat '{}/candidate.pgm' ;;\n      \
             *) cat '{}/input.pgm' ;;\n    esac ;;\nesac\n",
            dir.display(),
            dir.display()
        ),
    );
    let out = run_path(&dir, &[&png, out_file.to_str().unwrap(), "2", "clean"]);
    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("Image output dimensions mismatch"),
        "{}",
        stderr(&out)
    );
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::remove_dir_all(&root).unwrap();
}

#[cfg(unix)]
#[test]
fn image_output_pixel_limit_is_enforced() {
    let root = temp_root("limit");
    let png = write_input(&root, "in.png");
    let out_file = root.join("big.png");
    let dir = shim_dir("limit");
    pgm_file(&dir.join("big.pgm"), 1025, 1024, |_, _| 128);
    add_shim(
        &dir,
        "ffmpeg",
        &format!("#!/bin/sh\ncat '{}'\n", dir.join("big.pgm").display()),
    );
    let out = run_path(&dir, &[&png, out_file.to_str().unwrap(), "8", "clean"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("Requested image output exceeds QA pixel limit"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::remove_dir_all(&root).unwrap();
}
