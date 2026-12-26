# Security Policy

## Reporting a Vulnerability

If you discover a security or privacy issue in Chime (for example: unintentional leakage of local data, clipboard handling issues, unsafe file writes, or sync injection):

1. Please **do not** open a public issue containing exploit details or sensitive data.
2. Report it privately via [GitHub Security Advisories](https://github.com/LiYian2/chime/security/advisories/new) or contact the repository maintainer directly.
3. Include minimal reproduction steps, OS/version, and affected commit/tag.

## Scope & Privacy Design

- Chime is local-first and does not collect telemetry.
- Sync files (`sync_state.json`) should only contain task metadata and user-defined alert parameters — never store brokerage credentials, passwords, or API tokens in synced notes.
