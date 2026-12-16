use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::unix_common::UnixSingleInstanceGuard;

const DESKTOP_FILE_NAME: &str = "antigravity-usage-monitor.desktop";

pub struct SingleInstanceGuard {
    _inner: UnixSingleInstanceGuard,
}

impl SingleInstanceGuard {
    pub fn try_acquire() -> Option<Self> {
        let lock_path = lock_file_path();
        UnixSingleInstanceGuard::try_acquire(&lock_path).map(|inner| Self { _inner: inner })
    }
}

fn lock_file_path() -> PathBuf {
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        let p = PathBuf::from(runtime.trim());
        if p.is_dir() {
            return p.join("antigravity-usage-monitor.lock");
        }
    }
    let uid = unsafe { libc::geteuid() };
    std::env::temp_dir().join(format!("antigravity-usage-monitor-{uid}.lock"))
}

fn autostart_desktop_path() -> Option<PathBuf> {
    if let Ok(cfg) = std::env::var("XDG_CONFIG_HOME") {
        let trimmed = cfg.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed).join("autostart").join(DESKTOP_FILE_NAME));
        }
    }
    let home = std::env::var("HOME").ok()?;
    Some(
        PathBuf::from(home)
            .join(".config")
            .join("autostart")
            .join(DESKTOP_FILE_NAME),
    )
}

pub fn is_autostart_enabled() -> bool {
    autostart_desktop_path().is_some_and(|p| p.is_file())
}

pub fn set_autostart_enabled(enabled: bool, exe_path: &Path) -> Result<(), String> {
    let Some(path) = autostart_desktop_path() else {
        return Err("无法解析 XDG autostart 目录".to_string());
    };
    if enabled {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("无法创建 autostart 目录：{e}"))?;
        }
        let exe_str = exe_path.to_string_lossy();
        let exec_line = if exe_str.contains([' ', '\t', '"']) {
            format!("\"{}\"", exe_str.replace('"', "\\\""))
        } else {
            exe_str.into_owned()
        };
        let desktop = format!(
            "[Desktop Entry]\n\
Type=Application\n\
Version=1.0\n\
Name=Antigravity Usage Monitor\n\
Comment=Monitor Antigravity official quota and local token usage\n\
Exec={exec_line}\n\
Icon=antigravity-usage-monitor\n\
Terminal=false\n\
Categories=Utility;System;Monitor;\n\
X-GNOME-Autostart-enabled=true\n"
        );
        fs::write(&path, desktop).map_err(|e| format!("写入 XDG 自启动项失败：{e}"))?;
        Ok(())
    } else {
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("移除 XDG 自启动项失败：{e}"))?;
        }
        Ok(())
    }
}

/// Opens a native Linux directory picker via `zenity` or `kdialog` (off the GPUI thread).
pub fn pick_folder_dialog(title: &str) -> Option<PathBuf> {
    // 1. Try zenity (GTK / GNOME / universal)
    if let Ok(out) = Command::new("zenity")
        .args(["--file-selection", "--directory", "--title", title])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
            return None;
        }
        // Exit code 1 means user explicitly cancelled zenity.
        if out.status.code() == Some(1) {
            return None;
        }
    }

    // 2. Fallback to kdialog (KDE Plasma)
    if let Ok(out) = Command::new("kdialog")
        .args(["--getexistingdirectory", "--title", title])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }

    None
}
