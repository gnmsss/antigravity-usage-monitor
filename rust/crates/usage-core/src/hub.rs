use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::formatting::format_countdown_seconds;
use crate::fs_safe::{
    VersionedLoadResult, fnv1a64, is_path_symlink_free, load_versioned_json,
    save_private_file_atomic,
};
use crate::pricing::{cost_usd, is_gemini_quota_family, price_for};
use crate::quota::{OfficialQuotaPayload, QuotaWindowKind};
use crate::telemetry::TranscriptRecord;
use crate::updater::CURRENT_APP_VERSION;

/// Top-level client mode: standalone local-only (default) or connected to 1+ private Hub groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HubRunMode {
    #[default]
    Standalone,
    Connected,
}

/// Informational deployment target hint chosen by the user (`cloudflare` vs `vps`).
/// Both run the exact same `/api/v1` protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HubDeployHint {
    #[default]
    Cloudflare,
    Vps,
}

impl HubDeployHint {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Cloudflare => "Cloudflare 免费层",
            Self::Vps => "VPS / NAS 自托管",
        }
    }

    pub fn from_url_hint(url: &str) -> Self {
        let lower = url.to_ascii_lowercase();
        if lower.contains(".workers.dev") || lower.contains("cloudflare") {
            Self::Cloudflare
        } else {
            Self::Vps
        }
    }
}

/// Group accounting mode configured on the Hub server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HubPoolMode {
    #[default]
    SharedPool,
    IndependentPool,
}

impl HubPoolMode {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::SharedPool => "共享池 · 家庭拼车",
            Self::IndependentPool => "独立池 · 多账号多设备",
        }
    }
}

/// Persisted private connection to a single Group Hub group (`0600` private file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubConnectionConfig {
    pub id: String,
    pub server_url: String,
    #[serde(default)]
    pub deploy_hint: HubDeployHint,
    pub group_id: String,
    pub group_name: String,
    #[serde(default)]
    pub pool_mode: HubPoolMode,
    pub member_id: String,
    pub member_name: String,
    #[serde(default)]
    pub bound_email: String,
    pub token: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub added_at_ms: i64,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HubSettings {
    #[serde(default)]
    pub mode: HubRunMode,
    #[serde(default)]
    pub preferred_deploy: HubDeployHint,
    #[serde(default)]
    pub connections: Vec<HubConnectionConfig>,
}

impl HubSettings {
    pub fn has_active_connections(&self) -> bool {
        self.mode == HubRunMode::Connected && self.connections.iter().any(|c| c.enabled)
    }

    pub fn upsert_connection(&mut self, conn: HubConnectionConfig) {
        if let Some(existing) = self.connections.iter_mut().find(|c| {
            c.server_url.eq_ignore_ascii_case(&conn.server_url)
                && c.group_id == conn.group_id
                && c.member_id == conn.member_id
        }) {
            *existing = conn;
        } else {
            self.connections.push(conn);
        }
        self.mode = HubRunMode::Connected;
    }

    pub fn remove_connection(&mut self, id: &str) -> bool {
        let before = self.connections.len();
        self.connections.retain(|c| c.id != id);
        if self.connections.is_empty() {
            self.mode = HubRunMode::Standalone;
        }
        self.connections.len() != before
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubSettingsFile {
    version: u32,
    updated_at: String,
    hub: HubSettings,
}

fn validate_hub_settings_file(raw: &serde_json::Value) -> Option<HubSettingsFile> {
    let obj = raw.as_object()?;
    if obj.get("version")?.as_u64()? != 1 {
        return None;
    }
    let hub: HubSettings = serde_json::from_value(obj.get("hub")?.clone()).ok()?;
    let updated_at = obj
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    Some(HubSettingsFile {
        version: 1,
        updated_at,
        hub,
    })
}

pub struct HubSettingsStore {
    pub file_path: PathBuf,
    read_only_future_version: bool,
}

impl HubSettingsStore {
    pub fn new(file_path: PathBuf) -> Self {
        Self {
            file_path,
            read_only_future_version: false,
        }
    }

    pub fn load(&mut self) -> HubSettings {
        let now_ms = Utc::now().timestamp_millis();
        match load_versioned_json(
            &self.file_path,
            1,
            validate_hub_settings_file,
            now_ms,
            512 * 1024,
            false,
        ) {
            VersionedLoadResult::Loaded(file) => file.hub,
            VersionedLoadResult::FutureVersion => {
                self.read_only_future_version = true;
                HubSettings::default()
            }
            VersionedLoadResult::Empty | VersionedLoadResult::Unreadable => HubSettings::default(),
        }
    }

    pub fn save(&self, hub: &HubSettings) -> bool {
        if self.read_only_future_version {
            return false;
        }
        let payload = HubSettingsFile {
            version: 1,
            updated_at: DateTime::<Utc>::from_timestamp_millis(Utc::now().timestamp_millis())
                .unwrap_or_else(Utc::now)
                .to_rfc3339(),
            hub: hub.clone(),
        };
        let Ok(bytes) = serde_json::to_vec_pretty(&payload) else {
            return false;
        };
        save_private_file_atomic(&self.file_path, &bytes)
    }
}

/// Decoded invite payload from `aum-hub://join?d=<base64url(JSON)>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubInvitePayload {
    pub v: u32,
    pub url: String,
    #[serde(default)]
    pub deploy_hint: HubDeployHint,
    pub group_id: String,
    pub group_name: String,
    #[serde(default)]
    pub mode: HubPoolMode,
    pub member_id: String,
    pub member_name: String,
    #[serde(default)]
    pub bound_email: String,
    pub token: String,
}

impl HubInvitePayload {
    pub fn into_connection(self, now_ms: i64) -> HubConnectionConfig {
        let clean_url = self.url.trim().trim_end_matches('/').to_string();
        let id = format!(
            "hub-{:016x}",
            fnv1a64(format!("{clean_url}|{}|{}", self.group_id, self.member_id).as_bytes())
        );
        HubConnectionConfig {
            id,
            server_url: clean_url,
            deploy_hint: self.deploy_hint,
            group_id: self.group_id,
            group_name: self.group_name,
            pool_mode: self.mode,
            member_id: self.member_id,
            member_name: self.member_name,
            bound_email: self.bound_email.trim().to_ascii_lowercase(),
            token: self.token,
            enabled: true,
            added_at_ms: now_ms,
        }
    }
}

/// Pure RFC 4648 base64 / base64url decoder (zero extra crate needed in `usage-core`).
fn decode_base64url(input: &str) -> Result<Vec<u8>, String> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;

    for b in cleaned {
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return Err("邀请码包含非法 Base64 字符".to_string()),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

/// Parses an invite code (`aum-hub://join?d=...` or raw base64url JSON) and validates URL safety.
pub fn parse_invite_code(raw: &str) -> Result<HubInvitePayload, String> {
    let trimmed = raw.trim().trim_matches(['"', '\'']);
    if trimmed.is_empty() {
        return Err("邀请码为空".to_string());
    }
    let b64 = if let Some(rest) = trimmed.strip_prefix("aum-hub://") {
        let query = rest
            .split_once('?')
            .map(|(_, q)| q)
            .ok_or_else(|| "邀请码格式不正确（缺少 ?d= 参数）".to_string())?;
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix("d="))
            .ok_or_else(|| "邀请码缺少 d= 数据字段".to_string())?
    } else if trimmed.starts_with('{') {
        return serde_json::from_str::<HubInvitePayload>(trimmed)
            .map_err(|e| format!("解析邀请 JSON 失败：{e}"));
    } else {
        trimmed
    };

    let decoded = decode_base64url(b64)?;
    let payload: HubInvitePayload =
        serde_json::from_slice(&decoded).map_err(|e| format!("邀请码内容解析失败：{e}"))?;
    if payload.v != 1 {
        return Err(format!("不支持的邀请码版本 v{}", payload.v));
    }
    validate_hub_server_url(&payload.url)?;
    if payload.token.trim().is_empty()
        || payload.group_id.trim().is_empty()
        || payload.member_id.trim().is_empty()
    {
        return Err("邀请码缺少必要的群组或密钥字段".to_string());
    }
    Ok(payload)
}

/// Validates a Hub server URL:
/// - Allows `https://` for any Cloudflare / VPS / custom domain host (rejects userinfo/whitespace).
/// - Allows `http://` ONLY for local loopback or private RFC1918 LAN addresses (`localhost`, `127.0.0.1`,
///   `10.*`, `192.168.*`, `172.16-31.*`, `*.local`) so home NAS / Docker LAN deployments work safely.
pub fn validate_hub_server_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty()
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        || trimmed.contains('\\')
    {
        return Err("服务端地址格式无效".to_string());
    }
    let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (false, r)
    } else {
        return Err("服务端地址必须以 https://（或内网 http://）开头".to_string());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err("服务端地址不能包含用户名密码或空主机名".to_string());
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host.is_empty() {
        return Err("服务端主机名为空".to_string());
    }
    if !is_https && !is_private_or_loopback_host(&host) {
        return Err("公网地址必须使用 HTTPS（仅 localhost / 局域网 NAS 允许 HTTP）".to_string());
    }
    Ok(trimmed.to_string())
}

fn is_private_or_loopback_host(host: &str) -> bool {
    if host == "localhost"
        || host == "127.0.0.1"
        || host == "::1"
        || host.ends_with(".local")
        || host.ends_with(".lan")
    {
        return true;
    }
    let parts: Vec<u8> = host
        .split('.')
        .filter_map(|p| p.parse::<u8>().ok())
        .collect();
    if parts.len() == 4 {
        if parts[0] == 10 || parts[0] == 127 {
            return true;
        }
        if parts[0] == 192 && parts[1] == 168 {
            return true;
        }
        if parts[0] == 172 && (16..=31).contains(&parts[1]) {
            return true;
        }
    }
    false
}

// --- Pure numeric wire payloads (100% compatible with hub/src/core.mjs) ---

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubBucketEntry {
    pub day_key: String,
    pub pool: String, // "gemini" | "third_party"
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub thinking_tokens: u64,
    pub cost_usd: f64,
    pub requests: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HubOfficialQuotaSummary {
    pub has_snapshot: bool,
    #[serde(default)]
    pub captured_at_ms: i64,
    #[serde(default)]
    pub plan_tier: String,
    pub gemini_5h_used_pct: Option<f64>,
    pub gemini_5h_reset_at_ms: Option<i64>,
    pub gemini_weekly_used_pct: Option<f64>,
    pub gemini_weekly_reset_at_ms: Option<i64>,
    pub third_party_5h_used_pct: Option<f64>,
    pub third_party_5h_reset_at_ms: Option<i64>,
    pub third_party_weekly_used_pct: Option<f64>,
    pub third_party_weekly_reset_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubSyncRequest {
    pub schema_version: u32,
    pub device_id: String,
    pub device_label: String,
    pub app_version: String,
    pub sent_at_ms: i64,
    pub account_email: String,
    pub buckets: Vec<HubBucketEntry>,
    pub official_quota: HubOfficialQuotaSummary,
}

pub const FAMILY_GUARD_FLAG: &str = "--family-guard";
pub const FAMILY_GUARD_HOOK_KEY: &str = "antigravity-usage-monitor-family-guard";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubGuardCacheEntry {
    pub connection_id: String,
    pub group_name: String,
    pub bound_email: String,
    pub pool_mode: HubPoolMode,
    pub policy: HubGuardPolicy,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubGuardCacheFile {
    version: u32,
    updated_at: String,
    entries: Vec<HubGuardCacheEntry>,
}

fn validate_guard_cache_file(raw: &serde_json::Value) -> Option<HubGuardCacheFile> {
    let obj = raw.as_object()?;
    if obj.get("version")?.as_u64()? != 1 {
        return None;
    }
    let entries: Vec<HubGuardCacheEntry> =
        serde_json::from_value(obj.get("entries")?.clone()).ok()?;
    let updated_at = obj
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    Some(HubGuardCacheFile {
        version: 1,
        updated_at,
        entries,
    })
}

pub struct HubGuardCacheStore {
    pub file_path: PathBuf,
    read_only_future_version: bool,
}

impl HubGuardCacheStore {
    pub fn new(file_path: PathBuf) -> Self {
        Self {
            file_path,
            read_only_future_version: false,
        }
    }

    pub fn load(&mut self) -> Vec<HubGuardCacheEntry> {
        let now_ms = Utc::now().timestamp_millis();
        match load_versioned_json(
            &self.file_path,
            1,
            validate_guard_cache_file,
            now_ms,
            512 * 1024,
            false,
        ) {
            VersionedLoadResult::Loaded(file) => file.entries,
            VersionedLoadResult::FutureVersion => {
                self.read_only_future_version = true;
                Vec::new()
            }
            VersionedLoadResult::Empty | VersionedLoadResult::Unreadable => Vec::new(),
        }
    }

    pub fn save(&self, entries: &[HubGuardCacheEntry]) -> bool {
        if self.read_only_future_version {
            return false;
        }
        let payload = HubGuardCacheFile {
            version: 1,
            updated_at: Utc::now().to_rfc3339(),
            entries: entries.to_vec(),
        };
        let Ok(bytes) = serde_json::to_vec_pretty(&payload) else {
            return false;
        };
        save_private_file_atomic(&self.file_path, &bytes)
    }

    pub fn upsert_entry(&mut self, entry: HubGuardCacheEntry) -> bool {
        let mut entries = self.load();
        if let Some(existing) = entries
            .iter_mut()
            .find(|e| e.connection_id == entry.connection_id)
        {
            *existing = entry;
        } else {
            entries.push(entry);
        }
        self.save(&entries)
    }

    pub fn remove_entry(&mut self, connection_id: &str) -> bool {
        let mut entries = self.load();
        entries.retain(|e| e.connection_id != connection_id);
        self.save(&entries)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FamilyGuardHookStatus {
    Installed,
    NotInstalled,
}

/// Reversible installer for the official Antigravity `PreInvocation` 0-Token guard hook
/// in `~/.gemini/config/hooks.json` (preserves all other user hooks untouched).
pub struct FamilyGuardHookInstaller {
    pub hooks_json_path: PathBuf,
    pub app_executable: PathBuf,
}

impl FamilyGuardHookInstaller {
    pub fn new(home_dir: &std::path::Path, app_executable: PathBuf) -> Self {
        Self {
            hooks_json_path: home_dir.join(".gemini").join("config").join("hooks.json"),
            app_executable,
        }
    }

    pub fn status(&self) -> FamilyGuardHookStatus {
        if !self.hooks_json_path.is_file() || !is_path_symlink_free(&self.hooks_json_path, false) {
            return FamilyGuardHookStatus::NotInstalled;
        }
        let Ok(text) = std::fs::read_to_string(&self.hooks_json_path) else {
            return FamilyGuardHookStatus::NotInstalled;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
            return FamilyGuardHookStatus::NotInstalled;
        };
        let Some(entry) = val.get(FAMILY_GUARD_HOOK_KEY).and_then(|v| v.as_object()) else {
            return FamilyGuardHookStatus::NotInstalled;
        };
        let enabled = entry
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if enabled && entry.get("PreInvocation").is_some() {
            FamilyGuardHookStatus::Installed
        } else {
            FamilyGuardHookStatus::NotInstalled
        }
    }

    pub fn install(&self) -> Result<(), String> {
        if let Some(parent) = self.hooks_json_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建 hooks 配置目录失败：{e}"))?;
        }
        if self.hooks_json_path.exists() && !is_path_symlink_free(&self.hooks_json_path, false) {
            return Err("检测到 hooks.json 为符号链接，出于安全考虑拒绝写入".to_string());
        }

        let mut root_map = if self.hooks_json_path.is_file() {
            let text = std::fs::read_to_string(&self.hooks_json_path)
                .map_err(|e| format!("读取现有 hooks.json 失败：{e}"))?;
            if text.trim().is_empty() {
                serde_json::Map::new()
            } else {
                serde_json::from_str::<serde_json::Value>(&text)
                    .map_err(|e| format!("现有 hooks.json 格式无效：{e}"))?
                    .as_object()
                    .cloned()
                    .ok_or_else(|| "现有 hooks.json 顶层必须为 JSON 对象".to_string())?
            }
        } else {
            serde_json::Map::new()
        };

        let exe_str = self.app_executable.to_string_lossy();
        let command = format!("\"{exe_str}\" {FAMILY_GUARD_FLAG}");
        root_map.insert(
            FAMILY_GUARD_HOOK_KEY.to_string(),
            serde_json::json!({
                "enabled": true,
                "PreInvocation": [
                    {
                        "type": "command",
                        "command": command,
                        "timeout": 5
                    }
                ]
            }),
        );

        let bytes = serde_json::to_vec_pretty(&serde_json::Value::Object(root_map))
            .map_err(|e| format!("序列化 hooks.json 失败：{e}"))?;
        if !save_private_file_atomic(&self.hooks_json_path, &bytes) {
            return Err("写入 hooks.json 失败".to_string());
        }
        Ok(())
    }

    pub fn uninstall(&self) -> Result<(), String> {
        if !self.hooks_json_path.is_file() {
            return Ok(());
        }
        if !is_path_symlink_free(&self.hooks_json_path, false) {
            return Err("检测到 hooks.json 为符号链接，已拒绝修改".to_string());
        }
        let text = std::fs::read_to_string(&self.hooks_json_path)
            .map_err(|e| format!("读取 hooks.json 失败：{e}"))?;
        let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Ok(());
        };
        let Some(map) = val.as_object_mut() else {
            return Ok(());
        };
        if map.remove(FAMILY_GUARD_HOOK_KEY).is_none() {
            return Ok(());
        }
        if map.is_empty() {
            let _ = std::fs::remove_file(&self.hooks_json_path);
            return Ok(());
        }
        let bytes = serde_json::to_vec_pretty(&val)
            .map_err(|e| format!("序列化 hooks.json 失败：{e}"))?;
        if !save_private_file_atomic(&self.hooks_json_path, &bytes) {
            return Err("写回 hooks.json 失败".to_string());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreInvocationGuardDecision {
    Allow,
    Block { user_message: String },
}

impl PreInvocationGuardDecision {
    /// Serializes strictly to Antigravity's official `PreInvocationHookResult` protojson contract.
    pub fn to_protojson_stdout(&self) -> String {
        match self {
            Self::Allow => "{}".to_string(),
            Self::Block { user_message } => serde_json::json!({
                "injectSteps": [
                    {
                        "errorMessage": {
                            "userMessage": user_message
                        }
                    }
                ],
                "terminationBehavior": "terminate"
            })
            .to_string(),
        }
    }
}

/// Extracts ONLY `modelName` from the `PreInvocation` stdin payload.
/// Strictly NEVER reads, stores, or logs `lastUserInput` or any prompt content.
pub fn extract_hook_model_name(stdin_json: &str) -> Option<String> {
    let val: serde_json::Value = serde_json::from_str(stdin_json).ok()?;
    val.get("modelName")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Evaluates whether the upcoming model invocation should be blocked (0-Token) based on
/// the active Shared Pool guard policy, dual-pool separation, and personal account bypass.
pub fn evaluate_pre_invocation_guard(
    requested_model: Option<&str>,
    fallback_snapshot_model: Option<&str>,
    current_email: Option<&str>,
    hub_settings: &HubSettings,
    guard_entries: &[HubGuardCacheEntry],
    now_ms: i64,
) -> PreInvocationGuardDecision {
    if hub_settings.mode != HubRunMode::Connected {
        return PreInvocationGuardDecision::Allow;
    }

    let effective_model = requested_model
        .map(str::trim)
        .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("auto"))
        .or_else(|| {
            fallback_snapshot_model
                .map(str::trim)
                .filter(|m| !m.is_empty() && !m.eq_ignore_ascii_case("auto"))
        });

    let target_is_third_party = effective_model.is_some_and(|m| !is_gemini_quota_family(m));

    for conn in hub_settings.connections.iter().filter(|c| c.enabled) {
        if conn.pool_mode != HubPoolMode::SharedPool {
            continue;
        }
        // Personal non-family account auto-bypass
        if !account_matches_bound_email(&conn.bound_email, current_email) {
            continue;
        }
        let Some(entry) = guard_entries
            .iter()
            .find(|e| e.connection_id == conn.id)
        else {
            continue;
        };
        let p = &entry.policy;
        if p.locked {
            let reason_suffix = if p.lock_reason.trim().is_empty() {
                String::new()
            } else {
                format!("（原因：{}）", p.lock_reason.trim())
            };
            return PreInvocationGuardDecision::Block {
                user_message: format!(
                    "🔒 Antigravity Usage Monitor 家庭组拦截：管理员已锁定你在「{}」中的使用权限{}。本次请求已在发送前 0-Token 阻断；解锁后下一条消息自动恢复，或切换回个人非家庭组账号自动放行。",
                    entry.group_name, reason_suffix
                ),
            };
        }

        if p.is_admin_exempt {
            continue;
        }

        let blocked = if target_is_third_party {
            p.block_third_party
        } else {
            p.block_gemini
        };
        if !blocked {
            continue;
        }

        let (pool_name, share_pct, quota_pct, usage_pct, reset_at_ms, other_pool_available, other_pool_name) =
            if target_is_third_party {
                (
                    "3P / Claude",
                    p.third_party_share_of_pool_pct,
                    p.quota_third_party_pct,
                    p.third_party_quota_usage_pct,
                    p.third_party_reset_at_ms,
                    !p.block_gemini,
                    "Gemini",
                )
            } else {
                (
                    "Gemini",
                    p.gemini_share_of_pool_pct,
                    p.quota_gemini_pct,
                    p.gemini_quota_usage_pct,
                    p.gemini_reset_at_ms,
                    !p.block_third_party,
                    "Claude / 3P",
                )
            };

        let reset_hint = reset_at_ms
            .map(|ts| ((ts - now_ms).max(0) as f64) / 1000.0)
            .filter(|&secs| secs > 60.0)
            .map(|secs| {
                format!(
                    "预计 {} 后随周期重置自动恢复。",
                    format_countdown_seconds(secs.round() as u64, true)
                )
            })
            .unwrap_or_default();

        let alt_hint = if other_pool_available {
            format!("当前 {other_pool_name} 池仍有可用额度，请显式切换模型继续使用；或切回非家庭组个人账号自动放行。")
        } else {
            "请等待周期重置、联系管理员调整额度，或切回非家庭组个人 Google 账号自动放行。".to_string()
        };

        return PreInvocationGuardDecision::Block {
            user_message: format!(
                "🔒 Antigravity Usage Monitor 家庭组超额拦截（0-Token）：「{}」的 {pool_name} 共享池已超出约定份额（已占共享池 {share_pct:.1}% / 约定 {quota_pct:.0}%，达个人限额 {usage_pct:.0}%）。{reset_hint}{alt_hint}",
                entry.group_name
            ),
        };
    }

    PreInvocationGuardDecision::Allow
}

impl HubSyncRequest {
    /// Deterministic numeric fingerprint (ignoring `sent_at_ms`) for dirty-only sync deduplication.
    pub fn content_fingerprint(&self) -> u64 {
        let mut s = format!(
            "{}|{}|{:.2?}|{:.2?}|{:.2?}|{:.2?}",
            self.account_email,
            self.official_quota.has_snapshot,
            self.official_quota.gemini_5h_used_pct,
            self.official_quota.gemini_weekly_used_pct,
            self.official_quota.third_party_5h_used_pct,
            self.official_quota.third_party_weekly_used_pct
        );
        for b in &self.buckets {
            use std::fmt::Write as _;
            let _ = write!(
                &mut s,
                ";{}:{}:{}:{}:{:.4}:{}",
                b.day_key, b.pool, b.input_tokens, b.output_tokens, b.cost_usd, b.requests
            );
        }
        fnv1a64(s.as_bytes())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubGroupMeta {
    pub id: String,
    pub name: String,
    pub mode: HubPoolMode,
    #[serde(default)]
    pub over_quota_policy: String,
    #[serde(default)]
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubMemberSnapshot {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub bound_email: String,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub lock_reason: String,
    #[serde(default)]
    pub quota_gemini_pct: f64,
    #[serde(default)]
    pub quota_third_party_pct: f64,
    #[serde(default)]
    pub today_cost_usd: f64,
    #[serde(default)]
    pub week_cost_usd: f64,
    #[serde(default)]
    pub month_cost_usd: f64,
    #[serde(default)]
    pub gemini_week_cost_usd: f64,
    #[serde(default)]
    pub third_party_week_cost_usd: f64,
    #[serde(default)]
    pub week_tokens: u64,
    #[serde(default)]
    pub gemini_share_of_pool_pct: f64,
    #[serde(default)]
    pub third_party_share_of_pool_pct: f64,
    #[serde(default)]
    pub gemini_quota_usage_pct: f64,
    #[serde(default)]
    pub third_party_quota_usage_pct: f64,
    #[serde(default)]
    pub gemini_over_quota: bool,
    #[serde(default)]
    pub third_party_over_quota: bool,
    #[serde(default)]
    pub independent_quota: Option<HubOfficialQuotaSummary>,
    #[serde(default)]
    pub device_count: usize,
    #[serde(default)]
    pub last_sync_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HubTotalsSnapshot {
    #[serde(default)]
    pub today_cost_usd: f64,
    #[serde(default)]
    pub week_cost_usd: f64,
    #[serde(default)]
    pub month_cost_usd: f64,
    #[serde(default)]
    pub total_tokens_7d: u64,
    #[serde(default)]
    pub active_devices: usize,
    #[serde(default)]
    pub member_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HubAuditSummary {
    #[serde(default)]
    pub high_watermark_protections: u64,
    #[serde(default)]
    pub stale_members_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HubSyncAck {
    #[serde(default)]
    pub accepted: bool,
    #[serde(default)]
    pub email_skipped: bool,
    #[serde(default)]
    pub high_watermark_triggered: u64,
    #[serde(default)]
    pub synced_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HubGuardPolicy {
    #[serde(default)]
    pub policy: String,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub lock_reason: String,
    #[serde(default)]
    pub block_gemini: bool,
    #[serde(default)]
    pub block_third_party: bool,
    #[serde(default)]
    pub gemini_share_of_pool_pct: f64,
    #[serde(default)]
    pub quota_gemini_pct: f64,
    #[serde(default)]
    pub gemini_quota_usage_pct: f64,
    #[serde(default)]
    pub third_party_share_of_pool_pct: f64,
    #[serde(default)]
    pub quota_third_party_pct: f64,
    #[serde(default)]
    pub third_party_quota_usage_pct: f64,
    #[serde(default)]
    pub gemini_reset_at_ms: Option<i64>,
    #[serde(default)]
    pub third_party_reset_at_ms: Option<i64>,
    #[serde(default)]
    pub is_admin_exempt: bool,
    #[serde(default)]
    pub evaluated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubGroupSnapshot {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub hub_version: String,
    pub group: HubGroupMeta,
    #[serde(default)]
    pub self_member: Option<HubMemberSnapshot>,
    #[serde(default)]
    pub guard_policy: Option<HubGuardPolicy>,
    #[serde(default)]
    pub shared_official_quota: Option<HubOfficialQuotaSummary>,
    #[serde(default)]
    pub members: Vec<HubMemberSnapshot>,
    #[serde(default)]
    pub totals: HubTotalsSnapshot,
    #[serde(default)]
    pub audit_summary: HubAuditSummary,
    #[serde(default)]
    pub sync_status: Option<HubSyncAck>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubMemberProbeResponse {
    pub ok: bool,
    #[serde(default)]
    pub runtime: String,
    #[serde(default)]
    pub deploy_hint: HubDeployHint,
    pub member: HubProbeMember,
    pub group: HubGroupMeta,
    #[serde(default)]
    pub snapshot: Option<HubGroupSnapshot>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubProbeMember {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub bound_email: String,
    #[serde(default)]
    pub quota_gemini_pct: f64,
    #[serde(default)]
    pub quota_third_party_pct: f64,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub locked: bool,
}

/// Live runtime status per configured Hub connection, pushed from EngineWorker to GPUI state.
#[derive(Debug, Clone, PartialEq)]
pub struct HubConnectionRuntimeState {
    pub connection_id: String,
    pub group_name: String,
    pub server_url: String,
    pub deploy_hint: HubDeployHint,
    pub pool_mode: HubPoolMode,
    pub member_name: String,
    pub bound_email: String,
    pub enabled: bool,
    pub last_sync_at_ms: Option<i64>,
    pub last_error: Option<String>,
    pub email_mismatch_paused: bool,
    pub last_payload_json: Option<String>,
    pub snapshot: Option<HubGroupSnapshot>,
}

/// Aggregates visible transcript records into privacy-safe daily `(day_key, pool)` numeric buckets
/// for the trailing `window_days` (default 30 days). Never includes conversation IDs, titles, or text.
pub fn aggregate_hub_daily_buckets(
    records: &[TranscriptRecord],
    now_ms: i64,
    window_days: i64,
) -> Vec<HubBucketEntry> {
    let cutoff_ms = now_ms - window_days.max(1) * 86_400_000;
    let mut map: BTreeMap<(String, &'static str), HubBucketEntry> = BTreeMap::new();

    for rec in records {
        if rec.timestamp_ms < cutoff_ms {
            continue;
        }
        let Some(dt) = DateTime::<Utc>::from_timestamp_millis(rec.timestamp_ms) else {
            continue;
        };
        let day_key = dt.format("%Y-%m-%d").to_string();
        let pool = if is_gemini_quota_family(&rec.model) {
            "gemini"
        } else {
            "third_party"
        };
        let entry = map
            .entry((day_key.clone(), pool))
            .or_insert_with(|| HubBucketEntry {
                day_key,
                pool: pool.to_string(),
                input_tokens: 0,
                output_tokens: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                thinking_tokens: 0,
                cost_usd: 0.0,
                requests: 0,
            });
        entry.input_tokens = entry.input_tokens.saturating_add(rec.input_tokens);
        entry.output_tokens = entry.output_tokens.saturating_add(rec.output_tokens);
        entry.cache_read_tokens = entry.cache_read_tokens.saturating_add(rec.cache_read_tokens);
        entry.thinking_tokens = entry
            .thinking_tokens
            .saturating_add(rec.thinking_tokens.unwrap_or(0));
        if let Some(price) = price_for(&rec.model, rec.timestamp_ms) {
            entry.cost_usd += cost_usd(
                &price,
                rec.input_tokens,
                rec.cache_read_tokens,
                rec.output_tokens,
            );
        }
        entry.requests = entry.requests.saturating_add(1);
    }

    map.into_values()
        .map(|mut b| {
            b.cost_usd = (b.cost_usd * 10_000.0).round() / 10_000.0;
            b
        })
        .collect()
}

pub fn summarize_official_quota_for_hub(
    quota: &OfficialQuotaPayload,
    now_ms: i64,
) -> HubOfficialQuotaSummary {
    let captured_at_ms = if quota.has_snapshot {
        quota
            .stale_age_seconds
            .map(|age| (now_ms - (age.max(0.0) * 1000.0).round() as i64).max(0))
            .unwrap_or(now_ms)
    } else {
        0
    };
    let mut out = HubOfficialQuotaSummary {
        has_snapshot: quota.has_snapshot && !quota.is_stale,
        captured_at_ms,
        plan_tier: quota.plan_tier.clone().unwrap_or_default(),
        ..Default::default()
    };

    for b in &quota.buckets {
        let used_pct = (b.used_fraction.clamp(0.0, 1.0) * 100.0 * 100.0).round() / 100.0;
        let lower = b.bucket_id.to_ascii_lowercase();
        let is_third_party = lower.contains("3p") || lower.contains("claude");
        let reset_at_ms = b
            .remaining_seconds_until_reset
            .filter(|s| s.is_finite() && *s > 0.0)
            .map(|s| now_ms + (s * 1000.0).round() as i64);
        match (is_third_party, b.window_kind) {
            (false, QuotaWindowKind::FiveHour) => {
                out.gemini_5h_used_pct = Some(used_pct);
                out.gemini_5h_reset_at_ms = reset_at_ms;
            }
            (false, QuotaWindowKind::Weekly) => {
                out.gemini_weekly_used_pct = Some(used_pct);
                out.gemini_weekly_reset_at_ms = reset_at_ms;
            }
            (true, QuotaWindowKind::FiveHour) => {
                out.third_party_5h_used_pct = Some(used_pct);
                out.third_party_5h_reset_at_ms = reset_at_ms;
            }
            (true, QuotaWindowKind::Weekly) => {
                out.third_party_weekly_used_pct = Some(used_pct);
                out.third_party_weekly_reset_at_ms = reset_at_ms;
            }
            _ => {}
        }
    }
    out
}

/// Checks whether the local account email matches the connection's `bound_email`.
/// Returns `true` if upload is allowed, or `false` if switched to a non-bound personal account.
pub fn account_matches_bound_email(bound_email: &str, current_email: Option<&str>) -> bool {
    let bound = bound_email.trim().to_ascii_lowercase();
    if bound.is_empty() {
        return true;
    }
    let Some(cur) = current_email.map(|s| s.trim().to_ascii_lowercase()) else {
        // Official snapshot missing -> allow sync only if we have no contradicting email.
        return true;
    };
    if cur.is_empty() {
        return true;
    }
    cur == bound
}

pub fn build_hub_sync_request(
    buckets: &[HubBucketEntry],
    quota: &OfficialQuotaPayload,
    device_id: &str,
    now_ms: i64,
) -> HubSyncRequest {
    let os_arch = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    HubSyncRequest {
        schema_version: 1,
        device_id: device_id.to_string(),
        device_label: os_arch,
        app_version: CURRENT_APP_VERSION.to_string(),
        sent_at_ms: now_ms,
        account_email: quota
            .email
            .as_deref()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase(),
        buckets: buckets.to_vec(),
        official_quota: summarize_official_quota_for_hub(quota, now_ms),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_code_parses_and_validates_urls() {
        let json = r#"{"v":1,"url":"https://my-hub.workers.dev","deployHint":"cloudflare","groupId":"grp_1","groupName":"家庭车队","mode":"shared_pool","memberId":"mem_1","memberName":"Alice","boundEmail":"Alice@Gmail.com","token":"aum_secret123"}"#;
        // Standard base64url encode for test
        let b64 = encode_b64url_for_test(json.as_bytes());
        let code = format!("aum-hub://join?d={b64}");

        let parsed = parse_invite_code(&code).expect("parse invite");
        assert_eq!(parsed.group_name, "家庭车队");
        assert_eq!(parsed.mode, HubPoolMode::SharedPool);
        assert_eq!(parsed.deploy_hint, HubDeployHint::Cloudflare);
        let conn = parsed.into_connection(1_700_000_000_000);
        assert_eq!(conn.bound_email, "alice@gmail.com");

        // Public HTTP rejected, private LAN/localhost HTTP allowed
        assert!(validate_hub_server_url("http://evil.example.com:8787").is_err());
        assert!(validate_hub_server_url("http://127.0.0.1:8787").is_ok());
        assert!(validate_hub_server_url("http://192.168.1.50:8787").is_ok());
        assert!(validate_hub_server_url("https://hub.example.com").is_ok());
    }

    #[test]
    fn email_isolation_blocks_mismatched_personal_account() {
        assert!(account_matches_bound_email("", Some("any@gmail.com")));
        assert!(account_matches_bound_email(
            "family@gmail.com",
            Some("FAMILY@gmail.com")
        ));
        assert!(!account_matches_bound_email(
            "family@gmail.com",
            Some("personal@gmail.com")
        ));
    }

    #[test]
    fn bucket_aggregation_splits_gemini_and_third_party_pools() {
        let now_ms = 1_797_480_000_000;
        let recs = vec![
            TranscriptRecord {
                timestamp_ms: now_ms - 10_000,
                model: "gemini-4-neon".to_string(),
                input_tokens: 100_000,
                cache_read_tokens: 50_000,
                output_tokens: 10_000,
                conversation_id: "c1".to_string(),
                thinking_tokens: Some(2_000),
                ttft_ms: None,
                streaming_ms: None,
            },
            TranscriptRecord {
                timestamp_ms: now_ms - 5_000,
                model: "claude-sonnet-4-6-thinking".to_string(),
                input_tokens: 20_000,
                cache_read_tokens: 0,
                output_tokens: 5_000,
                conversation_id: "c2".to_string(),
                thinking_tokens: None,
                ttft_ms: None,
                streaming_ms: None,
            },
        ];
        let buckets = aggregate_hub_daily_buckets(&recs, now_ms, 30);
        assert_eq!(buckets.len(), 2);
        assert!(buckets.iter().any(|b| b.pool == "gemini" && b.requests == 1));
        assert!(buckets.iter().any(|b| b.pool == "third_party" && b.requests == 1));
    }

    #[test]
    fn family_guard_blocks_only_over_quota_pool_and_bypasses_personal_account() {
        let now_ms = 1_797_480_000_000;
        let conn = HubConnectionConfig {
            id: "hub-1".to_string(),
            server_url: "https://hub.example.com".to_string(),
            deploy_hint: HubDeployHint::Cloudflare,
            group_id: "grp_1".to_string(),
            group_name: "家庭车队".to_string(),
            pool_mode: HubPoolMode::SharedPool,
            member_id: "mem_1".to_string(),
            member_name: "Bob".to_string(),
            bound_email: "bob@gmail.com".to_string(),
            token: "aum_tok".to_string(),
            enabled: true,
            added_at_ms: now_ms,
        };
        let settings = HubSettings {
            mode: HubRunMode::Connected,
            preferred_deploy: HubDeployHint::Cloudflare,
            connections: vec![conn],
        };
        let entry = HubGuardCacheEntry {
            connection_id: "hub-1".to_string(),
            group_name: "家庭车队".to_string(),
            bound_email: "bob@gmail.com".to_string(),
            pool_mode: HubPoolMode::SharedPool,
            policy: HubGuardPolicy {
                policy: "auto_lock".to_string(),
                locked: false,
                block_gemini: true,
                block_third_party: false,
                gemini_share_of_pool_pct: 32.0,
                quota_gemini_pct: 20.0,
                gemini_quota_usage_pct: 160.0,
                ..Default::default()
            },
            updated_at_ms: now_ms,
        };

        // Gemini model blocked with protojson terminate payload
        let gem = evaluate_pre_invocation_guard(
            Some("gemini-4-neon"),
            None,
            Some("bob@gmail.com"),
            &settings,
            &[entry.clone()],
            now_ms,
        );
        assert!(matches!(gem, PreInvocationGuardDecision::Block { .. }));
        let out_json = gem.to_protojson_stdout();
        assert!(out_json.contains("\"terminationBehavior\":\"terminate\""));
        assert!(out_json.contains("Claude / 3P"));

        // Switching to Claude/3P model is allowed independently!
        let tp = evaluate_pre_invocation_guard(
            Some("claude-sonnet-4-6-thinking"),
            None,
            Some("bob@gmail.com"),
            &settings,
            &[entry.clone()],
            now_ms,
        );
        assert_eq!(tp, PreInvocationGuardDecision::Allow);

        // Switching to personal non-family email bypasses guard completely!
        let personal = evaluate_pre_invocation_guard(
            Some("gemini-4-neon"),
            None,
            Some("bob-personal@gmail.com"),
            &settings,
            &[entry],
            now_ms,
        );
        assert_eq!(personal, PreInvocationGuardDecision::Allow);
    }

    #[test]
    fn guard_hook_installer_preserves_existing_hooks_and_uninstalls_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "aum-hooks-test-{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let hooks_path = dir.join(".gemini").join("config").join("hooks.json");
        std::fs::create_dir_all(hooks_path.parent().unwrap()).unwrap();
        std::fs::write(
            &hooks_path,
            r#"{"user-lint":{"PostToolUse":[{"matcher":"*","hooks":[{"command":"echo ok"}]}]}}"#,
        )
        .unwrap();

        let installer = FamilyGuardHookInstaller::new(&dir, PathBuf::from("/usr/bin/aum"));
        assert_eq!(installer.status(), FamilyGuardHookStatus::NotInstalled);
        installer.install().unwrap();
        assert_eq!(installer.status(), FamilyGuardHookStatus::Installed);

        let after_install: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
        assert!(after_install.get("user-lint").is_some());
        assert!(after_install.get(FAMILY_GUARD_HOOK_KEY).is_some());

        installer.uninstall().unwrap();
        assert_eq!(installer.status(), FamilyGuardHookStatus::NotInstalled);
        let after_uninstall: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
        assert!(after_uninstall.get("user-lint").is_some());
        assert!(after_uninstall.get(FAMILY_GUARD_HOOK_KEY).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn encode_b64url_for_test(bytes: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let b0 = chunk[0] as u32;
            let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
            let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
            let triple = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[((triple >> 18) & 63) as usize] as char);
            out.push(TABLE[((triple >> 12) & 63) as usize] as char);
            if chunk.len() > 1 {
                out.push(TABLE[((triple >> 6) & 63) as usize] as char);
            }
            if chunk.len() > 2 {
                out.push(TABLE[(triple & 63) as usize] as char);
            }
        }
        out
    }
}
