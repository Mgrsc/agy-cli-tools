# agy-cli-tools

[English](./README.md) · **简体中文**

[![CI](https://img.shields.io/github/actions/workflow/status/Mgrsc/agy-cli-tools/release.yml?style=flat-square)](https://github.com/Mgrsc/agy-cli-tools/actions/workflows/release.yml)
[![Release](https://img.shields.io/github/v/release/Mgrsc/agy-cli-tools?style=flat-square)](https://github.com/Mgrsc/agy-cli-tools/releases)
[![License](https://img.shields.io/github/license/Mgrsc/agy-cli-tools?style=flat-square)](./LICENSE)

**agy-cli-tools** 为 Antigravity CLI 提供 5 ms 以内的 Rust 状态栏（`agy-statusline`）与一体化配套工具箱（`agy-tools` / `agt`），集成多账号 OAuth 切换、5h/7d 文本与图片实时配额监控、轻量自动预热、SQLite 成本统计、0-Token 消耗诊断与按需授权 `agy -p` 深度审查、实证驱动自动压缩阈值调优、CLI 配置管理与内嵌 Web 控制台。

## 快速开始

一键安装最新 Linux 预编译版本（自动下载、校验 SHA-256、创建 `agt` / `agy-tools` / `agy-statusline` 软链并在 `settings.json` 中启用状态栏）：

```bash
curl -fsSL https://raw.githubusercontent.com/Mgrsc/agy-cli-tools/main/scripts/install.sh | bash
```

验证安装：

```bash
agy-statusline --preview
agt --version
```

<details>
<summary>指定版本安装或从源码构建</summary>

指定版本安装：

```bash
curl -fsSL https://raw.githubusercontent.com/Mgrsc/agy-cli-tools/main/scripts/install.sh | AGY_VERSION=v0.1.0 bash
```

从源码构建（需要 Rust edition 2021 与 [Bun](https://bun.sh/)）：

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

状态栏上下文段输出示例：

```text
ctx ▰▰▱▱▱▱ 27% (286k/1M · C 98%)
    │      │    │         └─ 提示词缓存命中率 (cache_read / total_current_input)
    │      │    └─────────── 当前上下文 Token 数 / 上下文窗口上限
    │      └──────────────── 上下文窗口占用百分比
    └─────────────────────── 自适应进度条
```

## 核心特性

- **低延迟状态栏（`agy-statusline`）：** 支持 TrueColor 多行排版，展示 Agent 状态（`● READY`、`◆ THINK`、`⚙ WORK`、`▸ TOOL`、`! CONFIRM`）、紧凑模型胶囊、执行模式、工作区与 Git 状态、当前账号徽标（`@alias`）、图片配额、带缓存命中率的自适应上下文进度条、5h/7d 配额倒计时及实时工具/子代理活动行。
- **多账号库与一键切换（`agt auth` / `agt sw`）：** 导入当前已登录 `agy` 账号或通过 Google OAuth 新增账号，支持别名管理、一键切换凭据以及 `-c` 自动续聊当前工作区最近会话。
- **实时配额监控与自适应预热（`agt q -l` / `agt warmup`）：** 跨账号查询 5h/7d 文本配额池与图片生成剩余额度，支持 `adaptive`（基于 `agy-stats.db` 自动学习工作日/周末作息与 5h 燃烧耗时，配合静默锁窗、多账号错峰与闲置休眠）、`scheduled`（定时作息）与 `immediate`（24/7 立即）三种预热策略，并可在 CLI 与 Web 控制台自定义配置。
- **SQLite 用量与成本分析（`agt sum`、`sessions`、`requests`、`tools`）：** 增量索引 `transcript.jsonl`、`conversation_summaries.db` 与本地遥测日志至独立 SQLite WAL 数据库，支持 `table` / `json` / `md` 输出。
- **Token 消耗诊断与优化顾问（Web `#/advisor` 与单会话树视图）：** 先由 Rust 零 Token 预处理 SQLite 记录、缓存冷启浪费、高水位拖尾、闲置 MCP 工具声明、高频重复读文件与配置体积，压缩为 `<= 10 KB`（单会话树 `<= 12 KB`）脱敏摘要包（不含任何对话原文与密钥）；即时给出 7 类确定性诊断、一键禁用闲置 MCP 与自动压缩配置直达，并支持显式授权调用一次性只读 `agy -p` 深度审查（可选模型且强制拦截 `XHigh`/`Max`，附加 `--mode plan --sandbox --settings '{"mcpServers":{}}'`，本地缓存历史报告）。
- **实证驱动自动压缩阈值调优（Web `AgyConfig`）：** 基于历史上下文曲线、配额拐点与质量拐点模拟 `quota_saver` / `balanced` / `continuity` 三档策略，支持小窗口模型风险预警与可选后台自动调优。
- **内嵌 Web 控制台（`agt serve`）：** 通过 `rust-embed` 打入单二进制，提供主页概览、账号与配额、消耗诊断、历史会话与子代理树、请求明细、工具统计、定价工坊、**状态栏可视化配置工坊**（实时终端预览 + 拖拽编排行与模块）以及 **AgyConfig**（参数、模型选择、MCP 服务、Shell Hook、技能/规则、备份与环境变量）。
- **Linux 后台服务与自更新（`agt svc` / `agt up`）：** 管理 `systemd --user` 单元并自动捕获 `agy-tools.env` 与 `--linger` 开机常驻，支持 HTTPS 流式 SHA-256 校验自更新与失败回滚。

## 工作原理

```mermaid
flowchart LR
  CLI["Antigravity CLI (agy)"] -->|stdin JSON| SL["agy-statusline"]
  SL -->|telemetry JSONL| DB[("agy-stats.db (SQLite WAL)")]
  CLI -->|transcripts & summaries.db| Tools["agy-tools / agt"]
  Tools -->|incremental index| DB
  Tools -->|active cache JSON| SL
  Tools -->|embedded Web UI + SSE| Browser["Dashboard (:3845)"]
```

| 二进制 | 职责 | 运行开销 |
| :--- | :--- | :--- |
| `agy-statusline` | 无状态 Antigravity CLI 状态栏渲染器 | ~980 KB 二进制、~4 ms 启动、零运行期依赖 |
| `agy-tools`（`agt`） | 多账号库、实时配额、自动预热、成本分析、消耗诊断、AgyConfig 与内嵌 Web UI | 单文件自包含二进制（`rust-embed`） |

使用同一份真实 Antigravity CLI stdin 载荷连续实测 20 次端到端耗时：

| 实现方案 | 平均耗时 | P50 | 最小值 |
| :--- | :---: | :---: | :---: |
| **`agy-statusline`（Rust）** | **3.99 ms** | **3.97 ms** | **3.85 ms** |
| Bash + `jq` | 21.48 ms | 20.60 ms | 19.74 ms |
| Python（`agy-hud`） | 99.28 ms | 96.95 ms | 91.55 ms |

## 常用用法

### 状态栏（`agy-statusline`）

Antigravity CLI 会以无参方式调用 `agy-statusline` 并通过 `stdin` 传入会话 JSON。手动调试选项：

```bash
agy-statusline --preview
agy-statusline --version
agy-statusline < ~/.gemini/antigravity-cli/last_statusline.json
```

### 配套命令行（`agt` / `agy-tools`）

`agt` 与 `agy-tools` 均完整可用；高频子命令支持短别名（`sw`、`q` / `-l`、`who`、`sum`、`svc`、`up`、`sl`、`auth ls`、`auth rm`）。

```bash
# 账号库与切号
agt auth import
agt auth login
agt auth ls
agt auth alias <account> <name>
agt auth warmup <account> on
agt who
agt sw <idx|alias|email>
agt sw <target> -c

# 配额、自适应预热、成本分析、定价、Shell 环境变量与自更新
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

# 状态栏一键配置（`statusline` / `sl`）
agt sl install
agt sl status
agt sl uninstall

# Web 控制台（默认 http://127.0.0.1:3845）
agt serve
agt serve --host 127.0.0.1 --port 3845

# 后台常驻服务（Linux systemd --user）
agt svc install --linger
agt svc status
agt svc logs -f
agt svc restart
agt svc uninstall
```

## 配置说明

### 环境变量

| 变量名 | 必填 | 默认值 | 说明 |
| :--- | :---: | :--- | :--- |
| `AGY_CLI_DIR` | 否 | `~/.gemini/antigravity-cli` | Antigravity CLI 与 `agy-tools` 状态根目录 |
| `AGY_STATUSLINE_CONFIG` | 否 | `$AGY_CLI_DIR/agy-statusline.json` | 自定义状态栏配置文件路径 |
| `AGY_STATUSLINE_THEME` | 否 | — | 覆盖状态栏主题名称 |
| `AGY_STATS_DB` | 否 | `$AGY_CLI_DIR/agy-stats.db` | 自定义 SQLite 统计数据库路径 |
| `AGY_TOOLS_ACCOUNTS` | 否 | `$AGY_CLI_DIR/agy-tools-accounts.json` | 自定义账号库 JSON 路径 |
| `AGY_OAUTH_CLIENT_ID` | 否 | 内置默认值 | `agt auth login` 与令牌刷新使用的 Google OAuth Client ID（也可写入 `$AGY_CLI_DIR/agy-tools-oauth.json`） |
| `AGY_OAUTH_CLIENT_SECRET` | OAuth 时必填 | — | `agt auth login` 与令牌刷新使用的 Google OAuth Client Secret（也可在 `$AGY_CLI_DIR/agy-tools-oauth.json` 中配置 `client_secret`） |
| `AGY_TOOLS_UPDATE_BASE_URL` | 否 | `https://api.github.com` | 覆盖发布 API 地址（除 localhost 外强制 HTTPS） |
| `AGY_TOOLS_UPDATE_TOKEN` | 否 | — | 可选发布 API 令牌（仅发往配置的同源地址） |
| `NO_COLOR` | 否 | — | 禁用 ANSI 终端色彩输出 |

### 状态栏配置（`agy-statusline.json`）

可直接编辑 `~/.gemini/antigravity-cli/agy-statusline.json`，或在 Web 端**状态栏配置工坊**中可视化调整（`Ctrl/Cmd + S` 原子落盘）。所有字段均为可选。

<details>
<summary>完整状态栏配置字段</summary>

| 字段 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `theme` | `"auto"` | `"auto"`（跟随 CLI `colorScheme`）、`"tokyo-night"`、`"catppuccin-macchiato"`、`"nord"`、`"gruvbox-dark"` |
| `bar_style` | `"parallelogram"` | `"parallelogram"`（`▰▱`）、`"line"`（`━─`）、`"dot"`（`●○`）、`"block"`（`█░`） |
| `row1_modules` | `["state","model","mode","path","git","account","image_quota","server","status"]` | 第 1 行模块顺序（可选：`state`、`model`、`mode`、`path`、`git`、`account`、`image_quota`、`server`、`status`、`context`、`quota`、`activity`） |
| `row2_modules` | `["context","quota"]` | 第 2 行模块顺序（自动带 `› ` 前缀） |
| `rows` | `[]` | 可选自定义多行编排（最多 6 行；非空时覆盖 `row1_modules` / `row2_modules`） |
| `show_activity_line` | `true` | 显示合并后的工具与子代理实时活动行 |
| `show_cache_hit` | `true` | 在上下文详情中显示提示词缓存命中率 |
| `show_quota_reset` | `true` | 在配额条目上显示紧凑重置倒计时 |
| `show_git_ahead_behind` | `true` | 显示 `↑N` / `↓N` 领先/落后分支提交数 |
| `show_account_badge` | `true` | 从 `agy-tools` 本地缓存读取并显示当前账号 `@alias` |
| `show_image_quota` | `true` | 显示图片生成剩余配额百分比 |
| `show_server_badge` | `true` | `agy-tools serve` 运行时显示 `● :port` OSC 8 链接 |
| `show_default_mode` | `false` | 模式为 `default` 时依然显示模式标签 |
| `show_sandbox_when_off` | `false` | 沙箱关闭时显示 `sbx off` |
| `compact_model_name` | `true` | 精简模型名称（如 `Gemini 4 Neon` → `G4 Neon`） |
| `show_model_variant` | `true` | 显示推理强度 / 模型变体后缀 |
| `path_levels` | `1` | 目录路径显示层级（`1`–`6`） |
| `context_warn_pct` / `context_crit_pct` | `70.0` / `85.0` | 上下文警告 / 严重阈值百分比 |
| `quota_warn_pct` / `quota_crit_pct` | `40.0` / `15.0` | 剩余配额警告 / 严重阈值百分比 |
| `tools_max_visible` / `agents_max_visible` | `4` / `2` | 活动行最多展示的工具数（`0`–`12`）与子代理数（`0`–`8`） |
| `git_timeout_ms` | `150` | `git status` 超时毫秒数，超时回退读取 `.git/HEAD`（`30`–`2000`） |
| `telemetry_enabled` | `true` | 追加本地配额/缓存遥测快照供 `agy-tools` 统计分析 |

</details>

## 使用限制

- `agt svc`（`systemd --user`）与 `agt up` 预编译发布资产目前仅支持 Linux。
- `agt serve` 对 `/api/*` 强制校验 `Host` / `Origin` 并拦截反代头，定位于本机回环或可信内网使用，不适合直接暴露至公网。
- 自更新已通过 HTTPS 与流式 SHA-256 校验保护，但尚未对 `SHA256SUMS.txt` 实施离线公钥签名验证。

## 本地开发

```bash
# 类型检查并构建内嵌 Web UI
(cd web && bun install --frozen-lockfile && bun run build)

# 运行 Rust 工作区测试与静态检查
cargo test --workspace
cargo clippy --workspace --all-targets
```

PR 规范请参考 [CONTRIBUTING.md](./CONTRIBUTING.md)，安全漏洞上报请见 [SECURITY.md](./SECURITY.md)。

## 许可证

[Apache-2.0](./LICENSE)
