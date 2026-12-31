# Security Policy

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately via GitHub Security Advisories:
- Open the repository **Security** tab → **Advisories** → **Report a vulnerability**.

Include reproduction steps, affected component (`agy-statusline`, `agy-tools`, or `web/`), and potential impact.

## Security Model & Scope

- **Local-first design:** `agy-tools serve` enforces strict `Host` and `Origin` checks and rejects reverse-proxy headers (`X-Forwarded-For`, `Forwarded`, `X-Real-IP`, `CF-Connecting-IP`, `Via`) on `/api/*`. It is intended for local loopback or trusted private networks, not direct public internet exposure.
- **Credential storage:** Account tokens (`agy-tools-accounts.json`), SQLite analytics (`agy-stats.db`), and optional OAuth client overrides (`agy-tools-oauth.json`) are stored locally under `$AGY_CLI_DIR` with `0o600` permissions on Unix.
- **Self-update:** Downloads verify streaming SHA-256 checksums over HTTPS with atomic replacement and rollback, but offline cryptographic signatures on `SHA256SUMS.txt` are not yet implemented.
