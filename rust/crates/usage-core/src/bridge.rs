use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::fs_safe::{
    ensure_private_dir, is_path_symlink_free, metadata_is_symlink_or_reparse,
    read_regular_file_limited, save_private_file_atomic,
};
use crate::quota::MAX_SNAPSHOT_BYTES;

const MAX_SETTINGS_BYTES: usize = 4 * 1024 * 1024;
pub const STATUSLINE_BRIDGE_FLAG: &str = "--statusline-bridge";
pub const CHAIN_FROM_META_FLAG: &str = "--chain-from-meta";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BridgeStatus {
    NotInstalled { existing_command: Option<String> },
    InstalledDirect,
    InstalledChained { original_command: String },
}

impl BridgeStatus {
    pub fn is_installed(&self) -> bool {
        !matches!(self, Self::NotInstalled { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SilentSyncOutcome {
    Synced,
    AuthRequired,
    CliNotFound,
    Failed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BridgeMetadata {
    had_previous_status_line: bool,
    previous_command: Option<String>,
    previous_status_line: Option<serde_json::Value>,
}

pub fn default_cli_config_dir(home_dir: &Path) -> PathBuf {
    home_dir.join(".gemini").join("antigravity-cli")
}

/// Quotes an executable path + arguments safely for execution by `agy` CLI `statusLine.command`.
fn format_command_arg(raw: &str) -> String {
    if raw.contains([' ', '\t', '"']) {
        format!("\"{}\"", raw.replace('"', "\\\""))
    } else {
        raw.to_string()
    }
}

pub fn build_bridge_command(app_executable: &Path, output_override: Option<&Path>, chained: bool) -> String {
    let mut parts = vec![
        format_command_arg(&app_executable.to_string_lossy()),
        STATUSLINE_BRIDGE_FLAG.to_string(),
    ];
    if let Some(out) = output_override {
        parts.push("--output".to_string());
        parts.push(format_command_arg(&out.to_string_lossy()));
    }
    if chained {
        parts.push(CHAIN_FROM_META_FLAG.to_string());
    }
    parts.join(" ")
}

fn command_is_managed_bridge(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    lower.contains(STATUSLINE_BRIDGE_FLAG)
        || lower.contains("usage-monitor-statusline.sh")
        || lower.contains("usage-monitor-statusline.cmd")
}

#[derive(Debug, Clone)]
pub struct StatusLineBridgeInstaller {
    pub cli_config_dir: PathBuf,
    pub app_executable: PathBuf,
}

impl StatusLineBridgeInstaller {
    pub fn new(cli_config_dir: PathBuf, app_executable: PathBuf) -> Self {
        Self {
            cli_config_dir,
            app_executable,
        }
    }

    pub fn settings_path(&self) -> PathBuf {
        self.cli_config_dir.join("settings.json")
    }

    pub fn backup_settings_path(&self) -> PathBuf {
        self.cli_config_dir.join("settings.json.usage-monitor.bak")
    }

    pub fn snapshot_path(&self) -> PathBuf {
        self.cli_config_dir.join("usage-monitor-snapshot.json")
    }

    pub fn metadata_path(&self) -> PathBuf {
        self.cli_config_dir.join("usage-monitor-bridge.json")
    }

    pub fn windows_bridge_cmd_path(&self) -> PathBuf {
        self.cli_config_dir.join("usage-monitor-statusline.cmd")
    }

    pub fn status(&self) -> BridgeStatus {
        let Ok(root) = self.read_settings_object() else {
            return BridgeStatus::NotInstalled {
                existing_command: None,
            };
        };
        let Some(status_line) = root.get("statusLine").and_then(|v| v.as_object()) else {
            return BridgeStatus::NotInstalled {
                existing_command: None,
            };
        };
        let Some(command) = status_line.get("command").and_then(|v| v.as_str()) else {
            return BridgeStatus::NotInstalled {
                existing_command: None,
            };
        };

        if command_is_managed_bridge(command) {
            if let Some(meta) = self.read_metadata() {
                if let Some(prev) = meta.previous_command.filter(|s| !s.trim().is_empty()) {
                    return BridgeStatus::InstalledChained {
                        original_command: prev,
                    };
                }
            }
            return BridgeStatus::InstalledDirect;
        }

        BridgeStatus::NotInstalled {
            existing_command: Some(command.to_string()),
        }
    }

    pub fn install(&self) -> Result<BridgeStatus, String> {
        if !ensure_private_dir(&self.cli_config_dir) {
            return Err("无法创建安全的配置目录（可能包含符号链接）".to_string());
        }
        let settings_path = self.settings_path();
        let backup_path = self.backup_settings_path();
        let meta_path = self.metadata_path();
        let cmd_script_path = self.windows_bridge_cmd_path();

        for p in [&settings_path, &backup_path, &meta_path, &cmd_script_path] {
            if !is_path_symlink_free(p, true) {
                return Err(format!("拒绝操作符号链接或挂载点：{}", p.display()));
            }
        }

        let mut root = if settings_path.exists() {
            let read = read_regular_file_limited(&settings_path, MAX_SETTINGS_BYTES)
                .ok_or_else(|| "无法读取 settings.json（可能过大、无权限或为符号链接）".to_string())?;
            let parsed: serde_json::Value = serde_json::from_slice(&read.data)
                .map_err(|e| format!("settings.json JSON 格式无效：{e}"))?;
            let obj = parsed
                .as_object()
                .cloned()
                .ok_or_else(|| "settings.json 根节点必须是 JSON 对象".to_string())?;

            // Only create backup on first install; never overwrite an existing original backup.
            if !backup_path.exists() {
                if !save_private_file_atomic(&backup_path, &read.data) {
                    return Err("备份原始 settings.json 失败".to_string());
                }
            }
            obj
        } else {
            serde_json::Map::new()
        };

        let existing_status_line = root.get("statusLine").cloned();
        let existing_command = existing_status_line
            .as_ref()
            .and_then(|v| v.get("command"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string);

        let chained_command: Option<String> = if existing_command
            .as_deref()
            .is_some_and(command_is_managed_bridge)
        {
            // Idempotent reinstall: preserve previously recorded metadata.
            self.read_metadata().and_then(|m| m.previous_command)
        } else {
            let meta = BridgeMetadata {
                had_previous_status_line: existing_status_line.is_some(),
                previous_command: existing_command.clone(),
                previous_status_line: existing_status_line.clone(),
            };
            let bytes = serde_json::to_vec_pretty(&meta)
                .map_err(|e| format!("序列化桥接元数据失败：{e}"))?;
            if !save_private_file_atomic(&meta_path, &bytes) {
                return Err("写入桥接元数据失败".to_string());
            }
            existing_command
        };

        let is_chained = chained_command
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let bridge_cmd = if cfg!(windows) {
            let chain_arg = if is_chained {
                format!(" {CHAIN_FROM_META_FLAG}")
            } else {
                String::new()
            };
            let script = format!(
                "@echo off\r\n\"{}\" {STATUSLINE_BRIDGE_FLAG}{chain_arg}\r\nexit /b 0\r\n",
                self.app_executable.to_string_lossy()
            );
            if !save_private_file_atomic(&cmd_script_path, script.as_bytes()) {
                return Err("写入 Windows statusLine 桥接脚本失败".to_string());
            }
            cmd_script_path.to_string_lossy().to_string()
        } else {
            build_bridge_command(&self.app_executable, None, is_chained)
        };

        let mut new_status_line = existing_status_line
            .as_ref()
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        new_status_line.insert("type".to_string(), serde_json::Value::String("command".to_string()));
        new_status_line.insert("command".to_string(), serde_json::Value::String(bridge_cmd));
        new_status_line.insert("enabled".to_string(), serde_json::Value::Bool(true));

        if !is_chained {
            // Keep built-in CLI status line visible when no custom user command existed.
            new_status_line.insert("stack_with_default".to_string(), serde_json::Value::Bool(true));
        }

        root.insert(
            "statusLine".to_string(),
            serde_json::Value::Object(new_status_line),
        );

        let out_bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
            .map_err(|e| format!("序列化 settings.json 失败：{e}"))?;
        if !save_private_file_atomic(&settings_path, &out_bytes) {
            return Err("写入 settings.json 失败".to_string());
        }

        if let Some(prev) = chained_command.filter(|s| !s.trim().is_empty()) {
            Ok(BridgeStatus::InstalledChained {
                original_command: prev,
            })
        } else {
            Ok(BridgeStatus::InstalledDirect)
        }
    }

    pub fn uninstall(&self) -> Result<(), String> {
        let settings_path = self.settings_path();
        let meta_path = self.metadata_path();

        for p in [&settings_path, &meta_path] {
            if !is_path_symlink_free(p, true) {
                return Err(format!("拒绝操作符号链接或挂载点：{}", p.display()));
            }
        }

        if settings_path.exists() {
            let mut root = self.read_settings_object()?;
            if let Some(meta) = self.read_metadata() {
                if meta.had_previous_status_line {
                    if let Some(prev_obj) = meta.previous_status_line {
                        root.insert("statusLine".to_string(), prev_obj);
                    }
                } else {
                    root.remove("statusLine");
                }
                let out_bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
                    .map_err(|e| format!("序列化 settings.json 失败：{e}"))?;
                if !save_private_file_atomic(&settings_path, &out_bytes) {
                    return Err("还原 settings.json 失败".to_string());
                }
            } else if root
                .get("statusLine")
                .and_then(|v| v.get("command"))
                .and_then(|v| v.as_str())
                .is_some_and(command_is_managed_bridge)
            {
                root.remove("statusLine");
                let out_bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root))
                    .map_err(|e| format!("序列化 settings.json 失败：{e}"))?;
                if !save_private_file_atomic(&settings_path, &out_bytes) {
                    return Err("还原 settings.json 失败".to_string());
                }
            }
        }

        for p in [&meta_path, &self.windows_bridge_cmd_path()] {
            if let Ok(meta) = std::fs::symlink_metadata(p) {
                if !metadata_is_symlink_or_reparse(&meta) && meta.is_file() {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        Ok(())
    }

    fn read_settings_object(&self) -> Result<serde_json::Map<String, serde_json::Value>, String> {
        let path = self.settings_path();
        let read = read_regular_file_limited(&path, MAX_SETTINGS_BYTES)
            .ok_or_else(|| "无法读取 settings.json".to_string())?;
        let parsed: serde_json::Value = serde_json::from_slice(&read.data)
            .map_err(|e| format!("settings.json JSON 无效：{e}"))?;
        parsed
            .as_object()
            .cloned()
            .ok_or_else(|| "settings.json 根节点不是对象".to_string())
    }

    fn read_metadata(&self) -> Option<BridgeMetadata> {
        let read = read_regular_file_limited(&self.metadata_path(), 512 * 1024)?;
        serde_json::from_slice(&read.data).ok()
    }
}

/// Merges a captured statusLine snapshot payload with any previously stored `plan_tier` / `email`
/// fields (when omitted in the new snapshot), injects `_captured_at`, and persists atomically.
pub fn persist_captured_snapshot(raw_bytes: &[u8], snapshot_path: &Path) -> Result<(), String> {
    let parsed: serde_json::Value =
        serde_json::from_slice(raw_bytes).map_err(|e| format!("无效快照 JSON：{e}"))?;
    let mut obj = parsed
        .as_object()
        .cloned()
        .ok_or_else(|| "快照 JSON 根节点必须是对象".to_string())?;

    // Preserve previous plan_tier/email/conversation metadata if omitted in latest tick.
    if let Some(prev_read) = read_regular_file_limited(snapshot_path, MAX_SNAPSHOT_BYTES) {
        if let Ok(prev_val) = serde_json::from_slice::<serde_json::Value>(&prev_read.data) {
            if let Some(prev_obj) = prev_val.as_object() {
                for key in ["plan_tier", "email", "conversation_id", "conversation_title", "version"] {
                    let missing_or_empty = match obj.get(key) {
                        None | Some(serde_json::Value::Null) => true,
                        Some(serde_json::Value::String(s)) => s.trim().is_empty(),
                        _ => false,
                    };
                    if missing_or_empty {
                        if let Some(prev_v) = prev_obj.get(key) {
                            if !prev_v.is_null() {
                                obj.insert(key.to_string(), prev_v.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    let now_sec = Utc::now().timestamp_millis() as f64 / 1000.0;
    obj.insert("_captured_at".to_string(), serde_json::json!(now_sec));

    let out_bytes = serde_json::to_vec(&serde_json::Value::Object(obj))
        .map_err(|e| format!("序列化快照失败：{e}"))?;
    if !save_private_file_atomic(snapshot_path, &out_bytes) {
        return Err("原子写入快照文件失败".to_string());
    }
    Ok(())
}

/// Executes the self-hosted `--statusline-bridge` subcommand invoked by `agy` CLI.
/// Reads JSON from stdin, persists atomically to `output_path`, optionally chains the user's
/// original statusLine command, and ALWAYS returns exit code `0`.
pub fn run_statusline_bridge(
    output_path: &Path,
    cli_config_dir: &Path,
    chain_from_meta: bool,
    explicit_chain: Option<&str>,
) -> i32 {
    let mut buf = Vec::with_capacity(8192);
    let mut stdin = io::stdin().take((MAX_SNAPSHOT_BYTES + 1) as u64);
    if stdin.read_to_end(&mut buf).is_err() {
        return 0;
    }
    if buf.len() > MAX_SNAPSHOT_BYTES || buf.is_empty() {
        return 0;
    }

    // Best-effort atomic snapshot write; never fail the CLI.
    let _ = persist_captured_snapshot(&buf, output_path);

    let chain_cmd: Option<String> = explicit_chain
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if !chain_from_meta {
                return None;
            }
            let meta_path = cli_config_dir.join("usage-monitor-bridge.json");
            let read = read_regular_file_limited(&meta_path, 512 * 1024)?;
            let meta: BridgeMetadata = serde_json::from_slice(&read.data).ok()?;
            meta.previous_command.filter(|s| !s.trim().is_empty())
        });

    if let Some(cmd) = chain_cmd {
        let mut child_cmd = if cfg!(windows) {
            let mut c = Command::new("cmd.exe");
            c.args(["/C", &cmd]);
            c
        } else {
            let mut c = Command::new("/bin/sh");
            c.args(["-c", &cmd]);
            c
        };
        if let Ok(mut child) = child_cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut child_in) = child.stdin.take() {
                let _ = child_in.write_all(&buf);
            }
            let _ = child.wait();
        }
    }

    0
}

/// Reads the user's existing `settings.json` (read-only) and writes a merged temporary
/// `settings.json` overriding only `statusLine` to point at our self-hosted bridge probe output.
/// Never touches the user's real `settings.json` on disk.
pub fn write_merged_probe_settings(
    user_settings_path: &Path,
    probe_output_path: &Path,
    app_executable: &Path,
    temp_dir: &Path,
) -> Result<PathBuf, String> {
    let mut merged = serde_json::Map::new();
    if let Some(read) = read_regular_file_limited(user_settings_path, MAX_SETTINGS_BYTES) {
        if let Ok(serde_json::Value::Object(existing)) = serde_json::from_slice(&read.data) {
            merged = existing;
        }
    }

    let probe_cmd = if cfg!(windows) {
        // On Windows, Go's `exec.Command("cmd", "/c", command)` escapes embedded double quotes
        // as `\"`, so invoking a `.cmd` shim with zero quotes in `statusLine.command` is required.
        let shim_path = temp_dir.join("probe.cmd");
        let shim_body = format!(
            "@echo off\r\n\"{}\" {STATUSLINE_BRIDGE_FLAG} --output \"{}\"\r\nexit /b 0\r\n",
            app_executable.to_string_lossy(),
            probe_output_path.to_string_lossy()
        );
        if !save_private_file_atomic(&shim_path, shim_body.as_bytes()) {
            return Err("写入临时 Windows 探测脚本失败".to_string());
        }
        shim_path.to_string_lossy().to_string()
    } else {
        build_bridge_command(app_executable, Some(probe_output_path), false)
    };
    // Strip user interactive title/hook commands from the ephemeral probe config so
    // silent background quota sync never triggers external TUI hooks or side-effects.
    merged.remove("title");
    merged.remove("hooks");

    merged.insert(
        "statusLine".to_string(),
        serde_json::json!({
            "type": "command",
            "command": probe_cmd,
            "enabled": true,
        }),
    );

    let out_path = temp_dir.join("settings.json");
    let bytes = serde_json::to_vec(&serde_json::Value::Object(merged))
        .map_err(|e| format!("序列化临时探测配置失败：{e}"))?;
    if !save_private_file_atomic(&out_path, &bytes) {
        return Err("写入临时探测配置失败".to_string());
    }
    Ok(out_path)
}

/// Classifies probe log output to distinguish genuine sign-out/revocation from transient
/// network/proxy errors (1:1 port of Swift `SilentCLISyncer.classifyAuthProbeFailure`).
pub fn classify_auth_probe_failure(
    log_text: &str,
    saw_authenticating_timeout: bool,
) -> SilentSyncOutcome {
    let lower = log_text.to_ascii_lowercase();

    let has_definitive_revocation = lower.contains("invalid_grant")
        || lower.contains("token has been expired or revoked")
        || lower.contains("refresh token revoked")
        || lower.contains("keyringauth: no token")
        || lower.contains("secret not found in keyring");
    if has_definitive_revocation && !lower.contains("oauth: authenticated successfully") {
        return SilentSyncOutcome::AuthRequired;
    }

    let has_network_error = lower.contains("token refresh failed due to network error")
        || lower.contains("token validation failed due to network error")
        || (lower.contains("oauth2.googleapis.com/token")
            && (lower.contains("eof")
                || lower.contains("timeout")
                || lower.contains("connection refused")
                || lower.contains("no such host")
                || lower.contains("network is unreachable")
                || lower.contains("tls")
                || lower.contains("connection reset")));
    if has_network_error {
        return SilentSyncOutcome::Failed(
            "网络或代理波动导致 OAuth 校验暂时失败，稍后将自动重试".to_string(),
        );
    }

    if lower.contains("oauth: authenticated successfully") {
        return SilentSyncOutcome::Failed(
            "已通过登录校验，但拉取官方额度超时，稍后将自动重试".to_string(),
        );
    }
    if lower.contains("keyringauth: loaded token") {
        return SilentSyncOutcome::Failed(
            "后台登录态校验超时（本地凭证仍在），稍后将自动重试".to_string(),
        );
    }

    if saw_authenticating_timeout {
        return SilentSyncOutcome::AuthRequired;
    }

    SilentSyncOutcome::Failed("超时未获取到官方额度，稍后将自动重试".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "aum-bridge-test-{tag}-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn install_and_uninstall_direct_and_chained_are_fully_reversible() {
        let dir = temp_dir("reversible");
        let exe = PathBuf::from(r"C:\Program Files\Antigravity Usage Monitor\antigravity-usage-monitor.exe");
        let installer = StatusLineBridgeInstaller::new(dir.clone(), exe.clone());

        // 1. Direct install when no settings.json existed
        assert_eq!(
            installer.status(),
            BridgeStatus::NotInstalled {
                existing_command: None
            }
        );
        let st1 = installer.install().unwrap();
        assert_eq!(st1, BridgeStatus::InstalledDirect);
        assert_eq!(installer.status(), BridgeStatus::InstalledDirect);
        installer.uninstall().unwrap();
        assert_eq!(
            installer.status(),
            BridgeStatus::NotInstalled {
                existing_command: None
            }
        );

        // 2. Chained install preserves existing custom statusLine and original backup
        let original = serde_json::json!({
            "theme": "dark",
            "statusLine": {
                "type": "command",
                "command": "my-custom-statusline --short",
                "padding": 2,
                "enabled": true
            }
        });
        fs::write(
            installer.settings_path(),
            serde_json::to_vec_pretty(&original).unwrap(),
        )
        .unwrap();

        let st2 = installer.install().unwrap();
        assert_eq!(
            st2,
            BridgeStatus::InstalledChained {
                original_command: "my-custom-statusline --short".to_string()
            }
        );
        assert!(installer.backup_settings_path().exists());

        // Re-install idempotently keeps original command in metadata
        let st2_again = installer.install().unwrap();
        assert_eq!(st2_again, st2);

        // Uninstall restores exact previous statusLine object + untouched theme key
        installer.uninstall().unwrap();
        let restored: serde_json::Value =
            serde_json::from_slice(&fs::read(installer.settings_path()).unwrap()).unwrap();
        assert_eq!(restored["theme"], "dark");
        assert_eq!(
            restored["statusLine"]["command"],
            "my-custom-statusline --short"
        );
        assert_eq!(restored["statusLine"]["padding"], 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_snapshot_merges_omitted_plan_tier_and_email() {
        let dir = temp_dir("snapshot-merge");
        let snap = dir.join("usage-monitor-snapshot.json");

        persist_captured_snapshot(
            br#"{"plan_tier":"ULTRA","email":"user@example.com","quota":{"gemini_5h":{"remaining_fraction":0.8}}}"#,
            &snap,
        )
        .unwrap();
        persist_captured_snapshot(
            br#"{"quota":{"gemini_5h":{"remaining_fraction":0.6}}}"#,
            &snap,
        )
        .unwrap();

        let merged: serde_json::Value =
            serde_json::from_slice(&fs::read(&snap).unwrap()).unwrap();
        assert_eq!(merged["plan_tier"], "ULTRA");
        assert_eq!(merged["email"], "user@example.com");
        assert_eq!(merged["quota"]["gemini_5h"]["remaining_fraction"], 0.6);
        assert!(merged["_captured_at"].as_f64().is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn auth_probe_failure_classification_distinguishes_network_from_signout() {
        assert_eq!(
            classify_auth_probe_failure("keyringauth: no token found", false),
            SilentSyncOutcome::AuthRequired
        );
        assert!(matches!(
            classify_auth_probe_failure("token refresh failed due to network error: EOF", true),
            SilentSyncOutcome::Failed(_)
        ));
        assert!(matches!(
            classify_auth_probe_failure("oauth: authenticated successfully", true),
            SilentSyncOutcome::Failed(_)
        ));
    }
}
