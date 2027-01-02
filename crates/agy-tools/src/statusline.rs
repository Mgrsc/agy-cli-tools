use crate::paths::AppPaths;
use agy_statusline::config::Config;
use agy_statusline::git::GitInfo;
use agy_statusline::payload::Payload;
use agy_statusline::render::render_hud;
use agy_statusline::theme::Theme;
use agy_statusline::transcript::{now_unix_ts, AgentActivity, TranscriptSummary};
use agy_statusline::variant::{detect_live_variant, ModelVariantInfo};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

const MIN_PREVIEW_WIDTH: usize = 48;
const MAX_PREVIEW_WIDTH: usize = 220;

const SCENARIO_WIDE_JSON: &str = r#"{"cwd":"/home/user/dev/projects/agy-cli-tools","model":{"id":"Gemini 4 Neon (Medium)","display_name":"Gemini 4 Neon (Medium)","effort":"medium"},"context_window":{"context_window_size":1048576,"used_percentage":24.0,"current_usage":{"input_tokens":20000,"cache_read_input_tokens":180000}},"quota":{"gemini-5h":{"remaining_fraction":0.852,"reset_in_seconds":11400},"gemini-weekly":{"remaining_fraction":0.684,"reset_in_seconds":515336}},"agent_state":"idle","cycle_mode":"default","sandbox":{"enabled":false},"terminal_width":140}"#;

const SCENARIO_STANDARD_JSON: &str = r#"{"cwd":"/home/user/dev/projects/agy-cli-tools","model":{"id":"Gemini 4 Neon (XHigh)","display_name":"Gemini 4 Neon (XHigh)","effort":"xhigh"},"context_window":{"context_window_size":1048576,"used_percentage":5.5,"current_usage":{"input_tokens":5189,"cache_read_input_tokens":49095}},"quota":{"gemini-5h":{"remaining_fraction":0.852,"reset_in_seconds":11400},"gemini-weekly":{"remaining_fraction":0.684,"reset_in_seconds":515336}},"agent_state":"working","cycle_mode":"auto","sandbox":{"enabled":false},"terminal_width":108}"#;

const SCENARIO_NARROW_JSON: &str = r#"{"cwd":"/home/user/dev/projects/agy-cli-tools","model":{"id":"Gemini 4 Neon (Medium)","display_name":"Gemini 4 Neon (Medium)","effort":"medium"},"context_window":{"context_window_size":1048576,"used_percentage":24.0,"current_usage":{"input_tokens":20000,"cache_read_input_tokens":180000}},"quota":{"gemini-5h":{"remaining_fraction":0.852,"reset_in_seconds":11400},"gemini-weekly":{"remaining_fraction":0.684,"reset_in_seconds":515336}},"agent_state":"thinking","cycle_mode":"plan","sandbox":{"enabled":false},"terminal_width":74}"#;

const SCENARIO_ALERT_JSON: &str = r#"{"cwd":"/home/user/dev/projects/agy-cli-tools","model":{"id":"claude-sonnet-4-6","display_name":"Claude Sonnet 4.6 (High)"},"context_window":{"context_window_size":200000,"used_percentage":86.0,"current_usage":{"input_tokens":20000,"cache_read_input_tokens":152000}},"quota":{"3p-5h":{"remaining_fraction":0.14,"reset_in_seconds":3900},"3p-weekly":{"remaining_fraction":0.42,"reset_in_seconds":259200}},"agent_state":"thinking","cycle_mode":"plan","sandbox":{"enabled":true},"tool_confirmation_pending":true,"pending_input_count":2,"terminal_width":120}"#;

#[derive(Clone, Debug, Serialize)]
pub struct StatuslineConfigResponse {
    pub config: Config,
    pub defaults: Config,
    pub config_path: String,
    pub config_exists: bool,
    pub resolved_theme: String,
    pub agy_enabled: Option<bool>,
    pub agy_command: Option<String>,
    pub settings_path: String,
    pub has_live_snapshot: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UpdateStatuslinePayload {
    pub config: Config,
    #[serde(default)]
    pub agy_enabled: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PreviewRequest {
    pub config: Config,
    #[serde(default = "default_scenario")]
    pub scenario: String,
    #[serde(default)]
    pub terminal_width: Option<usize>,
}

fn default_scenario() -> String {
    "wide".to_string()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PreviewSpan {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    pub bold: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PreviewResponse {
    pub scenario: String,
    pub resolved_theme: String,
    pub terminal_width: usize,
    pub used_live_snapshot: bool,
    pub lines: Vec<Vec<PreviewSpan>>,
}

pub fn get_statusline_config(paths: &AppPaths) -> Result<StatuslineConfigResponse> {
    let config_exists = paths.statusline_config.exists();
    let config = read_config_file(&paths.statusline_config)?;
    let theme = Theme::resolve(&config.theme, &paths.cli_dir);
    let (agy_enabled, agy_command) = read_agy_statusline_setting(&paths.agy_settings);
    let has_live_snapshot = load_live_payload(&paths.last_statusline).is_some();

    Ok(StatuslineConfigResponse {
        config,
        defaults: Config::default(),
        config_path: paths.statusline_config.display().to_string(),
        config_exists,
        resolved_theme: theme.palette.name.to_string(),
        agy_enabled,
        agy_command,
        settings_path: paths.agy_settings.display().to_string(),
        has_live_snapshot,
    })
}

pub fn save_statusline_config(
    paths: &AppPaths,
    payload: UpdateStatuslinePayload,
) -> Result<StatuslineConfigResponse> {
    let normalized = payload.config.normalized();
    let encoded = serde_json::to_string_pretty(&normalized)
        .context("Failed to serialize statusline config")?;
    atomic_write(&paths.statusline_config, &format!("{encoded}\n"))?;

    if let Some(enabled) = payload.agy_enabled {
        patch_agy_statusline_enabled(&paths.agy_settings, enabled)?;
    }

    get_statusline_config(paths)
}

pub fn reset_statusline_config(paths: &AppPaths) -> Result<StatuslineConfigResponse> {
    let defaults = Config::default();
    let encoded = serde_json::to_string_pretty(&defaults)
        .context("Failed to serialize default statusline config")?;
    atomic_write(&paths.statusline_config, &format!("{encoded}\n"))?;
    get_statusline_config(paths)
}

pub fn render_statusline_preview(paths: &AppPaths, req: PreviewRequest) -> Result<PreviewResponse> {
    let cfg = req.config.normalized();
    let mut theme = Theme::resolve(&cfg.theme, &paths.cli_dir);
    theme.no_color = false;

    let now = now_unix_ts();
    let scenario = req.scenario.trim().to_lowercase();
    let (mut payload, used_live_snapshot, include_activity) = if scenario == "live" {
        if let Some(live) = load_live_payload(&paths.last_statusline) {
            (live, true, cfg.show_activity_line)
        } else {
            (
                serde_json::from_str::<Payload>(SCENARIO_WIDE_JSON)
                    .context("Failed to parse fallback wide payload")?,
                false,
                true,
            )
        }
    } else {
        let (raw, include_act) = match scenario.as_str() {
            "standard" => (SCENARIO_STANDARD_JSON, true),
            "narrow" => (SCENARIO_NARROW_JSON, false),
            "alert" => (SCENARIO_ALERT_JSON, true),
            _ => (SCENARIO_WIDE_JSON, true),
        };
        (
            serde_json::from_str::<Payload>(raw).context("Failed to parse preview payload")?,
            false,
            include_act,
        )
    };

    if let Some(width) = req.terminal_width {
        payload.terminal_width = Some(width.clamp(MIN_PREVIEW_WIDTH, MAX_PREVIEW_WIDTH));
    }
    let terminal_width = payload.terminal_width.unwrap_or(120);

    let git = GitInfo {
        branch: "main".to_string(),
        dirty: true,
        ahead: 1,
        ..GitInfo::default()
    };

    let summary = if include_activity {
        build_sample_activity(now)
    } else {
        TranscriptSummary::default()
    };

    let model_variant = if used_live_snapshot {
        detect_live_variant(&payload, &paths.cli_dir)
    } else {
        match scenario.as_str() {
            "standard" => Some(ModelVariantInfo {
                model_version: "gemini-4-neon-t1".to_string(),
                variant: "t1".to_string(),
                is_reroute: false,
            }),
            "wide" => Some(ModelVariantInfo {
                model_version: "gemini-4-neon-control".to_string(),
                variant: "control".to_string(),
                is_reroute: false,
            }),
            _ => None,
        }
    };

    let rendered = render_hud(
        &payload,
        &cfg,
        &theme,
        Some(&git),
        &summary,
        model_variant.as_ref(),
        now,
        true,
    );
    let lines = rendered.iter().map(|line| parse_ansi_line(line)).collect();

    Ok(PreviewResponse {
        scenario: if used_live_snapshot {
            "live".to_string()
        } else if matches!(scenario.as_str(), "standard" | "narrow" | "alert") {
            scenario
        } else {
            "wide".to_string()
        },
        resolved_theme: theme.palette.name.to_string(),
        terminal_width,
        used_live_snapshot,
        lines,
    })
}

fn build_sample_activity(now: f64) -> TranscriptSummary {
    let mut summary = TranscriptSummary::default();
    summary
        .running_tools
        .push(("cmd".to_string(), "cargo test".to_string()));
    summary.completed_tools.insert("read".to_string(), 12);
    summary.completed_tools.insert("edit".to_string(), 5);
    summary.completed_tools.insert("cmd".to_string(), 4);
    summary.completed_tools.insert("web".to_string(), 2);
    summary.agents.push(AgentActivity {
        role: "Researcher".to_string(),
        model: "flash".to_string(),
        running: true,
        start_ts: now - 14.0,
        end_ts: 0.0,
    });
    summary
}

fn read_config_file(path: &Path) -> Result<Config> {
    if !path.exists() {
        return Ok(Config::default());
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;
    let parsed: Config = serde_json::from_str(&raw).unwrap_or_default();
    Ok(parsed.normalized())
}

fn load_live_payload(path: &Path) -> Option<Payload> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str::<Payload>(&raw).ok()
}

fn read_agy_statusline_setting(path: &Path) -> (Option<bool>, Option<String>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return (None, None);
    };
    let Ok(val) = serde_json::from_str::<Value>(&raw) else {
        return (None, None);
    };
    let Some(sl) = val.get("statusLine").and_then(Value::as_object) else {
        return (None, None);
    };
    let enabled = sl.get("enabled").and_then(Value::as_bool);
    let command = sl
        .get("command")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    (enabled, command)
}

fn patch_agy_statusline_enabled(path: &Path, enabled: bool) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("Failed to read {}", path.display()))?;
    let mut root: Value = serde_json::from_str(&raw)
        .with_context(|| format!("Failed to parse {}", path.display()))?;
    let Some(obj) = root.as_object_mut() else {
        return Ok(());
    };
    let Some(status_line) = obj.get_mut("statusLine").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    status_line.insert("enabled".to_string(), Value::Bool(enabled));

    let encoded =
        serde_json::to_string_pretty(&root).context("Failed to serialize updated settings.json")?;
    atomic_write_preserving_perms(path, &format!("{encoded}\n"))
}

#[derive(Clone, Debug, Serialize)]
pub struct StatuslineInstallReport {
    pub settings_path: String,
    pub command: Option<String>,
    pub enabled: bool,
    pub binary_exists: bool,
    pub binary_executable: bool,
}

#[cfg(windows)]
const STATUSLINE_BIN_NAME: &str = "agy-statusline.exe";
#[cfg(not(windows))]
const STATUSLINE_BIN_NAME: &str = "agy-statusline";

fn expand_tilde(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(home) = crate::paths::resolve_home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(raw)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_statusline_binary(paths: &AppPaths, explicit: Option<&Path>) -> Result<PathBuf> {
    if let Some(p) = explicit {
        let expanded = expand_tilde(&p.to_string_lossy());
        if !expanded.is_file() {
            anyhow::bail!("agy-statusline binary not found at {}", expanded.display());
        }
        return Ok(fs::canonicalize(&expanded).unwrap_or(expanded));
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let raw = exe.to_string_lossy();
        let cleaned = raw
            .strip_suffix(" (deleted)")
            .map(PathBuf::from)
            .unwrap_or(exe);
        let canonical = fs::canonicalize(&cleaned).unwrap_or(cleaned);
        if let Some(dir) = canonical.parent() {
            candidates.push(dir.join(STATUSLINE_BIN_NAME));
        }
    }
    candidates.push(paths.cli_dir.join("bin").join(STATUSLINE_BIN_NAME));
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            candidates.push(dir.join(STATUSLINE_BIN_NAME));
        }
    }

    for candidate in candidates {
        if candidate.is_file() {
            return Ok(fs::canonicalize(&candidate).unwrap_or(candidate));
        }
    }

    anyhow::bail!(
        "could not locate `{STATUSLINE_BIN_NAME}` next to agy-tools, in {}/bin, or in PATH; pass --path <binary>",
        paths.cli_dir.display()
    )
}

pub fn statusline_install_status(paths: &AppPaths) -> StatuslineInstallReport {
    let (enabled_opt, command) = read_agy_statusline_setting(&paths.agy_settings);
    let (binary_exists, binary_executable) = match command.as_deref() {
        Some(cmd) if !cmd.trim().is_empty() => {
            let p = expand_tilde(cmd.trim());
            (p.is_file(), is_executable_file(&p))
        }
        _ => (false, false),
    };
    StatuslineInstallReport {
        settings_path: paths.agy_settings.display().to_string(),
        command,
        enabled: enabled_opt.unwrap_or(false),
        binary_exists,
        binary_executable,
    }
}

pub fn install_statusline(
    paths: &AppPaths,
    explicit_path: Option<&Path>,
) -> Result<StatuslineInstallReport> {
    let bin_path = find_statusline_binary(paths, explicit_path)?;
    if !is_executable_file(&bin_path) {
        anyhow::bail!(
            "{} exists but is not executable (run `chmod +x {}`)",
            bin_path.display(),
            bin_path.display()
        );
    }

    let mut root = if paths.agy_settings.exists() {
        let raw = fs::read_to_string(&paths.agy_settings)
            .with_context(|| format!("Failed to read {}", paths.agy_settings.display()))?;
        let parsed: Value = serde_json::from_str(&raw)
            .with_context(|| format!("Failed to parse {}", paths.agy_settings.display()))?;
        if !parsed.is_object() {
            anyhow::bail!("{} must contain a JSON object", paths.agy_settings.display());
        }
        parsed
    } else {
        serde_json::json!({})
    };

    let cmd_str = bin_path.to_string_lossy().into_owned();
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("settings.json root is not an object"))?;
    let entry = root_obj
        .entry("statusLine".to_string())
        .or_insert_with(|| serde_json::json!({}));
    if !entry.is_object() {
        *entry = serde_json::json!({});
    }
    if let Some(sl) = entry.as_object_mut() {
        sl.insert("type".to_string(), Value::String("command".to_string()));
        sl.insert("command".to_string(), Value::String(cmd_str));
        sl.insert("enabled".to_string(), Value::Bool(true));
    }

    let encoded =
        serde_json::to_string_pretty(&root).context("Failed to serialize updated settings.json")?;
    atomic_write_preserving_perms(&paths.agy_settings, &format!("{encoded}\n"))?;
    Ok(statusline_install_status(paths))
}

pub fn uninstall_statusline(paths: &AppPaths) -> Result<StatuslineInstallReport> {
    patch_agy_statusline_enabled(&paths.agy_settings, false)?;
    Ok(statusline_install_status(paths))
}

fn atomic_write(path: &Path, content: &str) -> Result<()> {
    atomic_write_preserving_perms(path, content)
}

pub(crate) fn atomic_write_preserving_perms(path: &Path, content: &str) -> Result<()> {
    crate::fs_atomic::write_atomic_preserving(path, content.as_bytes())
}

pub fn parse_ansi_line(input: &str) -> Vec<PreviewSpan> {
    let mut spans: Vec<PreviewSpan> = Vec::new();
    let mut fg: Option<String> = None;
    let mut bg: Option<String> = None;
    let mut bold = false;
    let mut href: Option<String> = None;
    let mut buf = String::new();

    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    push_span(&mut spans, &mut buf, &fg, &bg, bold, &href);
                    i += 2;
                    let start = i;
                    while i < bytes.len() && bytes[i] != b'm' {
                        i += 1;
                    }
                    if i < bytes.len() && bytes[i] == b'm' {
                        let code_str = &input[start..i];
                        apply_sgr(code_str, &mut fg, &mut bg, &mut bold);
                        i += 1;
                    }
                    continue;
                }
                b']' => {
                    push_span(&mut spans, &mut buf, &fg, &bg, bold, &href);
                    i += 2;
                    let start = i;
                    let mut end = i;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            end = i;
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            end = i;
                            i += 2;
                            break;
                        }
                        i += 1;
                        end = i;
                    }
                    let osc = &input[start..end];
                    if let Some(rest) = osc.strip_prefix("8;") {
                        if let Some((_, url)) = rest.split_once(';') {
                            let url = url.trim();
                            let safe = (url.starts_with("http://") || url.starts_with("https://"))
                                && !url.chars().any(|c| c.is_control());
                            href = if safe { Some(url.to_string()) } else { None };
                        }
                    }
                    continue;
                }
                _ => {}
            }
        }
        let ch = input[i..].chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }
    push_span(&mut spans, &mut buf, &fg, &bg, bold, &href);
    spans
}

fn push_span(
    spans: &mut Vec<PreviewSpan>,
    buf: &mut String,
    fg: &Option<String>,
    bg: &Option<String>,
    bold: bool,
    href: &Option<String>,
) {
    if buf.is_empty() {
        return;
    }
    let text = std::mem::take(buf);
    if let Some(last) = spans.last_mut() {
        if last.fg == *fg && last.bg == *bg && last.bold == bold && last.href == *href {
            last.text.push_str(&text);
            return;
        }
    }
    spans.push(PreviewSpan {
        text,
        fg: fg.clone(),
        bg: bg.clone(),
        bold,
        href: href.clone(),
    });
}

fn apply_sgr(codes: &str, fg: &mut Option<String>, bg: &mut Option<String>, bold: &mut bool) {
    if codes.is_empty() {
        *fg = None;
        *bg = None;
        *bold = false;
        return;
    }
    let nums: Vec<u16> = codes
        .split(';')
        .filter_map(|part| part.parse::<u16>().ok())
        .collect();
    let mut idx = 0;
    while idx < nums.len() {
        match nums[idx] {
            0 => {
                *fg = None;
                *bg = None;
                *bold = false;
                idx += 1;
            }
            1 => {
                *bold = true;
                idx += 1;
            }
            22 => {
                *bold = false;
                idx += 1;
            }
            39 => {
                *fg = None;
                idx += 1;
            }
            49 => {
                *bg = None;
                idx += 1;
            }
            38 if idx + 4 < nums.len() && nums[idx + 1] == 2 => {
                *fg = Some(format!(
                    "#{:02x}{:02x}{:02x}",
                    nums[idx + 2],
                    nums[idx + 3],
                    nums[idx + 4]
                ));
                idx += 5;
            }
            48 if idx + 4 < nums.len() && nums[idx + 1] == 2 => {
                *bg = Some(format!(
                    "#{:02x}{:02x}{:02x}",
                    nums[idx + 2],
                    nums[idx + 3],
                    nums[idx + 4]
                ));
                idx += 5;
            }
            _ => {
                idx += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_paths(tag: &str) -> AppPaths {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("agy-tools-sl-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        AppPaths {
            cli_dir: dir.clone(),
            brain_dir: dir.join("brain"),
            conversations_dir: dir.join("conversations"),
            summaries_db: dir.join("conversation_summaries.db"),
            stats_db: dir.join("agy-stats.db"),
            telemetry_log: dir.join("agy-stats-telemetry.jsonl"),
            pricing_custom: dir.join("agy-stats-pricing.json"),
            pricing_cache: dir.join("agy-stats-pricing-cache.json"),
            accounts_vault: dir.join("agy-tools-accounts.json"),
            warmup_config: dir.join("agy-tools-warmup.json"),
            active_cache: dir.join("agy-tools-active.json"),
            agy_token_unified: dir.join("antigravity-oauth-token-unified"),
            agy_token_legacy: dir.join("antigravity-oauth-token"),
            statusline_config: dir.join("agy-statusline.json"),
            agy_settings: dir.join("settings.json"),
            last_statusline: dir.join("last_statusline.json"),
            service_env: dir.join("agy-tools.env"),
            server_state: dir.join("agy-tools-server.json"),
        }
    }

    #[test]
    fn parse_ansi_truecolor_and_pill() {
        let raw = "\x1b[1;38;2;187;154;247mNeon\x1b[0m \x1b[48;2;41;46;66m \x1b[1;48;2;41;46;66;38;2;115;218;202mplan\x1b[22;48;2;41;46;66m \x1b[0m";
        let spans = parse_ansi_line(raw);
        assert_eq!(spans.len(), 5);
        assert_eq!(spans[0].text, "Neon");
        assert_eq!(spans[0].fg.as_deref(), Some("#bb9af7"));
        assert!(spans[0].bold);
        assert_eq!(spans[3].text, "plan");
        assert_eq!(spans[3].bg.as_deref(), Some("#292e42"));
        assert_eq!(spans[3].fg.as_deref(), Some("#73daca"));
        assert_eq!(spans[0].href, None);
    }

    #[test]
    fn parse_ansi_osc8_hyperlink() {
        let raw = "\x1b]8;;http://192.168.1.10:3845\x1b\\\x1b[1;38;2;158;206;106m●\x1b[0m \x1b[38;2;125;207;255m:3845\x1b[0m\x1b]8;;\x1b\\";
        let spans = parse_ansi_line(raw);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].text, "●");
        assert_eq!(spans[0].href.as_deref(), Some("http://192.168.1.10:3845"));
        assert_eq!(spans[2].text, ":3845");
        assert_eq!(spans[2].href.as_deref(), Some("http://192.168.1.10:3845"));
    }

    #[test]
    fn save_reset_and_patch_settings_roundtrip() {
        let paths = temp_paths("roundtrip");
        fs::write(
            &paths.agy_settings,
            r#"{"colorScheme":"nord","statusLine":{"type":"command","command":"/bin/sl","enabled":true}}"#,
        )
        .unwrap();

        let initial = get_statusline_config(&paths).unwrap();
        assert!(!initial.config_exists);
        assert_eq!(initial.resolved_theme, "nord");
        assert_eq!(initial.agy_enabled, Some(true));

        let mut custom = Config::default();
        custom.theme = "gruvbox-dark".to_string();
        custom.bar_style = "block".to_string();
        custom.context_warn_pct = 80.0;
        custom.context_crit_pct = 60.0;

        let saved = save_statusline_config(
            &paths,
            UpdateStatuslinePayload {
                config: custom,
                agy_enabled: Some(false),
            },
        )
        .unwrap();
        assert!(saved.config_exists);
        assert_eq!(saved.config.theme, "gruvbox-dark");
        assert_eq!(saved.config.bar_style, "block");
        assert_eq!(saved.config.context_crit_pct, 80.0);
        assert_eq!(saved.agy_enabled, Some(false));

        let settings_raw: Value =
            serde_json::from_str(&fs::read_to_string(&paths.agy_settings).unwrap()).unwrap();
        assert_eq!(settings_raw["colorScheme"], "nord");
        assert_eq!(settings_raw["statusLine"]["enabled"], false);
        assert_eq!(settings_raw["statusLine"]["command"], "/bin/sl");

        let reset = reset_statusline_config(&paths).unwrap();
        assert_eq!(reset.config, Config::default());

        let _ = fs::remove_dir_all(&paths.cli_dir);
    }

    #[test]
    fn preview_renders_non_empty_lines_with_colors() {
        let paths = temp_paths("preview");
        let res = render_statusline_preview(
            &paths,
            PreviewRequest {
                config: Config::default(),
                scenario: "alert".to_string(),
                terminal_width: Some(120),
            },
        )
        .unwrap();
        assert!(!res.lines.is_empty());
        assert!(res.lines[0].iter().any(|s| s.fg.is_some()));
        assert_eq!(res.terminal_width, 120);
        let _ = fs::remove_dir_all(&paths.cli_dir);
    }

    #[test]
    fn custom_module_layout_reorders_and_deduplicates() {
        let paths = temp_paths("layout");
        let mut cfg = Config::default();
        cfg.rows = Vec::new();
        cfg.row1_modules = vec![
            "location".to_string(),
            "model".to_string(),
            "invalid".to_string(),
            "model".to_string(),
        ];
        cfg.row2_modules = vec![
            "quota".to_string(),
            "context".to_string(),
            "location".to_string(),
        ];

        let normalized = cfg.clone().normalized();
        assert_eq!(normalized.row1_modules, vec!["path", "git", "model"]);
        assert_eq!(normalized.row2_modules, vec!["quota", "context"]);
        assert_eq!(normalized.rows.len(), 3, "legacy rows gain the activity row");

        let res = render_statusline_preview(
            &paths,
            PreviewRequest {
                config: cfg,
                scenario: "wide".to_string(),
                terminal_width: Some(140),
            },
        )
        .unwrap();
        let row1_text: String = res.lines[0].iter().map(|s| s.text.as_str()).collect();
        let loc_idx = row1_text.find("agy-cli-tools").unwrap();
        let model_idx = row1_text.find("Neon").unwrap();
        assert!(loc_idx < model_idx);

        let _ = fs::remove_dir_all(&paths.cli_dir);
    }

    #[test]
    fn preview_renders_every_configured_row() {
        let paths = temp_paths("rows");
        let mut cfg = Config::default();
        cfg.rows = vec![
            vec!["state".to_string()],
            vec!["model".to_string()],
            vec!["path".to_string(), "git".to_string()],
            vec!["context".to_string()],
            vec!["quota".to_string()],
        ];
        let res = render_statusline_preview(
            &paths,
            PreviewRequest {
                config: cfg,
                scenario: "wide".to_string(),
                terminal_width: Some(140),
            },
        )
        .unwrap();
        assert_eq!(res.lines.len(), 5);
        let _ = fs::remove_dir_all(&paths.cli_dir);
    }

    #[test]
    fn install_status_and_uninstall_preserve_other_settings() {
        let paths = temp_paths("install");
        fs::create_dir_all(paths.cli_dir.join("bin")).unwrap();
        let fake_bin = paths.cli_dir.join("bin").join(STATUSLINE_BIN_NAME);
        fs::write(&fake_bin, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fake_bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::write(
            &paths.agy_settings,
            r#"{"theme":"dark","customFlag":true}"#,
        )
        .unwrap();

        let installed = install_statusline(&paths, Some(&fake_bin)).unwrap();
        assert!(installed.enabled);
        assert!(installed.binary_exists);
        assert!(installed.binary_executable);
        assert_eq!(
            installed.command.as_deref(),
            Some(fs::canonicalize(&fake_bin).unwrap().to_string_lossy().as_ref())
        );

        let raw: Value =
            serde_json::from_str(&fs::read_to_string(&paths.agy_settings).unwrap()).unwrap();
        assert_eq!(raw["theme"], "dark");
        assert_eq!(raw["customFlag"], true);
        assert_eq!(raw["statusLine"]["type"], "command");
        assert_eq!(raw["statusLine"]["enabled"], true);

        let removed = uninstall_statusline(&paths).unwrap();
        assert!(!removed.enabled);
        assert!(removed.binary_exists);

        let _ = fs::remove_dir_all(&paths.cli_dir);
    }
}
