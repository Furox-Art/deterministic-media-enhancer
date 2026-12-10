# Contributing

Deterministic Media Enhancer is an offline Rust/FFmpeg engine (`src/`, binary
`dme`), a standard-library Python wrapper (`scripts/agent.py`), an agent skill
(`SKILL.md`, `references/`) and two packaged launchers (`packaging/python`,
`packaging/npm`). Most of the rules below are enforced by CI rather than by
review, so a change that breaks one of them will not pass the checks on `main`.

## What the repository already enforces

1. **No third-party Rust crates.** `Cargo.lock` contains only this package, and
   `scripts/build.sh` and the lint job run Cargo with `--locked --offline`
   (the coverage job builds and tests without those flags).
2. **Standard library only in the wrapper.** `scripts/agent.py` declares
   "Standard library only" and the engine and wrapper must keep working with no
   network access and no automatic software installation.
3. **Fail closed.** A failed job must exit non-zero and must not publish an
   output; unverified outputs stay unpublished.
4. **Never overwrite.** Existing outputs are never intentionally overwritten;
   publication uses an atomic no-replace hard link.
5. **Version lockstep.** The tag, `Cargo.toml`, `packaging/python/pyproject.toml`,
   `packaging/npm/package.json` and the `VERSION` constant in
   `packaging/python/dme_package/launcher.py` must agree, or
   `.github/workflows/release.yml` refuses to publish.
6. **Every line is covered.** The coverage job requires every line of `src/*.rs`
   and `tests/cli.rs` to be executed at least once, and fails if any test is
   ignored.
7. **Human pull requests only.** `.github/workflows/help-wanted-label.yml` labels
   every new issue `help wanted` and `good first issue`; no bot opens pull
   requests in this repository.

## Prerequisites

| Tool | Version | Evidence |
| --- | --- | --- |
| Rust with Cargo, `rustfmt` and `clippy` | `rust-version = "1.85"` in `Cargo.toml`; CI installs the current stable toolchain | `.github/workflows/ci.yml` |
| Python | 3.10 or newer (`requires-python = ">=3.10"`); the release workflow uses 3.12 | `packaging/python/pyproject.toml`, `.github/workflows/release.yml` |
| FFmpeg and FFprobe (with libx264 and libx265) | `apt-get install ffmpeg` in CI | `.github/workflows/ci.yml`, README.md |
| Bash | `scripts/build.sh` is a bash script | `scripts/build.sh` |
| Node.js | Only for the npm package: `engines.node >= 18`; the release workflow uses Node 24 | `packaging/npm/package.json`, `.github/workflows/release.yml` |

CI runs on `ubuntu-24.04`, and README.md states that Linux/WSL is the supported
platform. The optional CUDA helper (`bash scripts/build-gpu.sh`, `gpu/cubic.cu`)
needs an existing local `nvcc` and CUDA runtime; it downloads nothing.

## Set up a checkout

```sh
git clone https://github.com/Furox-Art/deterministic-media-enhancer.git
cd deterministic-media-enhancer
bash scripts/build.sh
```

`scripts/build.sh` checks that `cargo`, `rustc`, `ffmpeg`, `ffprobe` and
`python3` exist, then runs, offline and with the lockfile:

```sh
cargo test --manifest-path Cargo.toml --locked --offline
cargo build --manifest-path Cargo.toml --release --locked --offline
python3 scripts/test.py build/rust/release/dme
python3 scripts/agent.py doctor
```

It installs the verified engine at `build/skill/dme` only after the tests pass.
`scripts/test.py` takes the engine path as its first argument and runs the twelve
integration suites: six shell suites (`reproducibility`, `adaptive`,
`optimizer_integration`, `restoration`, `video`, `multiframe`), five Python
suites (`agent`, `batch`, `hardening`, `formats`, `advanced`) and
`tests/quality.py`.

## Run what CI runs

| Command | CI job | What it proves |
| --- | --- | --- |
| `cargo fmt --all -- --check` | `rustfmt and clippy (Ubuntu)` | Sources are formatted. |
| `cargo clippy --all-targets --locked --offline -- -D warnings` | `rustfmt and clippy (Ubuntu)` | No clippy warning survives. |
| `bash scripts/build.sh` | `Build, unit tests, and integration suite (Ubuntu)` | Offline build, `cargo test` and all twelve integration suites. |
| `build/skill/dme --synthetic-benchmark 50` | `Build, unit tests, and integration suite (Ubuntu)` | The synthetic kernel benchmark smoke check. |
| The instrumented coverage build | `Line coverage gate (instrumented, Ubuntu)` | Every line of `src/*.rs` and `tests/cli.rs` executes at least once, and no test is ignored. |
| CodeQL for `rust` and `python` | `Analyze rust`, `Analyze python` | Code scanning results for both languages. |

The coverage job sets `RUSTFLAGS="-C instrument-coverage"`, builds
`cargo build --release`, runs `python3 scripts/test.py target/release/dme`,
`target/release/dme --synthetic-benchmark 50` and `cargo test`, then merges the
profiles with `llvm-profdata` and exports lcov with `llvm-cov` from
`rustc --print sysroot`. It needs the `llvm-tools-preview` component. Copy the
exact steps from `.github/workflows/ci.yml` rather than approximating them.

`main` is protected by two active rulesets. `main quality gates` requires a pull
request and these status checks — `rustfmt and clippy (Ubuntu)`,
`Build, unit tests, and integration suite (Ubuntu)`,
`Line coverage gate (instrumented, Ubuntu)`, `Analyze python`, `Analyze rust` —
with the strict up-to-date policy, and it lists one repository role as a bypass
actor. `main: no force-push or delete (no bypass)` blocks force pushes and
deletion of the default branch.

## Useful commands while developing

```sh
python3 scripts/agent.py doctor
python3 scripts/agent.py analyze --input input.png --scale 2
python3 scripts/agent.py enhance --input input.png --output restored.png --scale 2 --preset bm3d-soft
python3 scripts/agent.py verify-repeat --input input.png --scale 2 --preset auto
python3 scripts/agent.py batch --manifest jobs.json --dry-run
python3 tests/quality.py build/skill/dme
build/skill/dme --synthetic-benchmark 1000
```

`scripts/agent.py` prints a single JSON object and exits non-zero on failure.
`--engine PATH` before the subcommand selects an explicit engine binary, and
`--timeout-seconds N` (1–86400, default 3600) bounds each subprocess.
`references/commands.md` documents every preset, the accepted input extensions
and the batch manifest format; `SKILL.md` is the agent-facing contract.

For cross-machine repeatability and benchmarks:

```sh
python3 scripts/repro.py prepare --fixtures build/repro-fixtures
python3 scripts/repro.py record --fixtures build/repro-fixtures --output build/host-a.json
python3 scripts/repro.py compare build/host-a.json build/host-b.json
python3 scripts/corpus.py --manifest pairs.json --output report.json
python3 scripts/reference_benchmark.py --engine build/skill/dme --archive authorized.zip --size 128 --motion --output report.json
```

## Packaging (maintainers)

```sh
python -m pip install --upgrade "setuptools>=77" wheel build
python scripts/package.py --output build/packages
python scripts/test_packages.py build/packages/dist
python scripts/test_packages.py --npm-only build/packages/dist
```

`scripts/package.py` stages the launcher, Rust source, `SKILL.md`, scripts, tests
and references into both artifacts and records checksums; it deliberately leaves
`package.py` and `test_packages.py` out of the bundled skill.
`scripts/test_packages.py` installs the archives into isolated temporary
locations and tests them without registry access, which is exactly what
`.github/workflows/release.yml` runs before publishing. Packaging from the raw
`packaging/` directories fails closed: the npm `prepack` guard
(`packaging/npm/scripts/verify-package.cjs`) and the `setup.py` guard reject
artifacts that were not staged by `scripts/package.py`.

## Before you open a pull request

- Run `cargo fmt --all -- --check`, the clippy command and `bash scripts/build.sh`.
- Add or extend a test so the coverage gate still passes; do not add an ignored test.
- If you change a documented number, command, preset or limit, update README.md,
  `SKILL.md` and `references/commands.md` in the same change.
- If you change the version, update every version location listed above, the
  `EXPECTED_ENGINE` string in `scripts/agent.py`, and regenerate `Cargo.lock`.
- Keep claims to what you measured. This project documents negative results and
  abstentions as carefully as improvements.

Security problems go to the private advisory route in
[SECURITY.md](SECURITY.md), not to a public issue. Behaviour expectations are in
[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).
