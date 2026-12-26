# Contributing to Chime

Thank you for your interest in improving Chime!

## Development Setup

```bash
git clone https://github.com/LiYian2/chime.git
cd chime
cargo test --workspace
cargo run -p chime-desktop
```

### Linux System Dependencies

```bash
sudo apt-get update && sudo apt-get install -y \
  pkg-config libfontconfig1-dev libxkbcommon-dev libwayland-dev \
  libx11-dev libxrandr-dev libxi-dev libxcursor-dev libdbus-1-dev
```

## Before Opening a Pull Request

1. Format code: `cargo fmt --all`
2. Pass lints: `cargo clippy --workspace --all-targets -- -D warnings`
3. Pass tests: `cargo test --workspace`
4. Keep changes focused and small. Add unit tests in `crates/chime-core/tests/` for schema, merge, or market-code changes.
5. **Do not commit** personal paths, API tokens, real brokerage data, `sync_state.json`, or copyrighted character sprites.

## Commit Style

Use concise Conventional Commits prefixes (`feat:`, `fix:`, `docs:`, `chore:`, `ci:`, `refactor:`, `test:`).
