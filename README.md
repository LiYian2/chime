# Chime

[![CI](https://github.com/LiYian2/chime/actions/workflows/ci.yml/badge.svg)](https://github.com/LiYian2/chime/actions/workflows/ci.yml)
[![Release](https://github.com/LiYian2/chime/actions/workflows/release.yml/badge.svg)](https://github.com/LiYian2/chime/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Chime is a local-first desktop pet built with Rust and [CPUI](https://github.com/DEEIX-AI/cpui). It keeps track of where you stopped, what you finished, and when to check back. The current interface is in Simplified Chinese.

[中文使用指南](docs/USAGE.md) · [盯盘与去重](docs/MARKET.md) · [手机访问](docs/MOBILE.md) · [双机同步](docs/SYNC.md) · [研究库与选档](docs/RESEARCH.md) · [Agent CLI](docs/CLI.md) · [产品规划](docs/PRODUCT.md)

[Download v0.1.0-beta.2](https://github.com/LiYian2/chime/releases/tag/v0.1.0-beta.2) for Apple silicon, x86-64 Linux or x86-64 Windows. macOS and Ubuntu support the full monitoring and phone workflows. Windows includes the pet, tasks and reminders. This preview leaves automatic quotes, phone access, ntfy and clipboard monitoring off the Windows build.

| Resume a paper | Review the day |
| --- | --- |
| ![Open a saved page from the latest progress card](docs/screens/bookmark-home.png) | ![Choose a pre-auction check or review a finished task after close](docs/screens/recap.png) |

## Using Chime

- **Resume a task.** Write a title, add steps and an optional deadline. Save a reading position, a question, a next action or a note. A later note preserves your last reading position. Add a [local bookmark](docs/BOOKMARKS.md) for a PDF page, project, article or Verre thread.
- **Review a day.** Checking or reopening a step or task automatically adds a dated entry. Answers link to their questions, including across days.
- **Capture one line.** Use the plus button, `--quick` or the optional global shortcut. Try `明天14:00 检查实验 #论文` or `510300 <= 3.920 回踩前低`. Unrecognized text stays in your task inbox.
- **Set a reminder.** Schedule one independently or link it to a task. The HPC template separates a queue check from an allocation. Start with the actual grant time, preview warnings, renew or release early.
- **Close the panel and keep working.** Click the pet, the tray menu or launch Chime again to reopen it. Drag the label above the pet to move it. Closing a window leaves the reminder service running. Quit through Settings or the tray to stop it.
- **Choose a companion.** Switch [local Petdex characters](docs/PETS.md) in Settings. A background worker decodes the selected sheet once and caches its frames. Pause playback or hide the pet to reduce activity.
- **See who needs a reply.** Connect [Verre](docs/VERRE.md) for local root sessions and completions. The optional [Codex receiver](docs/CODEX.md) distinguishes live approval and input flags from hook requests. Chime shows session numbers and leaves the decisions to you.
- **Collect files.** Drop files from several folders onto the shelf and drag the selection out together. On Ubuntu this uses X11 or XWayland. [Masked clipboard history](docs/TOOLS.md) is opt-in, in memory and local to one session.
- **Work on two computers.** [Pair macOS and Ubuntu](docs/SYNC.md) over an existing SSH connection or an optional private relay. Each computer stores a full local copy. Pending changes merge when they reconnect.
- **Keep Ubuntu running without a desktop.** An optional [systemd user service](docs/SYNC.md#ubuntu-后台盯盘和同步) runs quotes and sync at boot. When the desktop opens, the service gives it control of the workspace. It takes over again when the desktop quits.
- **Watch a price.** Set multiple targets for mainland Chinese stocks and ETFs or supported HKD counters. Each running desktop [checks timestamped quotes independently](docs/MARKET.md). Online peers coordinate alerts and acknowledgments. If both lose contact, both may notify.
- **Compare and select targets.** The optional [private research library](docs/RESEARCH.md) shows timestamped quotes and the distance to each level. Paired browsers can read reports and keep offline research copies. Live quotes stay in memory. A separately authorized browser can confirm new alerts without changing existing ones.
- **Follow a rolling top ten.** The research host can [rank primary levels by signed percentage gap](docs/RESEARCH.md#自动前十), most negative first. When all ten are below target, it clears the automatic selection and sends one daily reminder to review the library. Manual alerts keep running. Upgrade both peers to beta.2 before enabling automatic selection or syncing Hong Kong rules.
- **Check in around the close.** Review nearby levels at 09:10 and observed targets and tasks at 15:05 Shanghai time. Add a 14:50 or 14:55 check if needed. Large moves and changes to reference prices flag the target for review.
- **Continue on a phone.** Enable 手机访问 in Settings and [forward the loopback port](docs/MOBILE.md). The browser companion can add tasks, log progress, reschedule reminders and acknowledge price alerts. Optional [ntfy notifications](docs/PUSH.md) show the category and pending count on a locked phone.
- **Let a script help.** The [JSON CLI](docs/CLI.md) reads and edits tasks, steps, progress, reminders, HPC plans and price rules. Review changes, including deletions, under 记录 → 修改记录.

Submitted changes are saved automatically to a private local workspace. System notifications are optional and off by default. With them off, Chime shows a small local notification and keeps the item in the panel. If Chime is not running, it checks overdue items at the next launch.

## Research database

The Linux archive includes the optional self-hosted service. All three archives include [standalone SQLite schemas](docs/RESEARCH.md#数据库结构) for the [catalog](research/catalog.sql), [browser access](research/access.sql), [add-only grants](research/rights.sql) and [import format](research/import.sql). Each script creates a separate empty database. The catalog generates a random library ID. Keep your research files, databases, certificates and device credentials outside the checkout.

## Build and run

Use a current stable Rust toolchain. On Ubuntu install the [Linux build dependencies](.github/workflows/ci.yml).

```bash
cargo run --release --locked -p chime-desktop
# Disposable sample workspace, no shared file or system notifications
cargo run --release --locked -p chime-desktop -- --demo
```

Use `--tray` to start with the panel closed. Run `chime-desktop --version` to check the build. When upgrading an existing pair, quit both desktops, back up their workspaces and update both together. Older builds may reject new records.

On macOS, build the application bundle to enable the system notification option. Open the resulting app in Finder or use the command below. The bundle is signed locally with an ad hoc signature and has no notarization.

```bash
bash scripts/package-macos.sh
open target/release/Chime.app
```

On Ubuntu, run `bash scripts/install-linux.sh` in the source tree, or `bash install-linux.sh` from the Linux release archive. This adds a Chime launcher and `~/.local/bin/chime-desktop` for the current user.

## Agent access

Use the same executable as the app. On macOS the bundled executable is `Chime.app/Contents/MacOS/chime-desktop`. For a temporary workspace with a source build, try the following from the repository root.

```sh
(
  CHIME_DATA_DIR="$(mktemp -d)" || exit 1
  export CHIME_DATA_DIR
  target/release/chime-desktop cli help
  target/release/chime-desktop cli todo.add '{"title":"Read the appendix"}' --actor reader --request-id book-42
  target/release/chime-desktop cli todo.list
  target/release/chime-desktop cli audit.list '{"actor":"reader"}'
)
```

For private input, send a single JSON request on standard input with `cli -`. Writes require an actor label. Supply a request ID for safe retries and a version for conditional updates. The CLI can work while the GUI is running on macOS and Ubuntu. Its local access follows the permissions of your OS account.

## Local files

| Platform | Default workspace |
| --- | --- |
| macOS | `~/Library/Application Support/chime/workspace.json` |
| Linux | `$XDG_DATA_HOME/chime/workspace.json`, falling back to `~/.local/share/chime/workspace.json` |
| Windows | `%APPDATA%\chime\workspace.json` |

The workspace contains plain JSON. Each new workspace gets a stable UUID. Keep this file private. A clean install starts empty. No data is migrated from earlier prototypes.

| Setting | Effect |
| --- | --- |
| `CHIME_DATA_DIR` or `--data-dir PATH` | Use a separate local directory. The command-line argument takes precedence. |
| `CHIME_DEVICE_ID` | Choose an ID when creating a new workspace. Existing IDs are preserved. |
| `CHIME_PET_PNG` | Replace the static cat with your transparent PNG. Choose, pause or switch an animated [local Petdex pack](docs/PETS.md) in Settings. |
| `CHIME_ACTOR` | Default CLI actor. A name supplied with the request takes precedence. |
| `CHIME_CODEX_SOCKET` | Optional local Codex app-server socket for the desktop's opt-in status receiver on macOS and Linux. |
| `CHIME_SYNC_PATH` | Enable explicit [v1 file exchange](docs/SYNC_SCHEMA.md) in Settings for tasks, steps and price rules. This legacy file omits progress entries, reminders and preferences. |

Device sync is opt-in. The shared history includes original edits, deleted content, request IDs and labels. SSH aliases, keys and notification settings remain on each computer. The optional Linux relay stores plaintext data in the chosen account. [Setup, troubleshooting and limitations](docs/SYNC.md).

The [analysis example](examples/push_analysis_alert.py) writes a separate file for `--import-rules`. Each price level has its own ID and receipt. Quotes use `/usr/bin/curl` over HTTPS to Tencent and Sina. These services receive the symbols you monitor. Quote availability and timing can vary. See the [market calendar](docs/CALENDAR.md) for the supported sessions and years. Chime cannot place trades.

Phone access requires `/usr/bin/python3` 3.9+ and a connection to the desktop. It starts only when enabled. See the [product notes](docs/PRODUCT.md) for native mobile plans, current limitations and test coverage.

## Resource measurements

The panel stayed closed on an Apple M3 Mac with 16 GiB of memory. Each column shows the median of three 60-second runs. CPU is a percentage of one logical core. Memory is measured in MiB. Wakeups are counts over 60 seconds.

| Mode | CPU % | Physical footprint | RSS | Interrupt wakeups | Package idle wakeups |
| --- | ---: | ---: | ---: | ---: | ---: |
| Tray only | 0.0103 | 12.971 | 53.156 | 11 | 0 |
| Static pet | 0.0070 | 16.908 | 60.156 | 8 | 0 |
| Animated pet | 0.0939 | 33.283 | 85.453 | 62 | 1 |
| Animated pet, quotes and Verre | 0.0946 | 35.971 | 69.797 | 65 | 1 |

The last row used one real ETF quote every ten seconds while the market was closed, plus an empty official Verre 0.8.7 instance. Only the Chime process was sampled. The figures exclude helper processes such as curl and the Verre server. Shared pages make RSS variable. These short runs measure idle behavior and do not predict power draw or the cost of a busy market session.

[Raw runs](docs/measurements/macos-m3-verre.csv) · [Method, reproduction and simulated Verre activity](docs/MEASUREMENTS.md) · [Benchmark script](scripts/benchmark_desktop.py)

## Development

The [core](crates/chime-core/src) contains the journal, reminder state machine and file storage. The [desktop client](crates/chime-desktop/src) owns local calendar conversion, windows, the background timer and notifications. [Interaction tests](crates/chime-desktop/src/interaction.rs) exercise the real CPUI renderer in temporary profiles without opening native windows.

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
# macOS and Linux
python3 -m unittest discover -s examples
CHIME_TEST_BIN="$PWD/target/debug/chime-desktop" python3 -m unittest discover -s scripts
# Optional mobile UI tests with Playwright and Chromium installed
python3 scripts/check_phone_browser.py --bin target/debug/chime-desktop
```

## Contributing & Security

- Please read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a PR.
- Report vulnerabilities privately following [SECURITY.md](SECURITY.md).
- Track changes in [CHANGELOG.md](CHANGELOG.md).

## License

Released under the [MIT License](LICENSE).
