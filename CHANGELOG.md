# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- Documentation: corrected the CI `--locked --offline` scope, the release
  trigger description (manual dispatch), and the crates.io install wording.

## [1.0.0-rc7] - 2026-12-05

- Version bump plus engine, tooling and CI changes since rc6 (see the
  `v1.0.0-rc7` section of `README.md` for the full list). Both registries
  publish a new artifact so the npm `rc` dist-tag moves to 1.0.0-rc.7
  while `latest` and `next` stay at 1.0.0-rc.6.

## [1.0.0-rc6] - 2026-12-03

- Package fix: registry artifacts now bundle the full skill (Rust source
  tree, SKILL.md, scripts, tests and references) instead of launcher-only
  payloads.

[Unreleased]: https://github.com/Furox-Art/deterministic-media-enhancer/compare/v1.0.0-rc7...HEAD
[1.0.0-rc7]: https://github.com/Furox-Art/deterministic-media-enhancer/compare/v1.0.0-rc6...v1.0.0-rc7
[1.0.0-rc6]: https://github.com/Furox-Art/deterministic-media-enhancer/releases/tag/v1.0.0-rc6
