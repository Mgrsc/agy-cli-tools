use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};

const PRIVATE_FILE_MODE: u32 = 0o600;
const PRIVATE_DIR_MODE: u32 = 0o700;
const EXECUTABLE_FILE_MODE: u32 = 0o755;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
static VAULT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static CONFIG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static UPDATE_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

#[derive(Clone, Copy, Debug)]
pub enum WriteMode {
    Private,
    Executable,
    PreserveOrDefault(u32),
    PreserveSymlinkTarget(u32),
}

struct TempFileGuard {
    path: PathBuf,
    active: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, active: true }
    }

    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.active {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub fn vault_mutex() -> &'static Mutex<()> {
    VAULT_LOCK.get_or_init(|| Mutex::new(()))
}

pub fn config_mutex() -> &'static Mutex<()> {
    CONFIG_LOCK.get_or_init(|| Mutex::new(()))
}

pub fn update_lock() -> &'static tokio::sync::Mutex<()> {
    UPDATE_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub struct FileLockGuard {
    _file: File,
}

pub fn lock_path_exclusive(lock_path: &Path) -> Result<FileLockGuard> {
    ensure_parent_dir(lock_path)?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(PRIVATE_FILE_MODE);
    }
    let file = opts
        .open(lock_path)
        .with_context(|| format!("failed to open lock file {}", lock_path.display()))?;
    file.lock()
        .with_context(|| format!("failed to acquire lock {}", lock_path.display()))?;
    Ok(FileLockGuard { _file: file })
}

pub fn ensure_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }
    }
    Ok(())
}

pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    if !dir.as_os_str().is_empty() {
        fs::create_dir_all(dir)
            .with_context(|| format!("failed to create directory {}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(PRIVATE_DIR_MODE))
                .with_context(|| format!("failed to set 0700 on {}", dir.display()))?;
        }
    }
    Ok(())
}

pub fn enforce_private_file_perms(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::symlink_metadata(path) {
            if meta.file_type().is_file() {
                fs::set_permissions(path, fs::Permissions::from_mode(PRIVATE_FILE_MODE))
                    .with_context(|| format!("failed to set 0600 on {}", path.display()))?;
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn resolve_effective_target(path: &Path, mode: WriteMode) -> Result<PathBuf> {
    let symlink_meta = fs::symlink_metadata(path).ok();
    match mode {
        WriteMode::PreserveSymlinkTarget(_) => {
            if symlink_meta
                .as_ref()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
            {
                let link = fs::read_link(path)
                    .with_context(|| format!("failed to read symlink {}", path.display()))?;
                let resolved = if link.is_absolute() {
                    link
                } else {
                    path.parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(link)
                };
                return Ok(resolved);
            }
            Ok(path.to_path_buf())
        }
        WriteMode::Private | WriteMode::Executable | WriteMode::PreserveOrDefault(_) => {
            if symlink_meta
                .as_ref()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
            {
                bail!("refusing to overwrite symlink {}", path.display());
            }
            Ok(path.to_path_buf())
        }
    }
}

fn unique_temp_path(target: &Path) -> PathBuf {
    let base = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("agy-tools");
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp_name = format!(".{base}.tmp.{}.{seq}.{nanos}", std::process::id());
    target.with_file_name(tmp_name)
}

pub fn write_atomic(path: &Path, content: &[u8], mode: WriteMode) -> Result<()> {
    let target = resolve_effective_target(path, mode)?;
    ensure_parent_dir(&target)?;

    #[cfg(unix)]
    let target_mode: u32 = {
        use std::os::unix::fs::PermissionsExt;
        match mode {
            WriteMode::Private => PRIVATE_FILE_MODE,
            WriteMode::Executable => EXECUTABLE_FILE_MODE,
            WriteMode::PreserveOrDefault(default_mode)
            | WriteMode::PreserveSymlinkTarget(default_mode) => fs::metadata(&target)
                .ok()
                .map(|m| m.permissions().mode() & 0o7777)
                .unwrap_or(default_mode),
        }
    };

    let tmp_path = unique_temp_path(&target);
    let mut guard = TempFileGuard::new(tmp_path.clone());

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(target_mode);
    }

    let mut file = opts
        .open(&tmp_path)
        .with_context(|| format!("failed to create temp file {}", tmp_path.display()))?;
    file.write_all(content)
        .with_context(|| format!("failed to write temp file {}", tmp_path.display()))?;
    file.sync_all()
        .with_context(|| format!("failed to sync temp file {}", tmp_path.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(target_mode))
            .with_context(|| format!("failed to set permissions on {}", tmp_path.display()))?;
    }
    drop(file);

    fs::rename(&tmp_path, &target)
        .with_context(|| format!("failed to replace {}", target.display()))?;
    guard.disarm();
    Ok(())
}

pub fn write_atomic_private(path: &Path, content: &[u8]) -> Result<()> {
    write_atomic(path, content, WriteMode::Private)
}

pub fn write_atomic_preserving(path: &Path, content: &[u8]) -> Result<()> {
    write_atomic(path, content, WriteMode::PreserveOrDefault(PRIVATE_FILE_MODE))
}

pub fn write_atomic_symlink_preserving(path: &Path, content: &[u8]) -> Result<()> {
    write_atomic(path, content, WriteMode::PreserveSymlinkTarget(0o644))
}

pub fn read_bounded(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let file = File::open(path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    let meta = file
        .metadata()
        .with_context(|| format!("failed to stat {}", path.display()))?;
    if !meta.is_file() {
        bail!("refusing to read non-regular file {}", path.display());
    }
    let cap = meta.len().min(max_bytes) as usize;
    let mut buf = Vec::with_capacity(cap);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .with_context(|| format!("failed to read {}", path.display()))?;
    if buf.len() as u64 > max_bytes {
        bail!(
            "file {} exceeds maximum allowed size of {} bytes",
            path.display(),
            max_bytes
        );
    }
    Ok(buf)
}

pub fn read_to_string_bounded(path: &Path, max_bytes: u64) -> Result<String> {
    let bytes = read_bounded(path, max_bytes)?;
    String::from_utf8(bytes)
        .map_err(|e| anyhow!("file {} is not valid UTF-8: {e}", path.display()))
}

pub async fn read_response_bytes_bounded(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    if let Some(len) = resp.content_length() {
        if len > max_bytes as u64 {
            bail!(
                "response body size {} exceeds limit of {} bytes",
                len,
                max_bytes
            );
        }
    }
    let initial_cap = resp
        .content_length()
        .map(|n| (n as usize).min(max_bytes))
        .unwrap_or(0);
    let mut out = Vec::with_capacity(initial_cap);
    while let Some(chunk) = resp
        .chunk()
        .await
        .context("failed to read response body chunk")?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            bail!("response body exceeds limit of {} bytes", max_bytes);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

pub async fn read_response_text_bounded(
    resp: reqwest::Response,
    max_bytes: usize,
) -> Result<String> {
    let bytes = read_response_bytes_bounded(resp, max_bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn atomic_write_private_enforces_0600_and_handles_concurrent_writers() {
        let dir = std::env::temp_dir().join(format!(
            "agy-tools-fs-atomic-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = Arc::new(dir.join("vault.json"));

        let mut handles = Vec::new();
        for i in 0..8 {
            let t = Arc::clone(&target);
            handles.push(thread::spawn(move || {
                for j in 0..16 {
                    let body = format!("{{\"worker\":{i},\"iter\":{j}}}");
                    write_atomic_private(&t, body.as_bytes()).unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let raw = read_to_string_bounded(&target, 1024).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(parsed.get("worker").is_some());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&*target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_bounded_enforces_exact_boundary() {
        let dir = std::env::temp_dir().join(format!(
            "agy-tools-bounded-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let empty = dir.join("empty");
        write_atomic_private(&empty, b"").unwrap();
        assert_eq!(read_bounded(&empty, 0).unwrap().len(), 0);

        let one = dir.join("one");
        write_atomic_private(&one, b"a").unwrap();
        assert_eq!(read_bounded(&one, 1).unwrap(), b"a");
        assert!(read_bounded(&one, 0).is_err());

        let exact = dir.join("exact");
        let data = vec![b'x'; 64];
        write_atomic_private(&exact, &data).unwrap();
        assert!(read_bounded(&exact, 63).is_err());
        assert_eq!(read_bounded(&exact, 64).unwrap().len(), 64);
        assert_eq!(read_bounded(&exact, 65).unwrap().len(), 64);

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_private_refuses_symlink_and_symlink_preserving_follows() {
        use std::os::unix::fs::symlink;

        let dir = std::env::temp_dir().join(format!(
            "agy-tools-symlink-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let real = dir.join("real.txt");
        write_atomic_private(&real, b"orig").unwrap();
        let link = dir.join("link.txt");
        symlink(&real, &link).unwrap();

        assert!(write_atomic_private(&link, b"hijack").is_err());
        assert_eq!(fs::read(&real).unwrap(), b"orig");

        write_atomic_symlink_preserving(&link, b"updated").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&real).unwrap(), b"updated");

        let _ = fs::remove_dir_all(&dir);
    }
}
