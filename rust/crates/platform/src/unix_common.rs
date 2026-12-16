#![cfg(unix)]

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const SYNC_TEMP_DIR_PREFIX: &str = "agy-silent-sync-";
pub const AGY_SYNC_WRAPPER_FLAG: &str = "--agy-sync-wrapper";

/// Process-lifetime POSIX `flock(LOCK_EX | LOCK_NB)` single-instance guard.
/// Automatically released by the OS kernel even on `SIGKILL`.
pub struct UnixSingleInstanceGuard {
    _file: File,
}

impl UnixSingleInstanceGuard {
    pub fn try_acquire(lock_path: &Path) -> Option<Self> {
        if let Some(parent) = lock_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .open(lock_path)
            .ok()?;

        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return None;
        }
        let _ = file.set_len(0);
        let mut f = file;
        let _ = writeln!(f, "{}", std::process::id());
        Some(Self { _file: f })
    }
}

/// Extracts owner PID from an `agy-silent-sync-<ownerPid>-<nonce>` marker in argv.
pub fn extract_sync_owner_pid(command_line: &str) -> Option<i32> {
    let idx = command_line.find(SYNC_TEMP_DIR_PREFIX)?;
    let suffix = &command_line[idx + SYNC_TEMP_DIR_PREFIX.len()..];
    let digits: String = suffix.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse::<i32>().ok()
}

/// Returns `true` if `pid` no longer exists (`ESRCH`).
pub fn is_pid_definitely_dead(pid: i32) -> bool {
    if pid <= 0 {
        return true;
    }
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return false;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

/// Removes stale `agy-silent-sync-*` directories in `std::env::temp_dir()` older than 1 hour.
pub fn remove_stale_sync_temp_dirs() {
    let temp_root = std::env::temp_dir();
    let Ok(entries) = fs::read_dir(&temp_root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with(SYNC_TEMP_DIR_PREFIX) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let is_old = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age > Duration::from_secs(3600));
        if is_old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

pub fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111) != 0
}

pub fn set_cloexec(fd: libc::c_int) {
    if fd < 0 {
        return;
    }
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
        }
    }
}

pub fn set_nonblocking(fd: libc::c_int) {
    if fd < 0 {
        return;
    }
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

/// Builds a sanitized PATH + environment suitable for launching `agy` CLI in background PTY probes.
pub fn build_posix_probe_env() -> Vec<(String, String)> {
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let extra_paths = format!(
        "{home}/.local/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    );
    let mut env: Vec<(String, String)> = Vec::new();
    let mut saw_path = false;
    let mut saw_term = false;
    let mut saw_home = false;

    for (k, v) in std::env::vars() {
        match k.as_str() {
            "PATH" => {
                saw_path = true;
                let merged = if v.is_empty() {
                    extra_paths.clone()
                } else {
                    format!("{extra_paths}:{v}")
                };
                env.push((k, merged));
            }
            "TERM" => {
                saw_term = true;
                env.push((k, "xterm-256color".to_string()));
            }
            "HOME" => {
                saw_home = true;
                env.push((k, home.clone()));
            }
            _ => env.push((k, v)),
        }
    }
    if !saw_path {
        env.push(("PATH".to_string(), extra_paths));
    }
    if !saw_term {
        env.push(("TERM".to_string(), "xterm-256color".to_string()));
    }
    if !saw_home {
        env.push(("HOME".to_string(), home));
    }
    env
}

/// Checks common Node version managers (`nvm`, `fnm`, `mise`, `volta`) under `$HOME` for `agy`.
pub fn collect_version_manager_agy_candidates(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    out.push(home.join(".local/bin/agy"));
    out.push(home.join(".npm-global/bin/agy"));
    out.push(home.join(".volta/bin/agy"));
    out.push(home.join(".local/share/mise/shims/agy"));
    out.push(home.join(".asdf/shims/agy"));

    // Scan ~/.nvm/versions/node/*/bin/agy (newest first by lexical order)
    let nvm_dir = home.join(".nvm/versions/node");
    if let Ok(entries) = fs::read_dir(&nvm_dir) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("bin/agy"))
            .collect();
        versions.sort();
        versions.reverse();
        out.extend(versions);
    }

    // Scan ~/.fnm/node-versions/*/installation/bin/agy
    let fnm_dir = home.join(".fnm/node-versions");
    if let Ok(entries) = fs::read_dir(&fnm_dir) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path().join("installation/bin/agy"))
            .collect();
        versions.sort();
        versions.reverse();
        out.extend(versions);
    }

    out
}
