use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::fs_safe::{
    VersionedLoadResult, fnv1a64, load_versioned_json, save_private_file_atomic,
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
