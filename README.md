# Chime

[![CI](https://github.com/LiYian2/chime/actions/workflows/ci.yml/badge.svg)](https://github.com/LiYian2/chime/actions/workflows/ci.yml)
[![Release](https://github.com/LiYian2/chime/actions/workflows/release.yml/badge.svg)](https://github.com/LiYian2/chime/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Lightweight, local-first, cross-platform companion built with **Rust** and [**CPUI**](https://github.com/DEEIX-AI/cpui) (pure CPU rendering, no Electron/WebView overhead).

Chime combines:
- **Todo & step-by-step progress tracking** with deterministic multi-device sync.
- **A-share & ETF target-price alerts** (3-decimal precision for ETF/LOF/REIT funds) that sync from a separate research/analysis machine.
- **Optional floating desktop pet overlay** (transparent, always-on-top, draggable, click-through lock) compatible with user-provided [Petdex](https://petdex.dev) / Codex sprite packs (`pet.json` + `spritesheet.webp`).
- **Mobile-friendly sync architecture** — desktop keeps the pet overlay and local tooling; mobile only needs synced todos and target-price alerts via PWA + Bark/Webhook notifications.

> **Asset & IP notice:** Chime does **not** bundle any copyrighted game character artwork. Load your own legally obtained PNG or Petdex-compatible sprite packs locally via `CHIME_PET_PNG`, `~/.petdex/pets`, or `~/.codex/pets`.

## Architecture

```text
                    ┌──────────────────────────────┐
                    │   Shared SyncEnvelope (JSON) │
                    │  iCloud/Syncthing/WebDAV/API │
                    └──────┬────────┬────────┬─────┘
                           │        │        │
            ┌──────────────┘        │        └──────────────┐
            ▼                       ▼                       ▼
  Analysis Node (Python)    Desktop (Rust + CPUI)    Mobile (PWA + Push)
  pushes target_price,      pet overlay + todos +    todos & target-price
  thesis, planned_qty       A-share/ETF + Verre      alerts (no pet needed)
```

- `crates/chime-core` — Zero-UI shared core: `SyncEnvelope` schema v1, deterministic LWW + tombstone merge (including per-step todo merge), `LocalFileSyncTransport`, A-share/ETF symbol normalization & 3-decimal formatting, Petdex manifest discovery, and lightweight Verre status types.
- `crates/chime-desktop` — Cross-platform desktop PoC powered by `cpui 0.4.3` (macOS 13+, Windows 10+, Linux).
- `docs/SYNC_SCHEMA.md` — Sync protocol documentation and JSON schema examples.
- `examples/push_analysis_alert.py` — Sample script showing how an external analysis device pushes alerts into the shared `sync_state.json`.

## Quick Start

### Prerequisites
- Rust stable toolchain (1.89+ recommended)
- On Linux: `libfontconfig1-dev libxkbcommon-dev libwayland-dev libx11-dev libxrandr-dev libxi-dev libxcursor-dev libdbus-1-dev pkg-config`

### Test & Run

```bash
# Run core unit tests (sync merge, tombstones, per-step LWW, ETF rules, Petdex discovery)
cargo test --workspace

# Run the CPUI desktop app
cargo run --release -p chime-desktop

# Optional: simulate a remote analysis machine pushing an ETF alert
python3 examples/push_analysis_alert.py ./sync_state.json
```

### Environment Variables

| Variable | Description |
| :--- | :--- |
| `CHIME_SYNC_PATH` | Override shared `sync_state.json` location (e.g. inside iCloud Drive or Syncthing). Defaults to standard OS app-data directory. |
| `CHIME_DEVICE_ID` | Custom device identifier used for LWW tie-breaking (defaults to `desktop-<os>`). |
| `CHIME_PET_PNG` | Path to a local transparent PNG displayed in the floating pet overlay window. |

## Roadmap

- [x] Shared `SyncEnvelope` schema v1 & deterministic LWW merge (`chime-core`)
- [x] Cross-platform `CPUI` desktop PoC with transparent click-through pet overlay
- [x] A-share stock & ETF/LOF/REIT code normalization and 3-decimal price formatting
- [x] Cross-platform CI/CD (macOS, Windows, Linux)
- [ ] Live A-share/ETF quote poller (Tencent primary / Sina fallback) & market-hours clock
- [ ] Animated Petdex `spritesheet.webp` playback inside `chime-desktop`
- [ ] Read-only local Verre agent status bar
- [ ] Lightweight sync HTTP server + minimal mobile PWA + Bark/Feishu push

## Contributing & Security

- Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a PR.
- Report vulnerabilities privately following [SECURITY.md](SECURITY.md).
- Track changes in [CHANGELOG.md](CHANGELOG.md).

## License

Released under the [MIT License](LICENSE).
