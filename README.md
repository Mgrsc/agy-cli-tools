# agy-cli-tools

**English** · [简体中文](./README.zh-CN.md)

[![CI](https://img.shields.io/github/actions/workflow/status/Mgrsc/agy-cli-tools/release.yml?style=flat-square)](https://github.com/Mgrsc/agy-cli-tools/actions/workflows/release.yml)
[![Release](https://img.shields.io/github/v/release/Mgrsc/agy-cli-tools?style=flat-square)](https://github.com/Mgrsc/agy-cli-tools/releases)
[![License](https://img.shields.io/github/license/Mgrsc/agy-cli-tools?style=flat-square)](./LICENSE)

**agy-cli-tools** provides a sub-5 ms Rust status line (`agy-statusline`) and an all-in-one companion toolkit (`agy-tools` / `agt`) for Antigravity CLI, combining multi-account OAuth switching, live 5h/7d text and image quota monitoring, auto-warmup, SQLite cost analytics, 0-Token consumption diagnostics with optional one-shot `agy -p` optimization review, evidence-based auto-compact tuning, CLI configuration management, and an embedded Web dashboard.

## Quick Start

Install the latest Linux release with one command (downloads, verifies SHA-256, links `agt` / `agy-tools` / `agy-statusline`, and enables the status line in `settings.json`):

```bash
curl -fsSL https://raw.githubusercontent.com/Mgrsc/agy-cli-tools/main/scripts/install.sh | bash
```

Verify the installation:

```bash
agy-statusline --preview
agt --version
```

<details>
<summary>Pin a version or build from source</summary>

Install a specific version:

```bash
curl -fsSL https://raw.githubusercontent.com/Mgrsc/agy-cli-tools/main/scripts/install.sh | AGY_VERSION=v0.1.0 bash
```

Build from source (requires Rust edition 2021 and [Bun](https://bun.sh/)):

```bash
git clone https://github.com/Mgrsc/agy-cli-tools.git
cd agy-cli-tools

(cd web && bun install --frozen-lockfile && bun run build)
cargo build --release --workspace

mkdir -p ~/.gemini/antigravity-cli/bin ~/.local/bin
install -m 755 target/release/agy-statusline ~/.gemini/antigravity-cli/bin/agy-statusline
install -m 755 target/release/agy-tools ~/.gemini/antigravity-cli/bin/agy-tools
ln -sfn agy-tools ~/.gemini/antigravity-cli/bin/agt
ln -sfn ~/.gemini/antigravity-cli/bin/agy-statusline ~/.local/bin/agy-statusline
ln -sfn ~/.gemini/antigravity-cli/bin/agy-tools ~/.local/bin/agy-tools
ln -sfn ~/.gemini/antigravity-cli/bin/agy-tools ~/.local/bin/agt
agt statusline install
```

</details>

Example status line context segment:

```text
ctx ▰▰▱▱▱▱ 27% (286k/1M · C 98%)
    │      │    │         └─ Prompt cache hit rate (cache_read / total_current_input)
    │      │    └─────────── Current context tokens / context window limit
    │      └──────────────── Context window usage percentage
    └─────────────────────── Adaptive progress bar
```

## Features

- **Low-latency status line (`agy-statusline`):** TrueColor multi-row layout with agent state (`● READY`, `◆ THINK`, `⚙ WORK`, `▸ TOOL`, `! CONFIRM`), compact model pill, execution mode, workspace and Git status, active account badge (`@alias`), image quota, adaptive context bar with cache hit rate, 5h/7d quota countdowns, and a live tool/subagent activity line.
- **Multi-account vault & switcher (`agt auth` / `agt sw`):** Import the active `agy` account or add accounts via Google OAuth, assign aliases, switch credentials in one command, and optionally resume the latest workspace session (`-c`).
- **Live quota monitor & adaptive auto-warmup (`agt q -l` / `agt warmup`):** Track real-time 5h/7d text pools and image generation quotas across all saved accounts, with configurable `adaptive` (learns weekday/weekend work hours and 5h burn duration from `agy-stats.db` with phase-lock hold windows, multi-account staggering, and idle pause), `scheduled`, or `immediate` 5h-window auto-warmup.
- **SQLite cost & usage analytics (`agt sum`, `sessions`, `requests`, `tools`):** Incrementally index `transcript.jsonl`, `conversation_summaries.db`, and local telemetry snapshots into an independent SQLite WAL database (`table`, `json`, or `md` output).
- **Token consumption advisor (Web `#/advisor` & session-tree view):** Zero-token Rust preprocessing compresses SQLite usage, cache cold misses, high-water tails, idle MCP tool declarations, repeated file reads, and config footprints into a redacted `<= 10 KB` (`<= 12 KB` per session tree) JSON digest with no raw conversation text or secrets. Provides 7 deterministic findings, one-click idle MCP disable, auto-compact deep-link, and optional explicit-authorization one-shot read-only `agy -p` AI review (selectable model with `XHigh`/`Max` blocked, `--mode plan --sandbox --settings '{"mcpServers":{}}'`, and local report history).
- **Evidence-based auto-compact advisor (Web `AgyConfig`):** Simulates `quota_saver`, `balanced`, and `continuity` thresholds against historical context curves, quota knee, and quality knee, with small-window model warnings and optional background auto-tuning.
- **Embedded Web dashboard (`agt serve`):** Single self-contained binary (`rust-embed`) serving Overview, Accounts & Quota, Token Advisor, Sessions & Subagent tree, Requests, Tools, Pricing Studio, **Visual Statusline Studio** (live ANSI preview + drag-and-drop row/module layout), and **AgyConfig** (settings, model picker, MCP servers, shell hooks, skills/rules, backups, and env vars).
- **Linux background service & self-update (`agt svc` / `agt up`):** Manage a `systemd --user` unit with `agy-tools.env` capture and `--linger` persistence, plus HTTPS streaming SHA-256 self-updates with automatic rollback.

## How It Works

```mermaid
flowchart LR
  CLI["Antigravity CLI (agy)"] -->|stdin JSON| SL["agy-statusline"]
  SL -->|telemetry JSONL| DB[("agy-stats.db (SQLite WAL)")]
  CLI -->|transcripts & summaries.db| Tools["agy-tools / agt"]
  Tools -->|incremental index| DB
  Tools -->|active cache JSON| SL
  Tools -->|embedded Web UI + SSE| Browser["Dashboard (:3845)"]
```

| Binary | Role | Footprint |
| :--- | :--- | :--- |
| `agy-statusline` | Stateless Antigravity CLI status line renderer | ~980 KB binary, ~4 ms startup, zero runtime deps |
| `agy-tools` (`agt`) | Account vault, live quota, auto-warmup, analytics, advisor, AgyConfig, and embedded Web UI | Single self-contained binary (`rust-embed`) |

Measured end-to-end across 20 runs with the same real Antigravity CLI stdin payload:

| Implementation | Average | P50 | Min |
| :--- | :---: | :---: | :---: |
| **`agy-statusline` (Rust)** | **3.99 ms** | **3.97 ms** | **3.85 ms** |
| Bash + `jq` | 21.48 ms | 20.60 ms | 19.74 ms |
| Python (`agy-hud`) | 99.28 ms | 96.95 ms | 91.55 ms |

## Usage

### Status Line (`agy-statusline`)

Antigravity CLI invokes `agy-statusline` with no arguments and pipes session JSON to `stdin`. Manual options:

```bash
agy-statusline --preview
agy-statusline --version
agy-statusline < ~/.gemini/antigravity-cli/last_statusline.json
```

### Companion CLI (`agt` / `agy-tools`)

Both `agt` and `agy-tools` are supported; high-frequency subcommands also accept short aliases (`sw`, `q` / `-l`, `who`, `sum`, `svc`, `up`, `sl`, `auth ls`, `auth rm`).

```bash
# Account vault & switching
agt auth import
agt auth login
agt auth ls
agt auth alias <account> <name>
agt auth warmup <account> on
agt who
agt sw <idx|alias|email>
agt sw <target> -c

# Quota, adaptive warmup, analytics, pricing, shell env & self-update
agt q -l
agt warmup
agt warmup plan
agt warmup config --mode adaptive --stagger on
agt sum --range 7d --format json
agt sessions --range 30d --include-subagents --sort cost
agt pricing sync
eval "$(agt env)"
agt up --check
agt up

# Status line setup in settings.json (`statusline` / `sl`)
agt sl install
agt sl status
agt sl uninstall

# Web dashboard (default http://127.0.0.1:3845)
agt serve
agt serve --host 127.0.0.1 --port 3845

# Persistent background service (Linux systemd --user)
agt svc install --linger
agt svc status
agt svc logs -f
agt svc restart
agt svc uninstall
```

## Configuration

### Environment Variables

| Variable | Required | Default | Description |
| :--- | :---: | :--- | :--- |
| `AGY_CLI_DIR` | No | `~/.gemini/antigravity-cli` | Base directory for Antigravity CLI and `agy-tools` state |
| `AGY_STATUSLINE_CONFIG` | No | `$AGY_CLI_DIR/agy-statusline.json` | Custom status line configuration path |
| `AGY_STATUSLINE_THEME` | No | — | Override status line theme name |
| `AGY_STATS_DB` | No | `$AGY_CLI_DIR/agy-stats.db` | Custom SQLite analytics database path |
| `AGY_TOOLS_ACCOUNTS` | No | `$AGY_CLI_DIR/agy-tools-accounts.json` | Custom account vault JSON path |
| `AGY_OAUTH_CLIENT_ID` | No | Built-in default | Google OAuth client ID for `agt auth login` and token refresh (or set in `$AGY_CLI_DIR/agy-tools-oauth.json`) |
| `AGY_OAUTH_CLIENT_SECRET` | For OAuth | — | Google OAuth client secret for `agt auth login` and token refresh (or set `client_secret` in `$AGY_CLI_DIR/agy-tools-oauth.json`) |
| `AGY_TOOLS_UPDATE_BASE_URL` | No | `https://api.github.com` | Override release API base URL (HTTPS required except localhost) |
| `AGY_TOOLS_UPDATE_TOKEN` | No | — | Optional release API token (sent only to the configured base origin) |
| `NO_COLOR` | No | — | Disable ANSI color output |

### Status Line JSON (`agy-statusline.json`)

Edit `~/.gemini/antigravity-cli/agy-statusline.json` directly or via the Web **Statusline Studio** (`Ctrl/Cmd + S` writes atomically). All keys are optional.

<details>
<summary>Full statusline configuration keys</summary>

| Key | Default | Description |
| :--- | :--- | :--- |
| `theme` | `"auto"` | `"auto"` (follows CLI `colorScheme`), `"tokyo-night"`, `"catppuccin-macchiato"`, `"nord"`, `"gruvbox-dark"` |
| `bar_style` | `"parallelogram"` | `"parallelogram"` (`▰▱`), `"line"` (`━─`), `"dot"` (`●○`), `"block"` (`█░`) |
| `row1_modules` | `["state","model","mode","path","git","account","image_quota","server","status"]` | Ordered module IDs on Row 1 (`state`, `model`, `mode`, `path`, `git`, `account`, `image_quota`, `server`, `status`, `context`, `quota`, `activity`) |
| `row2_modules` | `["context","quota"]` | Ordered module IDs on Row 2 (prefixed with `› `) |
| `rows` | `[]` | Optional custom multi-row layout (up to 6 rows; overrides `row1_modules` / `row2_modules` when non-empty) |
| `show_activity_line` | `true` | Show merged live tool and subagent activity line |
| `show_cache_hit` | `true` | Show prompt cache hit percentage inside context details |
| `show_quota_reset` | `true` | Show compact reset countdowns on quota entries |
| `show_git_ahead_behind` | `true` | Show `↑N` / `↓N` ahead/behind indicators |
| `show_account_badge` | `true` | Show active account `@alias` from `agy-tools` local cache |
| `show_image_quota` | `true` | Show remaining image generation quota percentage |
| `show_server_badge` | `true` | Show `● :port` OSC 8 link when `agy-tools serve` is running |
| `show_default_mode` | `false` | Display mode label even when mode is `default` |
| `show_sandbox_when_off` | `false` | Display `sbx off` when sandbox is disabled |
| `compact_model_name` | `true` | Shorten model names (`Gemini 4 Neon` → `G4 Neon`) |
| `show_model_variant` | `true` | Show reasoning effort / model variant suffix |
| `path_levels` | `1` | Directory path depth (`1`–`6`) |
| `context_warn_pct` / `context_crit_pct` | `70.0` / `85.0` | Context warning / critical thresholds |
| `quota_warn_pct` / `quota_crit_pct` | `40.0` / `15.0` | Remaining quota warning / critical thresholds |
| `tools_max_visible` / `agents_max_visible` | `4` / `2` | Max visible tools (`0`–`12`) and subagents (`0`–`8`) on the activity line |
| `git_timeout_ms` | `150` | Timeout for `git status` before falling back to `.git/HEAD` (`30`–`2000`) |
| `telemetry_enabled` | `true` | Append local quota/cache telemetry snapshots for `agy-tools` analytics |

</details>

## Limitations

- `agt svc` (`systemd --user`) and `agt up` prebuilt release assets currently target Linux only.
- `agt serve` enforces strict `Host` / `Origin` checks and blocks reverse-proxy headers on `/api/*`, and is intended for local loopback or trusted private network use rather than public internet exposure.
- Self-update verifies streaming SHA-256 checksums over HTTPS, but does not yet verify an offline cryptographic signature on `SHA256SUMS.txt`.

## Development

```bash
# Type-check and build embedded Web UI
(cd web && bun install --frozen-lockfile && bun run build)

# Run Rust workspace tests and lints
cargo test --workspace
cargo clippy --workspace --all-targets
```

See [CONTRIBUTING.md](./CONTRIBUTING.md) for PR guidelines and [SECURITY.md](./SECURITY.md) for vulnerability reporting.

## License

[Apache-2.0](./LICENSE)
