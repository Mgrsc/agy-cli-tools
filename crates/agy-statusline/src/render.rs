use crate::config::{cli_dir, Config, ACTIVITY_MODULE};
use crate::git::{format_project_path, GitInfo};
use crate::payload::{ContextWindow, Payload, QuotaItem};
use crate::theme::{Role, Theme, RESET};
use crate::transcript::TranscriptSummary;
use crate::variant::{ModelVariantInfo, VariantKind};
use crate::width::{adaptive_bar_width, truncate_plain, visible_width};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;

const COMPLETED_AGENT_RETENTION_SECS: f64 = 60.0;
const AUTO_COMPACT_ENV: &str = "AGY_CLI_AUTO_COMPACT_OVERRIDE";
const MAX_COMPACT_PERCENT: f64 = 100.0;

#[derive(Deserialize, Default)]
struct ActiveToolsCache {
    #[serde(default)]
    email: String,
    #[serde(default)]
    alias: Option<String>,
    #[serde(default)]
    image_remaining_pct: Option<f64>,
}

#[derive(Deserialize)]
struct RunningServerState {
    pid: u32,
    port: u16,
    url: String,
}

fn load_active_tools_cache() -> Option<ActiveToolsCache> {
    let path = cli_dir().join("agy-tools-active.json");
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn load_running_server_state() -> Option<RunningServerState> {
    let path = cli_dir().join("agy-tools-server.json");
    let raw = fs::read_to_string(path).ok()?;
    let state: RunningServerState = serde_json::from_str(&raw).ok()?;
    if state.port == 0 || state.url.trim().is_empty() || !is_server_pid_alive(state.pid) {
        return None;
    }
    Some(state)
}

#[cfg(target_os = "linux")]
fn is_server_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let cmdline_path = format!("/proc/{pid}/cmdline");
    let Ok(bytes) = fs::read(cmdline_path) else {
        return false;
    };
    cmdline_matches_tools_server(&bytes)
}

#[cfg(any(target_os = "linux", test))]
fn cmdline_matches_tools_server(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }
    let mut parts = bytes
        .split(|&b| b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part));
    let Some(argv0) = parts.next() else {
        return false;
    };
    let basename = argv0.rsplit('/').next().unwrap_or(argv0.as_ref());
    if basename == "agy-tools" || basename == "agy-stats" {
        return true;
    }
    basename == "agt" && parts.any(|arg| arg == "serve")
}

#[cfg(not(target_os = "linux"))]
fn is_server_pid_alive(pid: u32) -> bool {
    pid > 0
}

fn format_server_chip(state: &RunningServerState, theme: &Theme) -> String {
    let dot = theme.fg("●", Role::Green, true);
    let port_text = theme.fg(&format!(":{}", state.port), Role::Cyan, false);
    let url = state.url.trim();
    let safe_url = (url.starts_with("http://") || url.starts_with("https://"))
        && !url.chars().any(|c| c.is_control());
    if safe_url {
        format!("\x1b]8;;{url}\x1b\\{dot} {port_text}\x1b]8;;\x1b\\")
    } else {
        format!("{dot} {port_text}")
    }
}

#[derive(Clone, Debug)]
struct ParsedModel {
    clean_name: String,
    effort: String,
    model_id: String,
}

#[derive(Clone, Debug)]
struct QuotaPool {
    label_5h: String,
    item_5h: Option<QuotaItem>,
    label_7d: String,
    item_7d: Option<QuotaItem>,
}

pub fn render_hud(
    payload: &Payload,
    cfg: &Config,
    theme: &Theme,
    git: Option<&GitInfo>,
    transcript: &TranscriptSummary,
    model_variant: Option<&ModelVariantInfo>,
    now_ts: f64,
    use_cli_settings: bool,
) -> Vec<String> {
    let term_w = payload.terminal_width.unwrap_or(120).max(36);
    let max_w = term_w.saturating_sub(2);
    let bar_w = adaptive_bar_width(term_w);

    let parsed_model = parse_model(payload);
    let orch_roles = resolve_orchestrator_roles(&parsed_model, payload, use_cli_settings);

    let state_badge = build_state_badge(payload, theme);
    let active_variant = if cfg.show_model_variant {
        model_variant
    } else {
        None
    };
    let (model_full, model_bare) = match &orch_roles {
        Some((p, e)) => {
            let base = build_orchestrator_badge(p, e, theme);
            let full = append_variant_pill(&base, active_variant, theme);
            (full, base)
        }
        None => {
            let base = build_model_badge(&parsed_model, cfg.compact_model_name, theme);
            let full = append_variant_pill(&base, active_variant, theme);
            (full, base)
        }
    };
    let mode_badge = build_mode_badge(payload, cfg.show_default_mode, theme);

    let cwd = payload.effective_cwd();
    let dir_name = format_project_path(&cwd, cfg.path_levels);
    let path_full = build_path(&dir_name, 24, theme);
    let path_compact = build_path(&dir_name, 18, theme);
    let git_full = build_git(git, cfg.show_git_ahead_behind, 22, theme);
    let git_compact = build_git(git, false, 16, theme);

    let chips = build_chips(payload, cfg, theme, use_cli_settings);

    let compact_override = use_cli_settings
        .then(|| std::env::var(AUTO_COMPACT_ENV).ok())
        .flatten();
    let compact_ref = compact_override.as_deref();

    let ctx_full = render_context(
        payload,
        transcript,
        cfg,
        theme,
        ContextRenderOpts {
            bar_w,
            show_ratio: true,
            show_cache: cfg.show_cache_hit,
        },
        compact_ref,
    );
    let ctx_cache = render_context(
        payload,
        transcript,
        cfg,
        theme,
        ContextRenderOpts {
            bar_w,
            show_ratio: false,
            show_cache: cfg.show_cache_hit,
        },
        compact_ref,
    );
    let ctx_short = render_context(
        payload,
        transcript,
        cfg,
        theme,
        ContextRenderOpts {
            bar_w,
            show_ratio: false,
            show_cache: false,
        },
        compact_ref,
    );
    let ctx_mini = render_context(
        payload,
        transcript,
        cfg,
        theme,
        ContextRenderOpts {
            bar_w: 0,
            show_ratio: false,
            show_cache: false,
        },
        compact_ref,
    );

    let pools = select_quota_pools(payload.quota.as_ref(), &parsed_model, orch_roles.as_ref());
    let quota_full = render_quota_pools(&pools, cfg, theme, cfg.show_quota_reset, true);
    let quota_compact = render_quota_pools(&pools, cfg, theme, cfg.show_quota_reset, false);
    let quota_bare = render_quota_pools(&pools, cfg, theme, false, false);

    let rows = cfg.effective_rows();
    let prefix = theme.fg("› ", Role::Muted, false);
    let activity = if cfg.show_activity_line
        && rows.iter().flatten().any(|id| id == ACTIVITY_MODULE)
    {
        let budget = max_w.saturating_sub(visible_width(&prefix));
        render_activity_line(transcript, cfg, theme, budget, now_ts).unwrap_or_default()
    } else {
        String::new()
    };

    let rendered = RenderedModules {
        activity,
        state: state_badge,
        model_full,
        model_bare,
        mode: mode_badge,
        path_full,
        path_compact,
        git_full,
        git_compact,
        chips,
        ctx_full,
        ctx_cache,
        ctx_short,
        ctx_mini,
        quota_full,
        quota_compact,
        quota_bare,
    };

    let mut lines = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        let row_prefix = if idx == 0 { "" } else { prefix.as_str() };
        if let Some(line) = render_configured_row(row, &rendered, row_prefix, max_w) {
            lines.push(line);
        }
    }

    lines.into_iter().map(|ln| format!("{RESET}{ln}")).collect()
}

struct RenderedModules {
    activity: String,
    state: String,
    model_full: String,
    model_bare: String,
    mode: String,
    path_full: String,
    path_compact: String,
    git_full: String,
    git_compact: String,
    chips: ChipSet,
    ctx_full: String,
    ctx_cache: String,
    ctx_short: String,
    ctx_mini: String,
    quota_full: String,
    quota_compact: String,
    quota_bare: String,
}

impl RenderedModules {
    fn value_at(&self, id: &str, level: u8) -> &str {
        match id {
            "state" => &self.state,
            "model" => {
                if level <= 3 {
                    &self.model_full
                } else {
                    &self.model_bare
                }
            }
            "mode" => {
                if level <= 1 {
                    &self.mode
                } else {
                    ""
                }
            }
            "path" => match level {
                0 => &self.path_full,
                1..=2 => &self.path_compact,
                _ => "",
            },
            "git" => match level {
                0 => &self.git_full,
                1..=2 => &self.git_compact,
                _ => "",
            },
            "account" | "image_quota" | "server" | "status" => {
                if level > 3 {
                    return "";
                }
                match id {
                    "account" => &self.chips.account,
                    "image_quota" => &self.chips.image_quota,
                    "server" => &self.chips.server,
                    _ => &self.chips.status,
                }
            }
            "context" => match level {
                0 => &self.ctx_full,
                1..=2 => &self.ctx_cache,
                3..=4 => &self.ctx_short,
                _ => &self.ctx_mini,
            },
            "activity" => &self.activity,
            "quota" => match level {
                0..=1 => &self.quota_full,
                2..=3 => &self.quota_compact,
                _ => &self.quota_bare,
            },
            _ => "",
        }
    }
}

fn render_configured_row(
    module_ids: &[String],
    rendered: &RenderedModules,
    prefix: &str,
    max_w: usize,
) -> Option<String> {
    if module_ids.is_empty() {
        return None;
    }

    let mut fallback: Option<String> = None;
    for level in 0..=5 {
        let mut body = String::new();
        let mut prev_id = "";
        for id in module_ids {
            let part = rendered.value_at(id, level);
            if part.is_empty() {
                continue;
            }
            if !body.is_empty() {
                body.push_str(if prev_id == "path" && id == "git" { " " } else { "  " });
            }
            body.push_str(part);
            prev_id = id;
        }
        if body.is_empty() {
            continue;
        }
        let line = if prefix.is_empty() {
            body
        } else {
            format!("{prefix}{body}")
        };
        if visible_width(&line) <= max_w {
            return Some(line);
        }
        fallback = Some(line);
    }

    fallback
}

fn build_state_badge(payload: &Payload, theme: &Theme) -> String {
    if payload.tool_confirmation_pending.unwrap_or(false) {
        return theme.pill("! CONFIRM", Role::Red, Role::CritBg, true);
    }
    let state = payload
        .agent_state
        .as_deref()
        .unwrap_or("idle")
        .trim()
        .to_lowercase();
    match state.as_str() {
        "" | "idle" | "ready" => theme.fg("● READY", Role::Green, true),
        "thinking" => theme.fg("◆ THINK", Role::Yellow, true),
        "working" | "running" | "streaming" => theme.fg("◉ WORK", Role::Cyan, true),
        "tool_use" | "tool" => theme.fg("▸ TOOL", Role::Magenta, true),
        "initializing" => theme.fg("… INIT", Role::Muted, true),
        other => theme.fg(&format!("● {}", other.to_uppercase()), Role::Text, true),
    }
}

fn parse_model_string(raw: &str, model_id: &str, effort_hint: &str) -> ParsedModel {
    let mut clean = raw.trim().to_string();
    let mut effort = effort_hint.trim().to_lowercase();

    if let (Some(open), Some(close)) = (clean.rfind('('), clean.rfind(')')) {
        if open < close {
            let tag = clean[open + 1..close].trim().to_lowercase();
            if matches!(
                tag.as_str(),
                "xhigh"
                    | "high"
                    | "medium"
                    | "med"
                    | "low"
                    | "minimal"
                    | "thinking"
                    | "max"
                    | "auto"
            ) {
                if effort.is_empty() {
                    effort = tag;
                }
                clean = format!(
                    "{}{}",
                    clean[..open].trim_end(),
                    clean[close + 1..].trim_start()
                )
                .trim()
                .to_string();
            }
        }
    }

    ParsedModel {
        clean_name: if clean.is_empty() {
            "Gemini".to_string()
        } else {
            clean
        },
        effort,
        model_id: if model_id.is_empty() {
            raw.trim().to_string()
        } else {
            model_id.trim().to_string()
        },
    }
}

fn parse_model(payload: &Payload) -> ParsedModel {
    match &payload.model {
        Some(Value::Object(map)) => {
            let id = map.get("id").and_then(Value::as_str).unwrap_or("");
            let display = map
                .get("display_name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(id);
            let effort = map
                .get("effort")
                .or_else(|| map.get("thinking_level"))
                .and_then(Value::as_str)
                .unwrap_or("");
            parse_model_string(display, id, effort)
        }
        Some(Value::String(s)) => parse_model_string(s, s, ""),
        _ => parse_model_string("Gemini", "Gemini", ""),
    }
}

fn shorten_model_name(name: &str) -> String {
    let tokens: Vec<&str> = name.split_whitespace().collect();
    if tokens.len() >= 3 && tokens[0].eq_ignore_ascii_case("gemini") {
        let ver = tokens[1];
        if ver.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return format!("G{ver} {}", tokens[2..].join(" "));
        }
    }
    if tokens.len() >= 3 && tokens[0].eq_ignore_ascii_case("claude") {
        if tokens[1].chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return format!("C{} {}", tokens[1], tokens[2..].join(" "));
        }
        if tokens[2].chars().next().is_some_and(|c| c.is_ascii_digit()) {
            let tail = if tokens.len() > 3 {
                format!(" {}", tokens[3..].join(" "))
            } else {
                String::new()
            };
            return format!("C{} {}{}", tokens[2], tokens[1], tail);
        }
    }
    name.to_string()
}

fn shorten_role_name(name: &str) -> String {
    let tokens: Vec<&str> = name.split_whitespace().collect();
    if tokens.len() >= 2 && tokens[0].eq_ignore_ascii_case("gemini") {
        if tokens.len() >= 3 && tokens[1].chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return tokens[2..].join(" ");
        }
        return tokens[1..].join(" ");
    }
    name.to_string()
}

fn short_effort(effort: &str) -> &str {
    match effort {
        "minimal" => "min",
        "low" => "low",
        "medium" | "med" => "med",
        "high" => "high",
        "xhigh" => "xhigh",
        "max" => "max",
        "thinking" => "think",
        "auto" => "auto",
        other => other,
    }
}

fn build_model_badge(model: &ParsedModel, compact: bool, theme: &Theme) -> String {
    let shown = if compact {
        shorten_model_name(&model.clean_name)
    } else {
        model.clean_name.clone()
    };
    let head = format!(
        "{}{}",
        theme.fg("✦ ", Role::Model, false),
        theme.fg(&shown, Role::Model, true)
    );
    if model.effort.is_empty() {
        head
    } else {
        let eff = short_effort(&model.effort);
        format!(
            "{}{}{}",
            head,
            theme.fg(" · ", Role::Muted, false),
            theme.fg(eff, Role::Subtext, false)
        )
    }
}

fn append_variant_pill(base: &str, variant: Option<&ModelVariantInfo>, theme: &Theme) -> String {
    let Some(info) = variant else {
        return base.to_string();
    };
    if info.variant.is_empty() {
        return base.to_string();
    }
    let pill = match info.kind() {
        VariantKind::Control => theme.pill(&info.variant, Role::Cyan, Role::SurfaceBg, false),
        VariantKind::Experimental => theme.pill(&info.variant, Role::Yellow, Role::WarnBg, true),
        VariantKind::Tiered => theme.pill(&info.variant, Role::Purple, Role::SurfaceBg, false),
        VariantKind::Reroute => {
            let label = format!("→ {}", truncate_plain(&info.variant, 22));
            theme.pill(&label, Role::Orange, Role::WarnBg, false)
        }
    };
    format!("{base} {pill}")
}

fn build_orchestrator_badge(
    planner: &ParsedModel,
    executor: &ParsedModel,
    theme: &Theme,
) -> String {
    let p_name = shorten_role_name(&planner.clean_name);
    let e_name = shorten_role_name(&executor.clean_name);
    let p_txt = if planner.effort.is_empty() {
        p_name
    } else {
        format!("{p_name} {}", short_effort(&planner.effort))
    };
    let e_txt = if executor.effort.is_empty() {
        e_name
    } else {
        format!("{e_name} {}", short_effort(&executor.effort))
    };
    format!(
        "{}{}{}{}{}{}",
        theme.fg("✦ ", Role::Model, false),
        theme.fg("Orch", Role::Model, true),
        theme.fg(" · ", Role::Muted, false),
        theme.fg(&p_txt, Role::Text, false),
        theme.fg(" → ", Role::Muted, false),
        theme.fg(&e_txt, Role::Subtext, false),
    )
}

fn is_orchestrator(model: &ParsedModel, payload: &Payload) -> bool {
    let probe = format!("{} {}", model.clean_name, model.model_id).to_lowercase();
    if probe.contains("orchestrator") || probe.contains("coordinator") {
        return true;
    }
    payload
        .orchestrator
        .as_ref()
        .is_some_and(|o| o.planner.is_some() || o.executor.is_some())
}

fn load_cli_settings() -> Option<Value> {
    let raw = fs::read_to_string(cli_dir().join("settings.json")).ok()?;
    serde_json::from_str(&raw).ok()
}

fn resolve_orchestrator_roles(
    model: &ParsedModel,
    payload: &Payload,
    use_cli_settings: bool,
) -> Option<(ParsedModel, ParsedModel)> {
    let mut eff_clean = model.clean_name.clone();
    let mut eff_id = model.model_id.clone();
    let mut cli_settings: Option<Value> = None;

    if !is_orchestrator(model, payload) {
        if !use_cli_settings {
            return None;
        }
        cli_settings = load_cli_settings();
        let settings_model = cli_settings
            .as_ref()
            .and_then(|v| v.get("model"))
            .and_then(Value::as_str)?
            .trim();
        if settings_model.is_empty() {
            return None;
        }
        let parsed = parse_model_string(settings_model, settings_model, "");
        if !is_orchestrator(&parsed, &Payload::default()) {
            return None;
        }
        eff_clean = parsed.clean_name;
        eff_id = parsed.model_id;
    }

    let mut planner_raw = payload
        .orchestrator
        .as_ref()
        .and_then(|o| o.planner.as_deref())
        .unwrap_or("")
        .trim()
        .to_string();
    let mut executor_raw = payload
        .orchestrator
        .as_ref()
        .and_then(|o| o.executor.as_deref())
        .unwrap_or("")
        .trim()
        .to_string();

    if (planner_raw.is_empty() || executor_raw.is_empty()) && use_cli_settings {
        if cli_settings.is_none() {
            cli_settings = load_cli_settings();
        }
        if let Some(orch) = cli_settings.as_ref().and_then(|v| v.get("orchestrator")) {
            if planner_raw.is_empty() {
                planner_raw = orch
                    .get("planner")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
            if executor_raw.is_empty() {
                executor_raw = orch
                    .get("executor")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
        }
    }

    if planner_raw.is_empty() {
        let probe = format!("{eff_clean} {eff_id}").to_lowercase();
        planner_raw = if probe.contains("argon") || probe.contains("g1-pro") {
            "Gemini 4 Argon".to_string()
        } else if probe.contains("carbon") {
            "Gemini 4 Carbon".to_string()
        } else if probe.contains("opus") {
            "Claude Opus 5.5".to_string()
        } else {
            "Gemini 4 Neon".to_string()
        };
    }
    if executor_raw.is_empty() {
        executor_raw = "Gemini 4 Hydrogen".to_string();
    }

    Some((
        parse_model_string(&planner_raw, &planner_raw, ""),
        parse_model_string(&executor_raw, &executor_raw, ""),
    ))
}

fn build_mode_badge(payload: &Payload, show_default: bool, theme: &Theme) -> String {
    let mode = payload.effective_mode();
    match mode.to_lowercase().as_str() {
        "auto" => theme.fg("⚡ auto", Role::Yellow, true),
        "accept-edits" | "accept_edits" => theme.fg("⚡ edits", Role::Yellow, true),
        "plan" => theme.fg("📋 plan", Role::Cyan, true),
        "default" | "" => {
            if show_default {
                theme.fg("default", Role::Muted, false)
            } else {
                String::new()
            }
        }
        other => theme.fg(&format!("★ {other}"), Role::Magenta, true),
    }
}

fn build_path(dir_name: &str, max_dir: usize, theme: &Theme) -> String {
    if dir_name.is_empty() {
        return String::new();
    }
    theme.fg(&truncate_plain(dir_name, max_dir), Role::Project, true)
}

fn build_git(git: Option<&GitInfo>, include_ab: bool, max_branch: usize, theme: &Theme) -> String {
    let Some(g) = git.filter(|g| !g.branch.is_empty()) else {
        return String::new();
    };
    let mut b = format!(
        "{}{}",
        theme.fg("⎇ ", Role::Muted, false),
        theme.fg(&truncate_plain(&g.branch, max_branch), Role::Branch, false)
    );
    if g.dirty {
        b.push_str(&theme.fg("*", Role::Orange, true));
    }
    if g.untracked {
        b.push_str(&theme.fg("?", Role::Yellow, true));
    }
    if include_ab {
        if g.ahead > 0 {
            b.push(' ');
            b.push_str(&theme.fg(&format!("↑{}", g.ahead), Role::Subtext, false));
        }
        if g.behind > 0 {
            b.push(' ');
            b.push_str(&theme.fg(&format!("↓{}", g.behind), Role::Subtext, false));
        }
    }
    b
}

#[derive(Default)]
struct ChipSet {
    account: String,
    image_quota: String,
    server: String,
    status: String,
}

fn build_chips(
    payload: &Payload,
    cfg: &Config,
    theme: &Theme,
    use_cli_settings: bool,
) -> ChipSet {
    let mut set = ChipSet::default();
    let mut status: Vec<String> = Vec::new();
    if use_cli_settings && (cfg.show_account_badge || cfg.show_image_quota) {
        if let Some(cache) = load_active_tools_cache() {
            if cfg.show_account_badge {
                let prefix = cache.email.split('@').next().unwrap_or("").trim();
                let label = (!prefix.is_empty())
                    .then(|| format!("@{}", truncate_plain(prefix, 12)))
                    .or_else(|| {
                        cache
                            .alias
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(|s| format!("@{}", truncate_plain(s, 12)))
                    });
                if let Some(tag) = label {
                    set.account = theme.fg(&tag, Role::Muted, false);
                }
            }
            if cfg.show_image_quota {
                if let Some(pct) = cache.image_remaining_pct {
                    let role = if pct <= cfg.quota_crit_pct {
                        Role::Red
                    } else if pct <= cfg.quota_warn_pct {
                        Role::Yellow
                    } else {
                        Role::Magenta
                    };
                    set.image_quota = theme.fg(&format!("img {:.0}%", pct.clamp(0.0, 100.0)), role, true);
                }
            }
        }
    }
    if use_cli_settings && cfg.show_server_badge {
        if let Some(server) = load_running_server_state() {
            set.server = format_server_chip(&server, theme);
        }
    }
    let sandbox_on = payload
        .sandbox
        .as_ref()
        .and_then(|s| s.enabled)
        .unwrap_or(false);
    if sandbox_on {
        status.push(theme.pill("sbx", Role::Orange, Role::WarnBg, true));
    } else if cfg.show_sandbox_when_off {
        status.push(theme.fg("sbx off", Role::Muted, false));
    }

    if let Some(vim) = payload
        .vim
        .as_ref()
        .and_then(|v| v.mode.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        status.push(theme.pill(
            &format!("VIM {}", vim.to_uppercase()),
            Role::Cyan,
            Role::SurfaceBg,
            true,
        ));
    }

    if let Some(n) = payload.artifact_count.filter(|&n| n > 0) {
        status.push(theme.fg(&format!("art {n}"), Role::Cyan, true));
    }
    let sub_n = payload.subagent_count_hint();
    if sub_n > 0 {
        status.push(theme.fg(&format!("sub {sub_n}"), Role::Magenta, true));
    }
    if let Some(n) = payload.task_count.filter(|&n| n > 0) {
        status.push(theme.fg(&format!("task {n}"), Role::Yellow, true));
    }
    if let Some(n) = payload.pending_input_count.filter(|&n| n > 0) {
        status.push(theme.pill(&format!("queued {n}"), Role::Red, Role::CritBg, true));
    }
    set.status = status.join("  ");
    set
}

fn make_bar(pct: f64, role: Role, theme: &Theme, width: usize, style: &str) -> String {
    if width == 0 {
        return String::new();
    }
    let clamped = pct.clamp(0.0, 100.0);
    let (fill_ch, empty_ch) = match style {
        "line" => ('━', '─'),
        "dot" => ('●', '○'),
        "block" => ('█', '░'),
        _ => ('▰', '▱'),
    };
    let filled = if clamped <= 0.0 {
        0
    } else {
        ((clamped / 100.0) * width as f64)
            .round()
            .clamp(1.0, width as f64) as usize
    };
    let empty = width.saturating_sub(filled);
    let mut out = String::new();
    if filled > 0 {
        let s: String = std::iter::repeat_n(fill_ch, filled).collect();
        out.push_str(&theme.fg(&s, role, false));
    }
    if empty > 0 {
        let s: String = std::iter::repeat_n(empty_ch, empty).collect();
        out.push_str(&theme.fg(&s, Role::BarEmpty, false));
    }
    out
}

fn format_tokens(n: u64) -> String {
    if n == 0 {
        return "0".to_string();
    }
    if n >= 1_000_000 {
        let mib = n as f64 / 1_048_576.0;
        if (mib - mib.round()).abs() < 0.02 {
            return format!("{}M", mib.round() as u64);
        }
        let val = n as f64 / 1_000_000.0;
        if (val - val.round()).abs() < 0.05 {
            format!("{}M", val.round() as u64)
        } else {
            format!("{val:.1}M")
        }
    } else if n >= 10_000 {
        format!("{}k", (n as f64 / 1000.0).round() as u64)
    } else if n >= 1_000 {
        let val = n as f64 / 1000.0;
        if (val - val.round()).abs() < 0.05 {
            format!("{}k", val.round() as u64)
        } else {
            format!("{val:.1}k")
        }
    } else {
        n.to_string()
    }
}

fn format_duration_compact(seconds: u64) -> String {
    if seconds == 0 {
        return String::new();
    }
    let total_mins = ((seconds + 59) / 60).max(1);
    if total_mins < 60 {
        return format!("{total_mins}m");
    }
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours >= 24 {
        let days = hours / 24;
        let rem_h = hours % 24;
        if rem_h > 0 {
            format!("{days}d{rem_h}h")
        } else {
            format!("{days}d")
        }
    } else if mins > 0 {
        format!("{hours}h{mins}m")
    } else {
        format!("{hours}h")
    }
}

fn format_elapsed_sec(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s < 1 {
        return "<1s".to_string();
    }
    if s < 60 {
        return format!("{s}s");
    }
    let mins = s / 60;
    let rem_s = s % 60;
    if mins < 60 {
        if rem_s > 0 {
            format!("{mins}m{rem_s}s")
        } else {
            format!("{mins}m")
        }
    } else {
        let hours = mins / 60;
        let rem_m = mins % 60;
        if rem_m > 0 {
            format!("{hours}h{rem_m}m")
        } else {
            format!("{hours}h")
        }
    }
}

fn parse_compact_override(raw: &str, physical_limit: u64) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || physical_limit == 0 {
        return None;
    }
    let last = trimmed.chars().last()?;
    let tokens = match last {
        '%' => {
            let pct: f64 = trimmed[..trimmed.len() - 1].trim().parse().ok()?;
            if !pct.is_finite() || pct <= 0.0 || pct > MAX_COMPACT_PERCENT {
                return None;
            }
            ((pct / 100.0) * physical_limit as f64).round() as u64
        }
        'k' | 'K' => {
            let val: f64 = trimmed[..trimmed.len() - 1].trim().parse().ok()?;
            if !val.is_finite() || val <= 0.0 {
                return None;
            }
            (val * 1_000.0).round() as u64
        }
        'm' | 'M' => {
            let val: f64 = trimmed[..trimmed.len() - 1].trim().parse().ok()?;
            if !val.is_finite() || val <= 0.0 {
                return None;
            }
            (val * 1_000_000.0).round() as u64
        }
        _ => trimmed.parse::<u64>().ok()?,
    };
    if tokens == 0 {
        return None;
    }
    Some(tokens.min(physical_limit))
}

fn resolve_context_metrics(
    ctx: &ContextWindow,
    compact_override: Option<&str>,
) -> Option<(f64, u64, u64)> {
    let physical_limit = ctx.context_window_size.unwrap_or(0);
    if physical_limit == 0 {
        return None;
    }
    let effective_limit = compact_override
        .and_then(|raw| parse_compact_override(raw, physical_limit))
        .unwrap_or(physical_limit);

    let current_used = ctx
        .current_usage
        .as_ref()
        .map(|c| {
            c.input_tokens.unwrap_or(0)
                + c.cache_creation_input_tokens.unwrap_or(0)
                + c.cache_read_input_tokens.unwrap_or(0)
        })
        .filter(|&v| v > 0);

    let (pct, used) = match (ctx.used_percentage, current_used) {
        (Some(p), Some(u)) => (p.clamp(0.0, 100.0), u),
        (Some(p), None) => {
            let clamped = p.clamp(0.0, 100.0);
            (
                clamped,
                ((clamped / 100.0) * effective_limit as f64).round() as u64,
            )
        }
        (None, Some(u)) => (
            ((u as f64 / effective_limit as f64) * 100.0).clamp(0.0, 100.0),
            u,
        ),
        (None, None) => {
            let u = ctx.total_tokens.or(ctx.total_input_tokens).unwrap_or(0);
            (
                ((u as f64 / effective_limit as f64) * 100.0).clamp(0.0, 100.0),
                u,
            )
        }
    };

    Some((pct, used, effective_limit))
}

#[derive(Clone, Copy)]
struct ContextRenderOpts {
    bar_w: usize,
    show_ratio: bool,
    show_cache: bool,
}

fn render_context(
    payload: &Payload,
    transcript: &TranscriptSummary,
    cfg: &Config,
    theme: &Theme,
    opts: ContextRenderOpts,
    compact_override: Option<&str>,
) -> String {
    let Some(ctx) = &payload.context_window else {
        return String::new();
    };
    if transcript.is_post_compact() {
        let mut parts = vec![theme.fg("ctx", Role::Muted, false)];
        if opts.bar_w > 0 {
            parts.push(make_bar(0.0, Role::Green, theme, opts.bar_w, &cfg.bar_style));
        }
        parts.push(theme.fg("compacted", Role::Green, false));
        if opts.show_ratio {
            if let Some(sum_tokens) = transcript.last_checkpoint_output_tokens.filter(|&n| n > 0) {
                parts.push(theme.fg(&format!("(sum {})", format_tokens(sum_tokens)), Role::Subtext, false));
            }
        }
        return parts.join(" ");
    }
    let Some((pct, used, limit)) = resolve_context_metrics(ctx, compact_override) else {
        return String::new();
    };

    let (role, bold) = if pct >= cfg.context_crit_pct {
        (Role::Red, true)
    } else if pct >= cfg.context_warn_pct {
        (Role::Yellow, false)
    } else if pct >= 45.0 {
        (Role::Cyan, false)
    } else {
        (Role::Green, false)
    };

    let mut parts = vec![theme.fg("ctx", Role::Muted, false)];
    if opts.bar_w > 0 {
        parts.push(make_bar(pct, role, theme, opts.bar_w, &cfg.bar_style));
    }
    let pct_txt = format!("{}%", pct.round() as u64);
    parts.push(theme.fg(&pct_txt, role, bold));

    let cache_pct = if opts.show_cache {
        ctx.current_usage.as_ref().and_then(|c| {
            let read = c.cache_read_input_tokens.unwrap_or(0);
            let total =
                c.input_tokens.unwrap_or(0) + c.cache_creation_input_tokens.unwrap_or(0) + read;
            if read > 0 && total > 0 {
                Some(((read as f64 / total as f64) * 100.0).round() as u64)
            } else {
                None
            }
        })
    } else {
        None
    };

    match (opts.show_ratio, cache_pct) {
        (true, Some(cp)) => {
            let ratio = format!("{}/{}", format_tokens(used), format_tokens(limit));
            parts.push(format!(
                "{}{}{}{}{}",
                theme.fg("(", Role::Muted, false),
                theme.fg(&ratio, Role::Subtext, false),
                theme.fg(" · ", Role::Muted, false),
                theme.fg(&format!("C {cp}%"), Role::Cyan, false),
                theme.fg(")", Role::Muted, false),
            ));
        }
        (true, None) => {
            let ratio = format!("{}/{}", format_tokens(used), format_tokens(limit));
            parts.push(theme.fg(&format!("({ratio})"), Role::Subtext, false));
        }
        (false, Some(cp)) => {
            parts.push(format!(
                "{}{}{}",
                theme.fg("(", Role::Muted, false),
                theme.fg(&format!("C {cp}%"), Role::Cyan, false),
                theme.fg(")", Role::Muted, false),
            ));
        }
        (false, None) => {}
    }

    parts.join(" ")
}

fn is_active_quota(item: &QuotaItem) -> bool {
    !item.disabled.unwrap_or(false) && item.remaining_fraction.is_some()
}

fn is_5h_key(k: &str) -> bool {
    let low = k.to_lowercase();
    low.ends_with("-5h") || low.contains("-5h-")
}

fn is_weekly_key(k: &str) -> bool {
    let low = k.to_lowercase();
    low.contains("week") || low.ends_with("-7d") || low.contains("-7d-")
}

fn select_quota_keys(
    quota: &HashMap<String, QuotaItem>,
    model: &ParsedModel,
) -> (Option<String>, Option<String>) {
    let probe = format!("{} {}", model.clean_name, model.model_id).to_lowercase();
    let subfamilies = [
        "argon", "neon", "hydrogen", "flash", "opus", "sonnet", "haiku", "gpt",
    ];
    let mut active_tokens: Vec<&str> = subfamilies
        .iter()
        .copied()
        .filter(|tok| probe.contains(tok))
        .collect();
    if probe.contains("g1-pro") && !active_tokens.contains(&"argon") {
        active_tokens.insert(0, "argon");
    }

    for tok in active_tokens {
        let mut keys: Vec<&String> = quota
            .iter()
            .filter(|(k, v)| is_active_quota(v) && k.to_lowercase().contains(tok))
            .map(|(k, _)| k)
            .collect();
        keys.sort();
        if !keys.is_empty() {
            let k5 = keys.iter().find(|k| is_5h_key(k)).map(|k| (*k).clone());
            let k7 = keys.iter().find(|k| is_weekly_key(k)).map(|k| (*k).clone());
            if k5.is_some() || k7.is_some() {
                return (k5, k7);
            }
        }
    }

    let is_3p = [
        "3p", "claude", "gpt", "sonnet", "opus", "haiku", "o1", "o3", "o4",
    ]
    .iter()
    .any(|k| probe.contains(k));

    let (primary_5h, primary_7d) = if is_3p {
        ("3p-5h", "3p-weekly")
    } else {
        ("gemini-5h", "gemini-weekly")
    };
    let has_primary_group = quota.get(primary_5h).is_some_and(is_active_quota)
        || quota.get(primary_7d).is_some_and(is_active_quota);
    if has_primary_group {
        let k5 = quota
            .get(primary_5h)
            .is_some_and(is_active_quota)
            .then(|| primary_5h.to_string());
        let k7 = quota
            .get(primary_7d)
            .is_some_and(is_active_quota)
            .then(|| primary_7d.to_string());
        return (k5, k7);
    }

    let (fallback_5h, fallback_7d) = if is_3p {
        ("gemini-5h", "gemini-weekly")
    } else {
        ("3p-5h", "3p-weekly")
    };
    let mut k5 = quota
        .get(fallback_5h)
        .is_some_and(is_active_quota)
        .then(|| fallback_5h.to_string());
    let mut k7 = quota
        .get(fallback_7d)
        .is_some_and(is_active_quota)
        .then(|| fallback_7d.to_string());

    if k5.is_none() {
        let mut keys: Vec<&String> = quota
            .iter()
            .filter(|(k, v)| is_active_quota(v) && is_5h_key(k))
            .map(|(k, _)| k)
            .collect();
        keys.sort();
        k5 = keys.first().map(|k| (*k).clone());
    }
    if k7.is_none() {
        let mut keys: Vec<&String> = quota
            .iter()
            .filter(|(k, v)| is_active_quota(v) && is_weekly_key(k))
            .map(|(k, _)| k)
            .collect();
        keys.sort();
        k7 = keys.first().map(|k| (*k).clone());
    }
    (k5, k7)
}

fn select_quota_pools(
    quota: Option<&HashMap<String, QuotaItem>>,
    model: &ParsedModel,
    orch: Option<&(ParsedModel, ParsedModel)>,
) -> Vec<QuotaPool> {
    let Some(qmap) = quota else {
        return Vec::new();
    };
    if qmap.is_empty() {
        return Vec::new();
    }

    let make_pool = |k5: &Option<String>, k7: &Option<String>, tag: &str| -> Option<QuotaPool> {
        let i5 = k5
            .as_ref()
            .and_then(|k| qmap.get(k))
            .filter(|v| is_active_quota(v))
            .cloned();
        let i7 = k7
            .as_ref()
            .and_then(|k| qmap.get(k))
            .filter(|v| is_active_quota(v))
            .cloned();
        if i5.is_none() && i7.is_none() {
            return None;
        }
        let l5 = if tag.is_empty() {
            "5h".to_string()
        } else {
            format!("{tag} 5h")
        };
        let l7 = if tag.is_empty() {
            "7d".to_string()
        } else {
            format!("{tag} 7d")
        };
        Some(QuotaPool {
            label_5h: l5,
            item_5h: i5,
            label_7d: l7,
            item_7d: i7,
        })
    };

    let Some((planner, executor)) = orch else {
        let (k5, k7) = select_quota_keys(qmap, model);
        return make_pool(&k5, &k7, "").into_iter().collect();
    };

    let p_keys = select_quota_keys(qmap, planner);
    let e_keys = select_quota_keys(qmap, executor);
    if p_keys == e_keys {
        return make_pool(&p_keys.0, &p_keys.1, "").into_iter().collect();
    }

    let pool_tag = |k5: &Option<String>, k7: &Option<String>, role: &ParsedModel| -> String {
        if k5.as_deref() == Some("gemini-5h") && k7.as_deref() == Some("gemini-weekly") {
            return String::new();
        }
        let probe = format!(
            "{} {}",
            k5.as_deref().unwrap_or(""),
            k7.as_deref().unwrap_or("")
        )
        .to_lowercase();
        if probe.contains("3p-") {
            return "3P".to_string();
        }
        shorten_role_name(&role.clean_name)
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string()
    };

    let mut entries = vec![(p_keys, planner), (e_keys, executor)];
    entries.sort_by_key(|((k5, k7), _)| {
        if k5.as_deref() == Some("gemini-5h") && k7.as_deref() == Some("gemini-weekly") {
            0
        } else if k5.is_some() && k7.is_some() {
            1
        } else {
            2
        }
    });

    entries
        .into_iter()
        .filter_map(|((k5, k7), role)| {
            let tag = pool_tag(&k5, &k7, role);
            make_pool(&k5, &k7, &tag)
        })
        .collect()
}

fn render_quota_item(
    label: &str,
    item: &QuotaItem,
    cfg: &Config,
    theme: &Theme,
    show_reset: bool,
) -> String {
    let Some(frac) = item.remaining_fraction else {
        return String::new();
    };
    let rem_pct = (frac * 100.0).clamp(0.0, 100.0);
    let rem_int = rem_pct.round() as u64;
    let lbl = theme.fg(label, Role::Muted, false);

    if rem_int == 0 {
        let dur = item
            .reset_in_seconds
            .map(format_duration_compact)
            .filter(|s| !s.is_empty());
        let txt = match dur {
            Some(d) if show_reset => format!("⚠ limit ({d})"),
            _ => "⚠ limit".to_string(),
        };
        return format!("{lbl}{}", theme.pill(&txt, Role::Red, Role::CritBg, true));
    }

    let (role, bold) = if rem_pct <= cfg.quota_crit_pct {
        (Role::Red, true)
    } else if rem_pct <= cfg.quota_warn_pct {
        (Role::Yellow, false)
    } else {
        (Role::Green, false)
    };

    let pct_str = theme.fg(&format!("{rem_int}%"), role, bold);
    if show_reset {
        if let Some(d) = item
            .reset_in_seconds
            .map(format_duration_compact)
            .filter(|s| !s.is_empty())
        {
            return format!(
                "{lbl} {pct_str} {}",
                theme.fg(&format!("({d})"), Role::Muted, false)
            );
        }
    }
    format!("{lbl} {pct_str}")
}

fn render_quota_pools(
    pools: &[QuotaPool],
    cfg: &Config,
    theme: &Theme,
    show_reset: bool,
    include_secondary_reset: bool,
) -> String {
    let sep = theme.fg(" · ", Role::Muted, false);
    let mut entries = Vec::new();
    for pool in pools {
        if let Some(ref i5) = pool.item_5h {
            entries.push(render_quota_item(
                &pool.label_5h,
                i5,
                cfg,
                theme,
                show_reset,
            ));
        }
        if let Some(ref i7) = pool.item_7d {
            let show_7d_reset = show_reset && (include_secondary_reset || pool.item_5h.is_none());
            entries.push(render_quota_item(
                &pool.label_7d,
                i7,
                cfg,
                theme,
                show_7d_reset,
            ));
        }
    }
    entries
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(&sep)
}

fn render_activity_line(
    summary: &TranscriptSummary,
    cfg: &Config,
    theme: &Theme,
    max_w: usize,
    now_ts: f64,
) -> Option<String> {
    let dot_sep = theme.fg(" · ", Role::Muted, false);

    let mut tool_parts: Vec<String> = Vec::new();
    for (name, target) in summary.running_tools.iter().rev().take(2).rev() {
        let mut seg = format!(
            "{} {}",
            theme.fg("◐", Role::Yellow, false),
            theme.fg(name, Role::Cyan, true)
        );
        if !target.is_empty() {
            seg.push_str(&theme.fg(&format!(": {target}"), Role::Subtext, false));
        }
        tool_parts.push(seg);
    }

    let mut done: Vec<(&String, &u32)> = summary.completed_tools.iter().collect();
    done.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let shown_done = done.len().min(cfg.tools_max_visible);
    for (name, cnt) in &done[..shown_done] {
        tool_parts.push(format!(
            "{} {} {}",
            theme.fg("✓", Role::Green, false),
            theme.fg(name, Role::Subtext, false),
            theme.fg(&format!("×{cnt}"), Role::Muted, false)
        ));
    }
    if done.len() > shown_done {
        tool_parts.push(theme.fg(&format!("+{}", done.len() - shown_done), Role::Muted, false));
    }

    let mut agent_parts: Vec<String> = Vec::new();
    let running_agents: Vec<_> = summary.agents.iter().filter(|a| a.running).collect();
    let max_ag = cfg.agents_max_visible.max(1);
    let mut chosen: Vec<_> = running_agents
        .into_iter()
        .rev()
        .take(max_ag)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let rem = max_ag.saturating_sub(chosen.len());
    if rem > 0 {
        let recent_done: Vec<_> = summary
            .agents
            .iter()
            .filter(|a| {
                !a.running
                    && a.end_ts > 0.0
                    && (now_ts - a.end_ts) >= 0.0
                    && (now_ts - a.end_ts) <= COMPLETED_AGENT_RETENTION_SECS
            })
            .rev()
            .take(rem)
            .collect();
        chosen.extend(recent_done.into_iter().rev());
    }

    for ag in chosen {
        let icon = if ag.running {
            theme.fg("◐", Role::Yellow, false)
        } else {
            theme.fg("✓", Role::Green, false)
        };
        let role = theme.fg(
            &truncate_plain(&ag.role, 20),
            if ag.running {
                Role::Purple
            } else {
                Role::Subtext
            },
            false,
        );
        let mut seg = format!("{icon} {role}");
        if !ag.model.is_empty() {
            seg.push(' ');
            seg.push_str(&theme.fg(&ag.model, Role::Muted, false));
        }
        if ag.start_ts > 0.0 {
            let end = if ag.end_ts > 0.0 { ag.end_ts } else { now_ts };
            seg.push(' ');
            seg.push_str(&theme.fg(&format_elapsed_sec(end - ag.start_ts), Role::Muted, false));
        }
        agent_parts.push(seg);
    }

    if tool_parts.is_empty() && agent_parts.is_empty() {
        return None;
    }

    let group_sep = theme.fg("  │  ", Role::Muted, false);
    let assemble = |tp: &[String], ap: &[String]| -> String {
        let t_str = tp.join(&dot_sep);
        let a_str = ap.join(&dot_sep);
        let body = match (t_str.is_empty(), a_str.is_empty()) {
            (false, false) => format!("{t_str}{group_sep}{a_str}"),
            (false, true) => t_str,
            (true, false) => a_str,
            (true, true) => String::new(),
        };
        body
    };

    let running_tool_count = summary.running_tools.len().min(2);
    loop {
        let candidate = assemble(&tool_parts, &agent_parts);
        if candidate.is_empty() {
            return None;
        }
        if visible_width(&candidate) <= max_w {
            return Some(candidate);
        }
        if tool_parts.len() > running_tool_count {
            tool_parts.pop();
        } else if agent_parts.len() > 1 {
            agent_parts.pop();
        } else if !tool_parts.is_empty() && !agent_parts.is_empty() {
            tool_parts.pop();
        } else {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::AgentActivity;
    use crate::width::strip_ansi;
    use std::path::Path;

    fn sample_real_payload(width: usize) -> Payload {
        let raw = format!(
            r#"{{
              "cwd": "/home/user/dev/projects/agy-statusline",
              "model": {{"id": "Gemini 4 Neon (Medium)", "display_name": "Gemini 4 Neon (Medium)", "effort": "medium"}},
              "workspace": {{"current_dir": "/home/user/dev/projects/agy-statusline"}},
              "context_window": {{
                "total_input_tokens": 57293,
                "total_output_tokens": 13197,
                "context_window_size": 1048576,
                "used_percentage": 24.0,
                "current_usage": {{"input_tokens": 20000, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 180000}}
              }},
              "quota": {{
                "3p-5h": {{"remaining_fraction": 1, "disabled": true}},
                "3p-weekly": {{"remaining_fraction": 0, "reset_in_seconds": 53070}},
                "gemini-5h": {{"remaining_fraction": 0.852, "reset_in_seconds": 11400}},
                "gemini-weekly": {{"remaining_fraction": 0.684, "reset_in_seconds": 515336}}
              }},
              "agent_state": "idle",
              "cycle_mode": "auto",
              "sandbox": {{"enabled": false}},
              "terminal_width": {width}
            }}"#
        );
        serde_json::from_str(&raw).unwrap()
    }

    fn module_row(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|s| (*s).to_string()).collect()
    }

    fn render_with_rows(rows: Vec<Vec<String>>) -> Vec<String> {
        let cfg = Config {
            rows,
            ..Config::default()
        };
        let theme = Theme::resolve("tokyo-night", Path::new("/nonexistent"));
        let git = GitInfo {
            branch: "main".to_string(),
            ..GitInfo::default()
        };
        render_hud(
            &sample_real_payload(140),
            &cfg,
            &theme,
            Some(&git),
            &TranscriptSummary::default(),
            None,
            100.0,
            false,
        )
        .iter()
        .map(|l| strip_ansi(l))
        .collect()
    }

    #[test]
    fn renders_configurable_number_of_rows_with_prefix_after_first() {
        let lines = render_with_rows(vec![
            module_row(&["state"]),
            module_row(&["model"]),
            module_row(&["path", "git"]),
            module_row(&["context"]),
            module_row(&["quota"]),
        ]);
        assert_eq!(lines.len(), 5);
        assert!(lines[0].contains("READY") && !lines[0].starts_with("› "));
        assert!(lines[1..].iter().all(|l| l.starts_with("› ")));
        assert!(lines[2].contains("agy-statusline ⎇ main"));

        let single = render_with_rows(vec![module_row(&["state", "model"])]);
        assert_eq!(single.len(), 1);
        assert!(render_with_rows(Vec::new()).len() >= 2);
    }

    #[test]
    fn rows_skip_modules_without_data_and_empty_rows() {
        let lines = render_with_rows(vec![
            module_row(&["server", "image_quota"]),
            module_row(&["state"]),
            module_row(&["activity"]),
        ]);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("› ") && lines[0].contains("READY"));
    }

    #[test]
    fn split_modules_render_independently() {
        let lines = render_with_rows(vec![module_row(&["git"]), module_row(&["path"])]);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("⎇ main") && !lines[0].contains("agy-statusline"));
        assert!(lines[1].contains("agy-statusline") && !lines[1].contains("⎇"));
    }

    #[test]
    fn renders_stacked_info_and_usage_rows() {
        let cfg = Config::default();
        let theme = Theme::resolve("tokyo-night", Path::new("/nonexistent"));
        let git = GitInfo {
            branch: "main".to_string(),
            dirty: true,
            ahead: 1,
            ..GitInfo::default()
        };
        let summary = TranscriptSummary::default();

        let wide = render_hud(
            &sample_real_payload(140),
            &cfg,
            &theme,
            Some(&git),
            &summary,
            None,
            100.0,
            false,
        );
        assert_eq!(wide.len(), 2);
        let p0 = strip_ansi(&wide[0]);
        let p1 = strip_ansi(&wide[1]);
        assert!(p0.contains("● READY"));
        assert!(p0.contains("✦ G4 Neon · med"));
        assert!(p0.contains("⚡ auto"));
        assert!(p0.contains("agy-statusline ⎇ main* ↑1"));
        assert!(!p0.contains("sbx off"));
        assert!(p1.contains("24%"));
        assert!(p1.contains("C 90%"));
        assert!(p1.contains("5h 85%"));
        for ln in &wide {
            assert!(visible_width(ln) <= 138, "overflow: {}", strip_ansi(ln));
        }

        let narrow = render_hud(
            &sample_real_payload(76),
            &cfg,
            &theme,
            Some(&git),
            &summary,
            None,
            100.0,
            false,
        );
        assert_eq!(narrow.len(), 2);
        for ln in &narrow {
            assert!(visible_width(ln) <= 74, "overflow: {}", strip_ansi(ln));
        }
    }

    #[test]
    fn renders_model_variant_pill_and_respects_toggle() {
        let mut cfg = Config::default();
        let theme = Theme::resolve("tokyo-night", Path::new("/nonexistent"));
        let summary = TranscriptSummary::default();
        let variant = ModelVariantInfo {
            model_version: "gemini-4-neon-control".to_string(),
            variant: "control".to_string(),
            is_reroute: false,
        };

        let with_variant = render_hud(
            &sample_real_payload(120),
            &cfg,
            &theme,
            None,
            &summary,
            Some(&variant),
            100.0,
            false,
        );
        assert!(strip_ansi(&with_variant[0]).contains("control"));
        assert!(visible_width(&with_variant[0]) <= 118);

        cfg.show_model_variant = false;
        let hidden = render_hud(
            &sample_real_payload(120),
            &cfg,
            &theme,
            None,
            &summary,
            Some(&variant),
            100.0,
            false,
        );
        assert!(!strip_ansi(&hidden[0]).contains("control"));
    }

    #[test]
    fn drops_token_ratio_before_cache_hit_on_narrow_usage_row() {
        let cfg = Config::default();
        let theme = Theme::resolve("tokyo-night", Path::new("/nonexistent"));
        let lines = render_hud(
            &sample_real_payload(56),
            &cfg,
            &theme,
            None,
            &TranscriptSummary::default(),
            None,
            100.0,
            false,
        );
        assert_eq!(lines.len(), 2);
        let row2 = strip_ansi(&lines[1]);
        assert!(row2.contains("(C 90%)"), "expected cache hit in: {row2}");
        assert!(
            !row2.contains("/1M"),
            "expected token ratio to be dropped in: {row2}"
        );
        assert!(visible_width(&row2) <= 54, "overflow: {row2}");
    }

    #[test]
    fn skips_disabled_3p_5h_quota() {
        let cfg = Config::default();
        let theme = Theme::resolve("tokyo-night", Path::new("/nonexistent"));
        let mut payload = sample_real_payload(120);
        payload.model = Some(
            serde_json::json!({"id": "claude-sonnet-4-6", "display_name": "Claude Sonnet 4.6 (High)"}),
        );
        let lines = render_hud(
            &payload,
            &cfg,
            &theme,
            None,
            &TranscriptSummary::default(),
            None,
            100.0,
            false,
        );
        assert_eq!(lines.len(), 2);
        let row1 = strip_ansi(&lines[0]);
        let row2 = strip_ansi(&lines[1]);
        assert!(row1.contains("C4.6 Sonnet · high"));
        assert!(row2.contains("7d ⚠ limit"));
        assert!(!row2.contains("5h "));
    }

    #[test]
    fn merges_tools_and_agents_into_single_activity_line() {
        let cfg = Config::default();
        let theme = Theme::resolve("tokyo-night", Path::new("/nonexistent"));
        let mut summary = TranscriptSummary::default();
        summary
            .running_tools
            .push(("cmd".to_string(), "cargo test".to_string()));
        summary.completed_tools.insert("read".to_string(), 12);
        summary.completed_tools.insert("edit".to_string(), 5);
        summary.agents.push(AgentActivity {
            role: "Researcher".to_string(),
            model: "flash".to_string(),
            running: true,
            start_ts: 86.0,
            end_ts: 0.0,
        });
        for width in [140, 100, 68] {
            let lines = render_hud(
                &sample_real_payload(width),
                &cfg,
                &theme,
                None,
                &summary,
                None,
                100.0,
                false,
            );
            assert_eq!(lines.len(), 3);
            for ln in &lines {
                assert!(
                    visible_width(ln) <= width - 2,
                    "overflow at {width}: {}",
                    strip_ansi(ln)
                );
            }
        }
    }

    #[test]
    fn matches_server_pid_cmdline_for_canonical_and_short_alias() {
        assert!(cmdline_matches_tools_server(
            b"/home/user/.gemini/antigravity-cli/bin/agy-tools\0serve\0--port\03845\0"
        ));
        assert!(cmdline_matches_tools_server(
            b"/home/user/.local/bin/agt\0serve\0--host\0127.0.0.1\0"
        ));
        assert!(cmdline_matches_tools_server(b"agt\0serve\0"));
        assert!(!cmdline_matches_tools_server(b"/usr/bin/agt\0status\0"));
        assert!(!cmdline_matches_tools_server(b""));
    }

    #[test]
    fn parse_compact_override_handles_units_percentages_and_bounds() {
        let limit = 1_048_576;
        assert_eq!(parse_compact_override("150K", limit), Some(150_000));
        assert_eq!(parse_compact_override("250k", limit), Some(250_000));
        assert_eq!(parse_compact_override("0.3M", limit), Some(300_000));
        assert_eq!(parse_compact_override("200000", limit), Some(200_000));
        assert_eq!(parse_compact_override("25%", limit), Some(262_144));
        assert_eq!(parse_compact_override("2M", limit), Some(limit));
        for bad in ["", "0", "-100K", "101%", "0%", "abc", "150G"] {
            assert_eq!(parse_compact_override(bad, limit), None, "{bad:?}");
        }
        assert_eq!(parse_compact_override("150K", 0), None);
    }

    #[test]
    fn render_context_uses_current_usage_and_compact_override_limit() {
        let cfg = Config::default();
        let theme = Theme::resolve("tokyo-night", Path::new("/nonexistent"));
        let payload: Payload = serde_json::from_str(
            r#"{
              "context_window": {
                "context_window_size": 1048576,
                "used_percentage": 100.0,
                "current_usage": {
                  "input_tokens": 2751,
                  "cache_creation_input_tokens": 0,
                  "cache_read_input_tokens": 145634
                }
              }
            }"#,
        )
        .unwrap();

        let empty_summary = TranscriptSummary::default();
        let full_opts = ContextRenderOpts {
            bar_w: 6,
            show_ratio: true,
            show_cache: true,
        };
        let with_override = strip_ansi(&render_context(
            &payload,
            &empty_summary,
            &cfg,
            &theme,
            full_opts,
            Some("150K"),
        ));
        assert!(with_override.contains("100%"), "got: {with_override}");
        assert!(with_override.contains("(148k/150k · C 98%)"), "got: {with_override}");
        assert!(!with_override.contains("1M/1M"), "got: {with_override}");

        let without_override = strip_ansi(&render_context(
            &payload,
            &empty_summary,
            &cfg,
            &theme,
            full_opts,
            None,
        ));
        assert!(without_override.contains("(148k/1M · C 98%)"), "got: {without_override}");

        let no_current_usage: Payload = serde_json::from_str(
            r#"{
              "context_window": {
                "context_window_size": 1048576,
                "used_percentage": 100.0
              }
            }"#,
        )
        .unwrap();
        let fallback_override = strip_ansi(&render_context(
            &no_current_usage,
            &empty_summary,
            &cfg,
            &theme,
            full_opts,
            Some("250K"),
        ));
        assert!(fallback_override.contains("(250k/250k)"), "got: {fallback_override}");
    }

    #[test]
    fn render_context_shows_compacted_until_next_planner_turn() {
        let cfg = Config::default();
        let theme = Theme::resolve("tokyo-night", Path::new("/nonexistent"));
        let stale_payload: Payload = serde_json::from_str(
            r#"{
              "context_window": {
                "context_window_size": 1048576,
                "used_percentage": 97.0,
                "current_usage": {
                  "input_tokens": 5406,
                  "cache_creation_input_tokens": 0,
                  "cache_read_input_tokens": 212800
                }
              }
            }"#,
        )
        .unwrap();

        let post_compact = TranscriptSummary {
            last_planner_step: Some(87),
            last_checkpoint_step: Some(89),
            last_checkpoint_output_tokens: Some(3778),
            ..TranscriptSummary::default()
        };

        let full = strip_ansi(&render_context(
            &stale_payload,
            &post_compact,
            &cfg,
            &theme,
            ContextRenderOpts {
                bar_w: 6,
                show_ratio: true,
                show_cache: true,
            },
            Some("225K"),
        ));
        assert_eq!(full, "ctx ▱▱▱▱▱▱ compacted (sum 3.8k)");

        let compact = strip_ansi(&render_context(
            &stale_payload,
            &post_compact,
            &cfg,
            &theme,
            ContextRenderOpts {
                bar_w: 6,
                show_ratio: false,
                show_cache: true,
            },
            Some("225K"),
        ));
        assert_eq!(compact, "ctx ▱▱▱▱▱▱ compacted");

        let mini = strip_ansi(&render_context(
            &stale_payload,
            &post_compact,
            &cfg,
            &theme,
            ContextRenderOpts {
                bar_w: 0,
                show_ratio: false,
                show_cache: false,
            },
            Some("225K"),
        ));
        assert_eq!(mini, "ctx compacted");

        let resumed = TranscriptSummary {
            last_planner_step: Some(91),
            last_checkpoint_step: Some(89),
            last_checkpoint_output_tokens: Some(3778),
            ..TranscriptSummary::default()
        };
        let after_reply = strip_ansi(&render_context(
            &stale_payload,
            &resumed,
            &cfg,
            &theme,
            ContextRenderOpts {
                bar_w: 6,
                show_ratio: true,
                show_cache: true,
            },
            Some("225K"),
        ));
        assert!(after_reply.contains("97%"), "got: {after_reply}");
        assert!(!after_reply.contains("compacted"), "got: {after_reply}");
    }
}
