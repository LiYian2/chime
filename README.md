# Chime

[![CI](https://github.com/LiYian2/chime/actions/workflows/ci.yml/badge.svg)](https://github.com/LiYian2/chime/actions/workflows/ci.yml)
[![Release](https://github.com/LiYian2/chime/actions/workflows/release.yml/badge.svg)](https://github.com/LiYian2/chime/actions/workflows/release.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Chime is a local-first desktop pet built with Rust and [CPUI](https://github.com/DEEIX-AI/cpui). It keeps track of where you stopped, what you finished, and when to check back. The current interface is in Simplified Chinese.

[中文使用指南](docs/USAGE.md) · [盯盘与去重](docs/MARKET.md) · [手机访问](docs/MOBILE.md) · [双机同步](docs/SYNC.md) · [Agent CLI](docs/CLI.md) · [产品规划](docs/PRODUCT.md)

## Using Chime

- **Resume a task.** Write a title, add steps and an optional deadline. Save a reading position, a question, a next action or a note. A later note preserves your last reading position.
- **Review a day.** Checking or reopening a step or task automatically adds a dated entry. Answers link to their questions, including across days.
- **Set a reminder.** Schedule one independently or link it to a task. The HPC template separates a queue check from an allocation. Start with the actual grant time, preview warnings, renew or release early.
- **Close the panel and keep working.** Click the pet, the tray menu or launch Chime again to reopen it. Drag the label above the pet to move it. Closing a window leaves the reminder service running. Quit through Settings or the tray to stop it.
- **Work on two computers.** [Pair macOS and Ubuntu](docs/SYNC.md) over an existing SSH connection or an optional private relay. Each computer stores a full local copy. Pending changes merge when they reconnect.
- **Watch a price.** Add multiple levels for a mainland Chinese stock or ETF under 盯盘. Each running desktop [checks timestamped quotes independently](docs/MARKET.md). Online peers coordinate alerts and acknowledgments. If both lose contact, both may notify.
- **Continue on a phone.** Enable 手机访问 in Settings and [forward the loopback port](docs/MOBILE.md). The browser companion can add tasks, log progress, reschedule reminders and acknowledge price alerts.
- **Let a script help.** The [JSON CLI](docs/CLI.md) reads and edits tasks, steps, progress, reminders, HPC plans and price rules. Review changes, including deletions, under 记录 → 修改记录.

Submitted changes are saved automatically to a private local workspace. System notifications are optional and off by default. With them off, Chime shows a small local notification and keeps the item in the panel. If Chime is not running, it checks overdue items at the next launch.

## Build and run

Use a current stable Rust toolchain. On Ubuntu install the [Linux build dependencies](.github/workflows/ci.yml).

```bash
cargo run --release --locked -p chime-desktop
# Disposable sample workspace, no shared file or system notifications
cargo run --release --locked -p chime-desktop -- --demo
```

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
| `CHIME_SYNC_PATH` | Enable explicit [v1 file exchange](docs/SYNC_SCHEMA.md) in Settings for tasks, steps and price rules. This legacy file omits progress entries, reminders and preferences. |

Device sync is opt-in. The shared history includes original edits, deleted content, request IDs and labels. SSH aliases, keys and notification settings remain on each computer. The optional Linux relay stores plaintext data in the chosen account. [Setup, troubleshooting and limitations](docs/SYNC.md).

The [analysis example](examples/push_analysis_alert.py) writes a separate file for `--import-rules`. Each price level has its own ID and receipt. Quotes use `/usr/bin/curl` over HTTPS to Tencent and Sina. These services receive the symbols you monitor. Quote availability and timing can vary. See the [market calendar](docs/CALENDAR.md) for the supported sessions and years. Chime cannot place trades.

Phone access requires `/usr/bin/python3` 3.9+ and a connection to the desktop. It starts only when enabled. The [roadmap](docs/PRODUCT.md) covers native mobile clients, animated sprite packs, Verre, clipboard history and file transfer.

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
