# Security Policy

## Reporting a Vulnerability

Use a private channel for security or privacy reports.

1. Please **do not** open a public issue containing exploit details or sensitive data.
2. Report it privately via [GitHub Security Advisories](https://github.com/LiYian2/chime/security/advisories/new) or contact the repository maintainer directly.
3. Include minimal reproduction steps, OS/version, and affected commit/tag.

## Scope & Privacy Design

- Chime is local-first and does not collect telemetry.
- Keep the local data directory private. The workspace, [bookmarks](docs/BOOKMARKS.md), quote references and any saved [Verre session](docs/VERRE.md) or [push configuration](docs/PUSH.md) are plaintext. Avoid putting this directory in a shared drive.
- [Device sync](docs/SYNC.md) includes original writes, deleted records, free text, actor labels, request IDs, alerts, acknowledgments and daily observations. A relay account can read its copy. Keep secrets out of task titles, notes, quick capture and CLI payloads. The audit log records changes and can be edited by someone with local file access.
- Shelf paths and [clipboard history](docs/TOOLS.md) stay in process memory. Masking is heuristic. Pause capture before copying sensitive data. Any text explicitly pasted or saved in a shared item follows that item's sync policy.
- The local files `bookmarks.json`, `market-state.json`, `verre.session`, `push.json` and `push-state.json` are excluded from Chime sync. Protect the phone access code and the Verre session like passwords. Read-only Verre access is enforced by Chime's client.
- Enabled quote checks send symbols to market data providers. Optional ntfy delivery shares an alert category, count and opaque batch identifier with the configured topic. See the [phone guide](docs/MOBILE.md) for the limits of the loopback gateway.
