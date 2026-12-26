# Changelog

All notable changes to this project will be documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- `chime-core` crate: shared `SyncEnvelope` schema v1 with deterministic LWW + tombstone merge and per-step todo merging.
- `LocalFileSyncTransport` with atomic temp-file-then-rename writes for iCloud Drive / Syncthing / Dropbox workflows.
- A-share stock and ETF/LOF/REIT symbol normalization (`sh`/`sz`/`bj`, `50/51/52/53/55/56/57/58/15/16/18`), 3-decimal fund price formatting, and candidate code extractor.
- `Petdex` manifest (`pet.json`) discovery helpers and row-index mapping.
- `chime-desktop` CPUI 0.4.3 desktop PoC with dual shared-state windows (floating transparent click-through pet overlay + todos/alerts/sync panel).
- Cross-platform GitHub Actions CI (`fmt`, `clippy`, `test` across macOS, Windows, Linux), tag-triggered release workflow with SHA256 checksums, Dependabot, and community templates.
- `docs/SYNC_SCHEMA.md` and `examples/push_analysis_alert.py`.
