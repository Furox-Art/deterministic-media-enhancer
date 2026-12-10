# Security Policy

Deterministic Media Enhancer is an offline Rust/FFmpeg media engine with a
standard-library Python wrapper (`scripts/agent.py`) and two packaged launchers
(`packaging/python/dme_package/launcher.py`, `packaging/npm/bin/dme.cjs`). It
processes local image and video files that you explicitly authorise. This page
says how to report a problem, which versions get fixes, and what is explicitly
out of scope.

## Supported versions

| Version | Supported | Notes |
| --- | --- | --- |
| `1.0.0rc7` on PyPI | Yes | Current release. Matches the `v1.0.0-rc7` tag and `packaging/python/pyproject.toml`. |
| `1.0.0-rc.7` on npm | Yes | Current release. The npm `rc` dist-tag points at it; `latest` and `next` still point at `1.0.0-rc.6`. |
| `1.0.0rc6` on PyPI, `1.0.0-rc.6` on npm | Yes | Previous release, uploaded 2026-12-03. Superseded by rc7; the rc6-to-rc7 range also contains engine, tooling and CI changes, not only version strings. |
| `1.0.0rc5` on PyPI, `1.0.0-rc.5` on npm | No | README.md records that these artifacts are launcher-only and that their commands fail. Do not install them. |
| `0.0.0-stage` on npm | No | Present on the registry, but no manifest, tag or README section in this repository refers to it. |
| Source on `main` | Yes | Fixes land on `main`. `.github/workflows/release.yml` publishes on the `v*` tag (or a manual
workflow dispatch) only when the release commit is an ancestor of `main`. |
| crates.io | Not published | `Cargo.toml` sets `publish = false`, so there is no crates.io package to
install with `cargo install`. |

Before publishing, `.github/workflows/release.yml` installs and tests the exact
archives end to end, and it refuses to run unless the tag, `Cargo.toml`,
`packaging/python/pyproject.toml`, `packaging/npm/package.json` and the `VERSION`
constant in `packaging/python/dme_package/launcher.py` all agree.

## Reporting a vulnerability

**Use GitHub's private vulnerability reporting.** It opens a private thread
between you and the maintainer, and nothing becomes public until an advisory is
published.

<https://github.com/Furox-Art/deterministic-media-enhancer/security/advisories/new>

Do not open a public issue for a suspected vulnerability: a public issue is also
a public timeline for an unfixed problem. If private reporting is unavailable to
you, open a regular issue that asks for a private channel and contains no
exploit details.

Include, where you can:

- the version you tested, and whether it came from PyPI, npm or a checkout of
  `main` (give the commit);
- the operating system, the Python version, and the FFmpeg/FFprobe and engine
  versions — `python3 scripts/agent.py doctor` reports the FFmpeg, FFprobe and
  engine versions and which tools, filters, encoders, demuxers and muxers are
  missing, but not the Rust or Python version, so add those yourself;
- the exact command you ran, the JSON it printed and the exit code;
- the smallest input that reproduces it. A synthetic fixture is better than real
  media, and only send media you are authorised to share;
- what an attacker gains, and what they need in order to do it.

Do not paste credentials, private paths or media you are not authorised to
disclose.

## What to expect

Reports are handled in the private advisory thread. This repository publishes no
response-time or fix-time commitment, so allow time for review and avoid public
disclosure until a fix or a mitigation has been agreed. The advisory thread is
where disclosure and credit are coordinated.

## In scope

- Writing outside the destination you asked for, or overwriting a file that
  already exists. Outputs are published through an atomic no-replace hard link,
  and existing outputs are never intentionally overwritten.
- Publishing an output that failed verification, or reporting a job as
  successful (`status: ok`, exit code `0`, a SHA-256) when it did not complete.
- Command or argument injection through input paths, media metadata,
  FFmpeg/FFprobe report text, or a batch manifest.
- A way to make the engine accept an external media input whose demuxer family
  does not match its file extension — the guard that rejects disguised
  concat/HLS playlists and mismatched containers.
- Path traversal, symlink substitution or unsafe file handling in
  `scripts/agent.py`, `packaging/python/dme_package/launcher.py`,
  `packaging/npm/bin/dme.cjs`, `scripts/package.py` or `scripts/test_packages.py`.
- A change to `.github/workflows/release.yml` that would publish from a commit
  that is not an ancestor of `main`, or that bypasses the version-lockstep check.
- A credential, token or private key committed to this repository.

## Out of scope

- **Not a sandbox.** The engine, the wrapper and FFmpeg run with the permissions
  of the operating-system user that starts them. README.md states that symlink
  races, adversarial source changes restored between checks and indirect local
  demuxer access are not fully isolated.
- **Decoder and demuxer vulnerabilities in the FFmpeg/FFprobe build you
  installed.** README.md states that the extension/demuxer restriction is not a
  guarantee against all decoder vulnerabilities; report those to FFmpeg.
- Quality results. A PSNR, SSIM or visual outcome that is worse than you
  expected is a defect, not a vulnerability — use the bug report template.
- Media you are not authorised to process.
- Third-party tooling this repository does not ship. The release workflow
  installs `setuptools`, `wheel`, `build` and npm itself.

## Verifying an install

`.github/workflows/release.yml` publishes with OIDC Trusted Publishing — PyPI
through `pypa/gh-action-pypi-publish` and npm with `--provenance` — and its
header states that the repository holds no registry tokens. Two different things
can be checked, and they prove different things:

| Check | What it shows |
| --- | --- |
| Digest (`npm view deterministic-media-enhancer@1.0.0-rc.7 dist.integrity`; PyPI `digests.sha256`) | The bytes you received are the bytes that were published. Integrity only. |
| Registry attestation | A CI run of this repository's `release.yml` published the artifact. |

```bash
curl -s -o /dev/null -w '%{http_code}\n' \
  https://registry.npmjs.org/-/npm/v1/attestations/deterministic-media-enhancer@1.0.0-rc.7
curl -s -o /dev/null -w '%{http_code}\n' \
  https://pypi.org/integrity/deterministic-media-enhancer/1.0.0rc7/deterministic_media_enhancer-1.0.0rc7-py3-none-any.whl/provenance
```

Both return `200` for the current release. The npm endpoint serves a publish
attestation and a SLSA provenance statement bound to `refs/tags/v1.0.0-rc7` and
`.github/workflows/release.yml`; the PyPI endpoint serves a PEP 740 attestation
whose publisher is recorded as GitHub, repository
`Furox-Art/deterministic-media-enhancer`, workflow `release.yml`, environment
`pypi`. The same two endpoints return `404` for the `1.0.0rc5` and `1.0.0-rc.5`
artifacts.
