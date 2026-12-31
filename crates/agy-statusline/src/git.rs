use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const MAX_GIT_STDOUT_BYTES: u64 = 256 * 1024;

fn has_git_ancestor(cwd: &str) -> bool {
    let mut cur = PathBuf::from(cwd);
    loop {
        if cur.join(".git").exists() {
            return true;
        }
        if !cur.pop() {
            return false;
        }
    }
}

fn short_oid(raw: &str) -> String {
    raw.chars().take(7).collect()
}

#[derive(Clone, Debug, Default)]
pub struct GitInfo {
    pub branch: String,
    pub dirty: bool,
    pub untracked: bool,
    pub ahead: u32,
    pub behind: u32,
}

pub fn format_project_path(cwd: &str, levels: usize) -> String {
    if cwd.is_empty() {
        return String::new();
    }
    let home = env::var("HOME")
        .unwrap_or_default()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_string();
    let norm = cwd.replace('\\', "/").trim_end_matches('/').to_string();
    if !home.is_empty() && norm.eq_ignore_ascii_case(&home) {
        return "~".to_string();
    }
    let parts: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return "/".to_string();
    }
    let keep = levels.clamp(1, 3);
    let start = parts.len().saturating_sub(keep);
    parts[start..].join("/")
}

pub fn read_git_head_fallback(cwd: &str) -> String {
    let Ok(mut cur) = PathBuf::from(cwd).canonicalize() else {
        return String::new();
    };
    loop {
        let dot_git = cur.join(".git");
        let head_file = if dot_git.is_dir() {
            Some(dot_git.join("HEAD"))
        } else if dot_git.is_file() {
            fs::read_to_string(&dot_git).ok().and_then(|txt| {
                let trimmed = txt.trim();
                let raw = trimmed.strip_prefix("gitdir:")?.trim();
                let gd = PathBuf::from(raw);
                let resolved = if gd.is_absolute() { gd } else { cur.join(gd) };
                Some(resolved.join("HEAD"))
            })
        } else {
            None
        };

        if let Some(head) = head_file {
            if let Ok(content) = fs::read_to_string(head) {
                let r = content.trim();
                if let Some(br) = r.strip_prefix("ref: refs/heads/") {
                    return br.to_string();
                }
                if let Some(other) = r.strip_prefix("ref: ") {
                    return other.rsplit('/').next().unwrap_or(other).to_string();
                }
                if r.chars().count() >= 7 {
                    return format!("@{}", short_oid(r));
                }
                return r.to_string();
            }
            return String::new();
        }
        if !cur.pop() {
            break;
        }
    }
    String::new()
}

pub fn collect_git_info(
    cwd: &str,
    fallback_branch: Option<&str>,
    fallback_dirty: Option<bool>,
    timeout_ms: u64,
) -> Option<GitInfo> {
    let make_fallback = || -> Option<GitInfo> {
        let br = fallback_branch
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| read_git_head_fallback(cwd));
        if br.is_empty() {
            None
        } else {
            Some(GitInfo {
                branch: br,
                dirty: fallback_dirty.unwrap_or(false),
                ..GitInfo::default()
            })
        }
    };

    if cwd.is_empty() || !Path::new(cwd).is_dir() || !has_git_ancestor(cwd) {
        return make_fallback();
    }

    let mut cmd = Command::new("git");
    cmd.args([
        "--no-optional-locks",
        "-C",
        cwd,
        "status",
        "--porcelain=v2",
        "--branch",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => return make_fallback(),
    };

    let Some(stdout_pipe) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return make_fallback();
    };

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::with_capacity(4096);
        let _ = stdout_pipe.take(MAX_GIT_STDOUT_BYTES).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    let wait_budget = Duration::from_millis(timeout_ms.max(20));
    match rx.recv_timeout(wait_budget) {
        Ok(bytes) => {
            let status = child.wait();
            if !status.map(|s| s.success()).unwrap_or(false) {
                return make_fallback();
            }
            let stdout = String::from_utf8_lossy(&bytes);
            parse_porcelain_v2(&stdout).or_else(make_fallback)
        }
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            make_fallback()
        }
    }
}

fn parse_porcelain_v2(stdout: &str) -> Option<GitInfo> {
    let mut info = GitInfo::default();
    let mut oid = String::new();

    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            info.branch = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("# branch.oid ") {
            oid = rest.trim().to_string();
        } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
            for tok in rest.split_whitespace() {
                if let Some(n) = tok.strip_prefix('+') {
                    info.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = tok.strip_prefix('-') {
                    info.behind = n.parse().unwrap_or(0);
                }
            }
        } else if line.starts_with("? ") {
            info.untracked = true;
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("u ") {
            info.dirty = true;
        }
    }

    if info.branch == "(detached)" {
        if oid.chars().count() >= 7 && oid != "(initial)" {
            info.branch = format!("@{}", short_oid(&oid));
        } else {
            info.branch = "detached".to_string();
        }
    }

    if info.branch.is_empty() {
        None
    } else {
        Some(info)
    }
}
