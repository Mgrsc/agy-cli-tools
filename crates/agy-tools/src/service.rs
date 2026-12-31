use crate::paths::AppPaths;
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub const SERVICE_NAME: &str = "agy-tools.service";
pub const DEFAULT_SERVICE_HOST: &str = "127.0.0.1";
pub const DEFAULT_SERVICE_PORT: u16 = 3845;

const CAPTURED_ENV_KEYS: &[&str] = &[
    "AGY_CLI_DIR",
    "AGY_STATS_DB",
    "AGY_TOOLS_ACCOUNTS",
    "AGY_STATUSLINE_CONFIG",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

const HEALTH_TIMEOUT_MS: u64 = 1000;
const PORT_PROBE_TIMEOUT_MS: u64 = 300;
const RESTART_DELAY_SECS: u32 = 3;
const STOP_TIMEOUT_SECS: u32 = 10;

#[derive(Debug, Clone)]
pub struct ServiceInstallOptions {
    pub host: String,
    pub port: u16,
    pub no_start: bool,
    pub linger: bool,
    pub extra_env: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceInstallResult {
    pub service: String,
    pub unit_path: String,
    pub env_path: String,
    pub binary_path: String,
    pub host: String,
    pub port: u16,
    pub started: bool,
    pub linger_enabled: Option<bool>,
    pub captured_env_keys: Vec<String>,
    pub linger_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceUninstallResult {
    pub service: String,
    pub unit_path: String,
    pub removed_unit: bool,
    pub removed_env: bool,
    pub env_path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceActionResult {
    pub service: String,
    pub action: String,
    pub status: ServiceStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceStatus {
    pub service: String,
    pub installed: bool,
    pub unit_path: String,
    pub env_path: String,
    pub active_state: String,
    pub sub_state: String,
    pub enabled_state: String,
    pub main_pid: Option<u32>,
    pub exec_start: Option<String>,
    pub host: String,
    pub port: u16,
    pub health_url: String,
    pub health_ok: bool,
    pub linger_enabled: Option<bool>,
}

pub fn install_service(
    paths: &AppPaths,
    opts: ServiceInstallOptions,
) -> Result<ServiceInstallResult> {
    ensure_linux_systemd()?;

    let binary_path = resolve_current_binary()?;
    let unit_path = unit_file_path()?;
    let env_path = paths.service_env.clone();

    validate_systemd_value("host", &opts.host)?;
    validate_systemd_value("binary path", &binary_path.display().to_string())?;
    validate_systemd_value("env path", &env_path.display().to_string())?;

    let was_active = is_service_active();
    let existing_port = fs::read_to_string(&unit_path)
        .ok()
        .and_then(|raw| extract_exec_start(&raw))
        .map(|exec| parse_host_port_from_exec(&exec).1);
    let port_changed = existing_port.map(|p| p != opts.port).unwrap_or(true);
    if !opts.no_start && (!was_active || port_changed) && is_port_in_use(&opts.host, opts.port) {
        bail!(
            "Address {}:{} is already in use by another process. Stop the existing server (or choose another --port) before installing the service.",
            opts.host,
            opts.port
        );
    }

    let env_map = collect_service_env(&opts.extra_env)?;
    let env_content = render_env_file(&env_map);
    atomic_write_file(&env_path, env_content.as_bytes(), Some(0o600))?;

    let unit_content = render_unit_file(&binary_path, &opts.host, opts.port, &env_path);
    atomic_write_file(&unit_path, unit_content.as_bytes(), Some(0o644))?;

    run_systemctl(&["daemon-reload"])?;
    run_systemctl(&["enable", SERVICE_NAME])?;

    let started = if opts.no_start {
        false
    } else if was_active {
        run_systemctl(&["restart", SERVICE_NAME])?;
        true
    } else {
        run_systemctl(&["start", SERVICE_NAME])?;
        true
    };

    let mut linger_enabled = check_linger_enabled();
    if opts.linger {
        enable_linger()?;
        linger_enabled = Some(true);
    }

    let linger_hint = if linger_enabled == Some(false) {
        let bin = crate::cli::invoked_bin_name();
        Some(format!(
            "User linger is disabled; the service stops when you log out. Run `{bin} service install --linger` or `loginctl enable-linger $USER` to keep it running across reboots."
        ))
    } else {
        None
    };

    Ok(ServiceInstallResult {
        service: SERVICE_NAME.to_string(),
        unit_path: unit_path.display().to_string(),
        env_path: env_path.display().to_string(),
        binary_path: binary_path.display().to_string(),
        host: opts.host,
        port: opts.port,
        started,
        linger_enabled,
        captured_env_keys: env_map.keys().cloned().collect(),
        linger_hint,
    })
}

pub fn uninstall_service(paths: &AppPaths, purge_env: bool) -> Result<ServiceUninstallResult> {
    ensure_linux_systemd()?;

    let unit_path = unit_file_path()?;
    let env_path = paths.service_env.clone();

    let _ = run_systemctl(&["disable", "--now", SERVICE_NAME]);

    let removed_unit = if unit_path.exists() {
        fs::remove_file(&unit_path)
            .with_context(|| format!("failed to remove {}", unit_path.display()))?;
        true
    } else {
        false
    };

    let removed_env = if purge_env && env_path.exists() {
        fs::remove_file(&env_path)
            .with_context(|| format!("failed to remove {}", env_path.display()))?;
        true
    } else {
        false
    };

    run_systemctl(&["daemon-reload"])?;
    let _ = run_systemctl(&["reset-failed", SERVICE_NAME]);

    Ok(ServiceUninstallResult {
        service: SERVICE_NAME.to_string(),
        unit_path: unit_path.display().to_string(),
        removed_unit,
        removed_env,
        env_path: env_path.display().to_string(),
    })
}

pub fn control_service(paths: &AppPaths, action: &str) -> Result<ServiceActionResult> {
    ensure_linux_systemd()?;

    let unit_path = unit_file_path()?;
    if !unit_path.exists() {
        let bin = crate::cli::invoked_bin_name();
        bail!(
            "{} is not installed at {}. Run `{bin} service install` first.",
            SERVICE_NAME,
            unit_path.display()
        );
    }

    run_systemctl(&[action, SERVICE_NAME])?;
    let status = service_status(paths)?;
    Ok(ServiceActionResult {
        service: SERVICE_NAME.to_string(),
        action: action.to_string(),
        status,
    })
}

pub fn service_status(paths: &AppPaths) -> Result<ServiceStatus> {
    ensure_linux_systemd()?;

    let unit_path = unit_file_path()?;
    let env_path = paths.service_env.clone();
    let installed = unit_path.exists();

    let unit_content = if installed {
        fs::read_to_string(&unit_path).ok()
    } else {
        None
    };

    let exec_start = unit_content.as_deref().and_then(extract_exec_start);
    let (host, port) = exec_start
        .as_deref()
        .map(parse_host_port_from_exec)
        .unwrap_or_else(|| (DEFAULT_SERVICE_HOST.to_string(), DEFAULT_SERVICE_PORT));

    let props = query_systemd_properties();
    let active_state = props
        .get("ActiveState")
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let sub_state = props
        .get("SubState")
        .cloned()
        .unwrap_or_else(|| "unknown".to_string());
    let enabled_state = props
        .get("UnitFileState")
        .cloned()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            if installed {
                "disabled".to_string()
            } else {
                "not-installed".to_string()
            }
        });
    let main_pid = props
        .get("MainPID")
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&pid| pid > 0);

    let probe_host = normalize_probe_host(&host);
    let health_url = format!("http://{probe_host}:{port}/api/health");
    let health_ok = if active_state == "active" {
        probe_health(&health_url)
    } else {
        false
    };

    Ok(ServiceStatus {
        service: SERVICE_NAME.to_string(),
        installed,
        unit_path: unit_path.display().to_string(),
        env_path: env_path.display().to_string(),
        active_state,
        sub_state,
        enabled_state,
        main_pid,
        exec_start,
        host,
        port,
        health_url,
        health_ok,
        linger_enabled: check_linger_enabled(),
    })
}

pub fn show_service_logs(lines: usize, follow: bool) -> Result<()> {
    ensure_linux_systemd()?;

    let mut cmd = Command::new("journalctl");
    cmd.args(["--user", "-u", SERVICE_NAME, "-n", &lines.to_string()]);
    if follow {
        cmd.arg("--follow");
    } else {
        cmd.arg("--no-pager");
    }

    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .context("failed to launch journalctl")?;

    if !status.success() && !follow {
        bail!("journalctl exited with status {status}");
    }
    Ok(())
}

fn ensure_linux_systemd() -> Result<()> {
    #[cfg(not(target_os = "linux"))]
    {
        let bin = crate::cli::invoked_bin_name();
        bail!("`{bin} service` is only supported on Linux with systemd --user.");
    }

    #[cfg(target_os = "linux")]
    {
        let output = Command::new("systemctl")
            .args(["--user", "show-environment"])
            .output()
            .context("systemctl not found; systemd --user is required")?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            bail!(
                "systemd --user is not available in this session ({})",
                if stderr.is_empty() {
                    "systemctl --user failed".to_string()
                } else {
                    stderr
                }
            );
        }
        Ok(())
    }
}

fn run_systemctl(args: &[&str]) -> Result<String> {
    let output = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .with_context(|| format!("failed to run systemctl --user {}", args.join(" ")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        bail!(
            "systemctl --user {} failed: {}",
            args.join(" "),
            if detail.is_empty() {
                output.status.to_string()
            } else {
                detail
            }
        );
    }

    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

pub fn service_is_running() -> bool {
    ensure_linux_systemd().is_ok() && is_service_active()
}

pub fn service_is_running_self() -> bool {
    if !service_is_running() {
        return false;
    }
    let props = query_systemd_properties();
    props
        .get("MainPID")
        .and_then(|v| v.parse::<u32>().ok())
        .map(|pid| pid == std::process::id())
        .unwrap_or(false)
}

pub fn restart_service() -> Result<()> {
    ensure_linux_systemd()?;
    run_systemctl(&["restart", SERVICE_NAME])?;
    Ok(())
}

pub fn restart_service_no_block() -> Result<()> {
    ensure_linux_systemd()?;
    run_systemctl(&["restart", "--no-block", SERVICE_NAME])?;
    Ok(())
}

fn is_service_active() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", SERVICE_NAME])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn query_systemd_properties() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let output = Command::new("systemctl")
        .args([
            "--user",
            "show",
            SERVICE_NAME,
            "--property=ActiveState,SubState,UnitFileState,MainPID",
        ])
        .output();

    if let Ok(out) = output {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn check_linger_enabled() -> Option<bool> {
    let user = env::var("USER").ok().filter(|v| !v.is_empty())?;
    let output = Command::new("loginctl")
        .args(["show-user", "--property=Linger", "--value", "--", &user])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&output.stdout).trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

fn enable_linger() -> Result<()> {
    let user = env::var("USER")
        .ok()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("USER environment variable is not set"))?;
    let output = Command::new("loginctl")
        .args(["enable-linger", "--", &user])
        .output()
        .context("failed to run loginctl enable-linger")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(
            "loginctl enable-linger {} failed: {}",
            user,
            if stderr.is_empty() {
                output.status.to_string()
            } else {
                stderr
            }
        );
    }
    Ok(())
}

fn unit_file_path() -> Result<PathBuf> {
    let config_root = env::var("XDG_CONFIG_HOME")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
            PathBuf::from(home).join(".config")
        });
    Ok(config_root.join("systemd").join("user").join(SERVICE_NAME))
}

fn resolve_current_binary() -> Result<PathBuf> {
    let exe = env::current_exe().context("failed to determine current executable path")?;
    Ok(fs::canonicalize(&exe).unwrap_or(exe))
}

fn collect_service_env(extra_env: &[String]) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    for &key in CAPTURED_ENV_KEYS {
        if let Ok(val) = env::var(key) {
            if !val.is_empty() {
                map.insert(key.to_string(), val);
            }
        }
    }

    for entry in extra_env {
        let (key, val) = parse_env_assignment(entry)?;
        map.insert(key, val);
    }
    Ok(map)
}

fn parse_env_assignment(raw: &str) -> Result<(String, String)> {
    let (key, val) = raw
        .split_once('=')
        .ok_or_else(|| anyhow!("invalid --env entry `{raw}`: expected KEY=VALUE"))?;
    let key = key.trim();
    if !is_valid_env_key(key) {
        bail!("invalid environment variable name `{key}`");
    }
    Ok((key.to_string(), val.to_string()))
}

fn is_valid_env_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn render_env_file(vars: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for (k, v) in vars {
        out.push_str(k);
        out.push('=');
        out.push_str(&format_env_value(v));
        out.push('\n');
    }
    out
}

fn validate_systemd_value(label: &str, val: &str) -> Result<()> {
    if val.chars().any(|c| matches!(c, '\r' | '\n' | '\0')) {
        bail!("{label} contains forbidden control characters");
    }
    Ok(())
}

fn format_env_value(val: &str) -> String {
    let cleaned = val.replace(['\r', '\n', '\0'], "");
    let needs_quotes = cleaned.is_empty()
        || cleaned
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '#' | '$'));
    if !needs_quotes {
        return cleaned;
    }
    let escaped = cleaned.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn quote_systemd_arg(arg: &str) -> String {
    let sanitized = arg
        .replace(['\r', '\n', '\0'], "")
        .replace('%', "%%")
        .replace('$', "$$");
    if sanitized.is_empty()
        || sanitized
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
    {
        let escaped = sanitized.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        sanitized
    }
}

fn render_unit_file(binary: &Path, host: &str, port: u16, env_path: &Path) -> String {
    let bin_arg = quote_systemd_arg(&binary.display().to_string());
    let host_arg = quote_systemd_arg(host);
    let env_arg = env_path
        .display()
        .to_string()
        .replace(['\r', '\n', '\0'], "")
        .replace('%', "%%");
    format!(
        "[Unit]\n\
Description=Antigravity Tools Dashboard & Background Sync Service\n\
After=network-online.target\n\
Wants=network-online.target\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart={bin_arg} serve --host {host_arg} --port {port}\n\
EnvironmentFile=-{env_arg}\n\
Restart=on-failure\n\
RestartSec={RESTART_DELAY_SECS}\n\
TimeoutStopSec={STOP_TIMEOUT_SECS}\n\
\n\
[Install]\n\
WantedBy=default.target\n"
    )
}

fn extract_exec_start(unit_content: &str) -> Option<String> {
    for line in unit_content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("ExecStart=") {
            return Some(rest.trim().to_string());
        }
    }
    None
}

fn parse_host_port_from_exec(exec_start: &str) -> (String, u16) {
    let tokens = split_shell_words(exec_start);
    let mut host = DEFAULT_SERVICE_HOST.to_string();
    let mut port = DEFAULT_SERVICE_PORT;

    let mut i = 0;
    while i < tokens.len() {
        match tokens[i].as_str() {
            "--host" => {
                if let Some(next) = tokens.get(i + 1) {
                    host = next.clone();
                    i += 2;
                    continue;
                }
            }
            "--port" => {
                if let Some(next) = tokens.get(i + 1) {
                    if let Ok(parsed) = next.parse::<u16>() {
                        port = parsed;
                    }
                    i += 2;
                    continue;
                }
            }
            arg if arg.starts_with("--host=") => {
                if let Some(val) = arg.strip_prefix("--host=") {
                    host = val.to_string();
                }
            }
            arg if arg.starts_with("--port=") => {
                if let Some(val) = arg.strip_prefix("--port=") {
                    if let Ok(parsed) = val.parse::<u16>() {
                        port = parsed;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }

    (host, port)
}

fn split_shell_words(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;

    for ch in input.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => escaped = true,
            '"' => in_quotes = !in_quotes,
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn normalize_probe_host(host: &str) -> String {
    match host {
        "0.0.0.0" => "127.0.0.1".to_string(),
        "::" | "[::]" => "[::1]".to_string(),
        other => match other.parse::<IpAddr>() {
            Ok(IpAddr::V6(_)) => format!("[{other}]"),
            _ => other.to_string(),
        },
    }
}

fn is_port_in_use(host: &str, port: u16) -> bool {
    let probe_host = match host {
        "0.0.0.0" => "127.0.0.1",
        "::" | "[::]" => "::1",
        other => other,
    };
    let addrs: Vec<SocketAddr> = (probe_host, port)
        .to_socket_addrs()
        .map(|iter| iter.collect())
        .unwrap_or_default();
    let timeout = Duration::from_millis(PORT_PROBE_TIMEOUT_MS);
    addrs
        .into_iter()
        .any(|addr| TcpStream::connect_timeout(&addr, timeout).is_ok())
}

fn probe_health(url: &str) -> bool {
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(HEALTH_TIMEOUT_MS))
        .no_proxy()
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    client
        .get(url)
        .send()
        .map(|resp| resp.status().is_success())
        .unwrap_or(false)
}

fn atomic_write_file(path: &Path, content: &[u8], mode: Option<u32>) -> Result<()> {
    let write_mode = match mode {
        Some(0o600) => crate::fs_atomic::WriteMode::Private,
        Some(0o755) => crate::fs_atomic::WriteMode::Executable,
        Some(bits) => crate::fs_atomic::WriteMode::PreserveOrDefault(bits),
        None => crate::fs_atomic::WriteMode::PreserveOrDefault(0o644),
    };
    crate::fs_atomic::write_atomic(path, content, write_mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_systemd_unit_with_expected_fields() {
        let unit = render_unit_file(
            Path::new("/home/user/.gemini/antigravity-cli/bin/agy-tools"),
            "127.0.0.1",
            3845,
            Path::new("/home/user/.gemini/antigravity-cli/agy-tools.env"),
        );

        assert!(unit.contains("ExecStart=/home/user/.gemini/antigravity-cli/bin/agy-tools serve --host 127.0.0.1 --port 3845"));
        assert!(unit.contains("EnvironmentFile=-/home/user/.gemini/antigravity-cli/agy-tools.env"));
        assert!(unit.contains("Restart=on-failure"));
        assert!(unit.contains("WantedBy=default.target"));
    }

    #[test]
    fn quotes_paths_with_spaces_in_unit() {
        let unit = render_unit_file(
            Path::new("/home/my user/bin/agy-tools"),
            "0.0.0.0",
            4000,
            Path::new("/home/my user/.agy/agy-tools.env"),
        );

        assert!(unit.contains(
            "ExecStart=\"/home/my user/bin/agy-tools\" serve --host 0.0.0.0 --port 4000"
        ));
        assert!(unit.contains("EnvironmentFile=-/home/my user/.agy/agy-tools.env"));

        let exec = extract_exec_start(&unit).expect("ExecStart should be found");
        let (host, port) = parse_host_port_from_exec(&exec);
        assert_eq!(host, "0.0.0.0");
        assert_eq!(port, 4000);
    }

    #[test]
    fn parses_env_assignments_and_formats_safely() {
        let (k, v) = parse_env_assignment("HTTPS_PROXY=http://127.0.0.1:7890").unwrap();
        assert_eq!(k, "HTTPS_PROXY");
        assert_eq!(v, "http://127.0.0.1:7890");

        assert!(parse_env_assignment("NO_EQUALS").is_err());
        assert!(parse_env_assignment("1BAD=val").is_err());
        assert!(parse_env_assignment("BAD-KEY=val").is_err());

        let mut vars = BTreeMap::new();
        vars.insert(
            "HTTPS_PROXY".to_string(),
            "http://127.0.0.1:7890".to_string(),
        );
        vars.insert("CUSTOM_NOTE".to_string(), "hello \"world\"".to_string());
        let rendered = render_env_file(&vars);
        assert!(rendered.contains("HTTPS_PROXY=http://127.0.0.1:7890\n"));
        assert!(rendered.contains("CUSTOM_NOTE=\"hello \\\"world\\\"\"\n"));
    }

    #[test]
    fn normalizes_wildcard_hosts_for_health_probe() {
        assert_eq!(normalize_probe_host("0.0.0.0"), "127.0.0.1");
        assert_eq!(normalize_probe_host("::"), "[::1]");
        assert_eq!(normalize_probe_host("127.0.0.1"), "127.0.0.1");
    }
}
