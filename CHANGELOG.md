# Changelog

All notable changes to this project will be documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0-beta.2](https://github.com/LiYian2/chime/releases/tag/v0.1.0-beta.2) · 2026-12-31

### Added
- An optional Linux research library with versioned targets, report references, revocable browser access, offline reading and separate permission to add selected watches.
- Four standalone SQLite schemas for the catalog, pairing, watch permissions and import staging.
- Timestamped Hong Kong quotes, per-level gaps, audited batch additions and an optional rolling list of ten primary targets. An all-negative list produces at most one review reminder per day.
- A headless quote and sync service with desktop handoff on Ubuntu.
- Opt-in Codex status through local Hooks and a shared app-server, plus numbered root sessions and Verre 0.8.10 support.

### Fixed
- Mainland watches stay active through the closing auction and final trade. Verified closing references survive automatic rotation for the next trading day.
- Concurrent edits no longer cause the all-negative review reminder to be silently lost on the first version conflict.

### Upgrade
- Back up and update both peers before syncing Hong Kong or automatically selected rules. Older builds may reject these records.

## [0.1.0-beta.1](https://github.com/LiYian2/chime/releases/tag/v0.1.0-beta.1) · 2026-12-27

### Added
- Background decoding and cached playback of local Petdex sheets, a character picker, pause controls and a static fallback.
- Read-only Verre status, explicit disconnection states and alerts for new questions, failures and requests that need attention.
- A local file shelf, short-lived masked clipboard history, per-device task bookmarks, quick capture and an optional global shortcut.
- Premarket and end-of-day summaries, optional pre-auction reminders, annual calendar checks and warnings for large gaps or changed price references.
- Optional count-only ntfy notifications, a shared acknowledgment flow, `brief.get`, `price.refresh`, `--tray` and reproducible process measurements.
- Independent desktop monitoring of A-share and fund quotes, provider fallback, exchange holidays, per-level price alerts and a read-only `price.quote` CLI action.
- Cross-device price alert handoff, acknowledgments bound to target revisions, local pause and optional separate notifications on reaching a target.
- An opt-in browser companion with a loopback gateway for daily tasks, reading progress, reminder changes and price acknowledgments.
- Local-first macOS and Ubuntu pairing over SSH, optional standalone Linux relay, offline edits, resumable synchronization, read receipts and reminder handoff.
- A JSON CLI with conditional updates and idempotent retries, usable alongside a running desktop. Added a filterable change log, including deleted records.
- Synced HPC defaults, per-level price rule IDs, separate acknowledgments and an explicit price import command.
- Per-user Linux installer, private relay and CLI guides, and path-remapped Unix release builds.
- Private local workspaces with atomic saves, persistent device IDs, stale file detection and an isolated demo profile.
- Task details, deadlines, steps, daily journals, resume cards and answers linked to earlier questions.
- Independent and linked reminders, HPC queue and allocation templates, previews, snooze, renewal, release and catch-up after suspension.
- A bundled static pet, tray and single-instance activation, local notices, optional native notifications and a signed macOS app bundle.
- `chime-core` crate: shared `SyncEnvelope` schema v1 with deterministic LWW + tombstone merge and per-step todo merging.
- `LocalFileSyncTransport` with atomic temp-file-then-rename writes for iCloud Drive / Syncthing / Dropbox workflows.
- A-share stock and ETF/LOF/REIT symbol normalization (`sh`/`sz`/`bj`, `50/51/52/53/55/56/57/58/15/16/18`), 3-decimal fund price formatting, and candidate code extractor.
- `Petdex` manifest (`pet.json`) discovery helpers and row-index mapping.
- CPUI desktop interface with light and dark themes and offscreen interaction tests.
- Cross-platform GitHub Actions CI (`fmt`, `clippy`, `test` across macOS, Windows, Linux), tag-triggered release workflow with SHA256 checksums, Dependabot, and community templates.
- `docs/SYNC_SCHEMA.md` and `examples/push_analysis_alert.py`.
