use std::path::PathBuf;

use usage_core::fs_safe::{ensure_private_dir, save_private_file_atomic};

use crate::NativeHostState;
use crate::bar_json::build_runtime_status_json;

/// Returns the private per-user runtime status JSON path consumed read-only by
/// external Linux bar integrations such as the optional KDE Plasma 6 Plasmoid.
pub fn runtime_status_json_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed)
                .join("antigravity-usage-monitor")
                .join("status.json");
        }
    }
    let uid = unsafe { libc::geteuid() };
    std::env::temp_dir()
        .join(format!("antigravity-usage-monitor-{uid}"))
        .join("status.json")
}

/// Atomically writes live compact metrics (`0600`) to `$XDG_RUNTIME_DIR/antigravity-usage-monitor/status.json`.
pub fn write_runtime_bar_state(state: &NativeHostState) {
    let path = runtime_status_json_path();
    if let Some(parent) = path.parent() {
        if !ensure_private_dir(parent) {
            return;
        }
    }
    let payload = build_runtime_status_json(&state.metrics, state.is_syncing);
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        let _ = save_private_file_atomic(&path, &bytes);
    }
}

pub fn remove_runtime_bar_state() {
    let path = runtime_status_json_path();
    let _ = std::fs::remove_file(path);
}
