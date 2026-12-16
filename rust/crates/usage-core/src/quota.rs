use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::formatting::{format_countdown_seconds, format_relative_age};
use crate::fs_safe::read_regular_file_limited;
use crate::transcript::parse_iso8601_ms;

pub const MAX_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;
pub const FIVE_HOUR_SETTLING_SHARE: f64 = 0.1;
const MIN_VALID_RESET_MS: i64 = 946_684_800_000; // 2000-01-01T00:00:00Z

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuotaWindowKind {
    FiveHour,
    Weekly,
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaBucketItem {
    pub bucket_id: String,
    pub window_kind: QuotaWindowKind,
    pub display_name_zh: String,
    pub display_name_en: String,
    pub used_fraction: f64,
    pub used_percentage_int: u32,
    pub remaining_percentage_int: u32,
    pub safe_line_fraction: Option<f64>,
    pub safe_line_percentage_int: Option<u32>,
    pub is_over_pace: bool,
    pub is_reset_elapsed: bool,
    pub remaining_seconds_until_reset: Option<f64>,
    pub reset_in_zh: String,
    pub reset_in_en: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialQuotaPayload {
    pub has_snapshot: bool,
    pub plan_tier: Option<String>,
    pub email: Option<String>,
    pub is_stale: bool,
    pub stale_age_seconds: Option<f64>,
    pub synced_age_zh: String,
    pub synced_age_en: String,
    pub buckets: Vec<QuotaBucketItem>,
    pub setup_hint_command: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawStatusLineBucket {
    pub remaining_fraction: Option<f64>,
    pub remaining_amount: Option<f64>,
    pub reset_time: Option<String>,
    pub reset_in_seconds: Option<f64>,
    pub disabled: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawStatusLineModel {
    pub id: Option<String>,
    pub display_name: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawStatusLineSnapshot {
    pub conversation_id: Option<String>,
    pub conversation_title: Option<String>,
    pub model: Option<RawStatusLineModel>,
    pub version: Option<String>,
    pub quota: Option<HashMap<String, RawStatusLineBucket>>,
    pub agent_state: Option<String>,
    pub plan_tier: Option<String>,
    pub email: Option<String>,
    #[serde(rename = "_captured_at")]
    pub captured_at: Option<serde_json::Value>,
}

#[derive(Debug, Clone)]
pub struct EvaluatedQuotaContext {
    pub payload: OfficialQuotaPayload,
    pub primary_five_hour_reset_ms: Option<i64>,
    pub primary_weekly_reset_ms: Option<i64>,
    pub primary_weekly_used_fraction: Option<f64>,
    pub primary_weekly_reset_elapsed: bool,
    pub snapshot_conversation_id: Option<String>,
    pub snapshot_conversation_title: Option<String>,
    pub active_model_name: Option<String>,
}

fn clamp01(v: f64) -> f64 {
    if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }
}

pub fn build_setup_hint_command() -> String {
    if cfg!(windows) {
        r"agy --help # 在 %USERPROFILE%\.gemini\antigravity-cli\settings.json 配置 statusLine 导出 usage-monitor-snapshot.json".to_string()
    } else {
        "agy # 在 ~/.gemini/antigravity-cli/settings.json 配置 statusLine 桥接脚本写入 ~/.gemini/antigravity-cli/usage-monitor-snapshot.json".to_string()
    }
}

pub fn classify_window(bucket_id: &str, reset_in_seconds: Option<f64>) -> QuotaWindowKind {
    let lower = bucket_id.to_ascii_lowercase();
    if lower.contains("5h")
        || lower.contains("5-hour")
        || lower.contains("five_hour")
        || lower.contains("five-hour")
        || lower.contains("session")
        || lower.contains("rolling")
    {
        return QuotaWindowKind::FiveHour;
    }
    if lower.contains("week") || lower.contains("7d") || lower.contains("7-day") {
        return QuotaWindowKind::Weekly;
    }
    if let Some(sec) = reset_in_seconds.filter(|s| s.is_finite()) {
        if sec > 0.0 && sec <= 6.0 * 3600.0 {
            return QuotaWindowKind::FiveHour;
        }
        if sec > 24.0 * 3600.0 && sec <= 8.0 * 24.0 * 3600.0 {
            return QuotaWindowKind::Weekly;
        }
    }
    QuotaWindowKind::Other
}

pub fn window_duration_seconds(kind: QuotaWindowKind) -> Option<f64> {
    match kind {
        QuotaWindowKind::FiveHour => Some(5.0 * 3600.0),
        QuotaWindowKind::Weekly => Some(7.0 * 86_400.0),
        QuotaWindowKind::Other => None,
    }
}

pub fn compute_safe_line(
    kind: QuotaWindowKind,
    reset_ms: Option<i64>,
    now_ms: i64,
    is_reset_elapsed: bool,
) -> Option<(f64, bool)> {
    let duration_sec = window_duration_seconds(kind)?;
    if is_reset_elapsed {
        return None;
    }
    let reset_ms = reset_ms?;
    let window_start_ms = reset_ms as f64 - duration_sec * 1000.0;
    let elapsed_sec = (now_ms as f64 - window_start_ms) / 1000.0;
    if elapsed_sec < 0.0 {
        return Some((0.0, kind == QuotaWindowKind::FiveHour));
    }
    match kind {
        QuotaWindowKind::FiveHour => {
            let frac = clamp01(elapsed_sec / duration_sec);
            let settling = elapsed_sec < duration_sec * FIVE_HOUR_SETTLING_SHARE;
            Some((frac, settling))
        }
        QuotaWindowKind::Weekly => {
            let day_index = ((elapsed_sec / 86_400.0).floor() + 1.0).min(7.0);
            Some((clamp01(day_index / 7.0), false))
        }
        QuotaWindowKind::Other => None,
    }
}

pub fn bucket_display_name(bucket_id: &str, kind: QuotaWindowKind, zh: bool) -> String {
    let lower = bucket_id.to_ascii_lowercase();
    let group = if lower.contains("gemini") {
        "Gemini".to_string()
    } else if lower.contains("3p") || lower.contains("third") {
        if zh {
            "第三方模型".to_string()
        } else {
            "3P Models".to_string()
        }
    } else if lower.contains("claude") {
        "Claude".to_string()
    } else if lower.contains("gpt") {
        "GPT".to_string()
    } else {
        bucket_id
            .replace("-5h", "")
            .replace("-5H", "")
            .replace("-weekly", "")
            .replace("-Weekly", "")
            .replace(['-', '_'], " ")
            .split_whitespace()
            .map(|w| {
                let mut chars = w.chars();
                match chars.next() {
                    Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    };

    match kind {
        QuotaWindowKind::FiveHour => {
            if zh {
                format!("5 小时 · {group}")
            } else {
                format!("5h · {group}")
            }
        }
        QuotaWindowKind::Weekly => {
            if zh {
                format!("本周 · {group}")
            } else {
                format!("Weekly · {group}")
            }
        }
        QuotaWindowKind::Other => group,
    }
}

fn resolve_captured_at_ms(raw: &RawStatusLineSnapshot, fallback_mtime_ms: i64) -> i64 {
    if let Some(ref cap) = raw.captured_at {
        if let Some(num) = cap.as_f64().filter(|n| n.is_finite()) {
            return if num > 1e12 {
                num.round() as i64
            } else {
                (num * 1000.0).round() as i64
            };
        }
        if let Some(s) = cap.as_str() {
            if let Some(ms) = parse_iso8601_ms(s) {
                return ms;
            }
        }
    }
    fallback_mtime_ms
}

fn resolve_reset_ms(bucket: &RawStatusLineBucket, captured_at_ms: i64) -> Option<i64> {
    if let Some(ref rt) = bucket.reset_time {
        if let Some(ms) = parse_iso8601_ms(rt) {
            if ms >= MIN_VALID_RESET_MS {
                return Some(ms);
            }
        }
    }
    if let Some(sec) = bucket.reset_in_seconds.filter(|s| s.is_finite() && *s > 0.0) {
        return Some(captured_at_ms + (sec * 1000.0).round() as i64);
    }
    None
}

pub struct QuotaEvaluator {
    pub stale_threshold_seconds: f64,
}

impl Default for QuotaEvaluator {
    fn default() -> Self {
        Self {
            stale_threshold_seconds: 30.0 * 60.0,
        }
    }
}

impl QuotaEvaluator {
    pub fn load_and_evaluate(&self, snapshot_path: &Path, now_ms: i64) -> EvaluatedQuotaContext {
        let Some(read) = read_regular_file_limited(snapshot_path, MAX_SNAPSHOT_BYTES) else {
            return self.empty_context();
        };
        let Ok(raw) = serde_json::from_slice::<RawStatusLineSnapshot>(&read.data) else {
            return self.empty_context();
        };
        self.evaluate(&raw, read.mtime_ms, now_ms)
    }

    pub fn evaluate(
        &self,
        raw: &RawStatusLineSnapshot,
        fallback_mtime_ms: i64,
        now_ms: i64,
    ) -> EvaluatedQuotaContext {
        let captured_at_ms = resolve_captured_at_ms(raw, fallback_mtime_ms);
        let stale_age_seconds = ((now_ms - captured_at_ms) as f64 / 1000.0).max(0.0);
        let is_stale = stale_age_seconds > self.stale_threshold_seconds;

        struct InternalBucket {
            item: QuotaBucketItem,
            reset_ms: Option<i64>,
            is_disabled: bool,
        }

        let mut evaluated = Vec::new();
        if let Some(ref quota) = raw.quota {
            for (bucket_id, raw_bucket) in quota {
                let kind = classify_window(bucket_id, raw_bucket.reset_in_seconds);
                let reset_ms = resolve_reset_ms(raw_bucket, captured_at_ms);

                let (remaining_sec, is_reset_elapsed) = match reset_ms {
                    Some(rms) => {
                        let delta = (rms - now_ms) as f64 / 1000.0;
                        (Some(delta.max(0.0)), delta <= 0.0)
                    }
                    None => (None, false),
                };

                let raw_remaining = clamp01(raw_bucket.remaining_fraction.unwrap_or(1.0));
                let used_fraction = if is_reset_elapsed {
                    0.0
                } else {
                    clamp01(1.0 - raw_remaining)
                };
                let used_pct = (used_fraction * 100.0 + 1e-9).floor() as u32;
                let remaining_pct = 100u32.saturating_sub(used_pct);

                let pace = compute_safe_line(kind, reset_ms, now_ms, is_reset_elapsed);
                let safe_line_fraction = pace.map(|(f, _)| f);
                let safe_line_pct =
                    safe_line_fraction.map(|f| (clamp01(f) * 100.0 + 1e-9).floor() as u32);
                let is_settling = pace.is_some_and(|(_, s)| s);
                let is_over_pace = !is_settling
                    && !is_reset_elapsed
                    && safe_line_pct.is_some_and(|sp| used_pct > sp);

                let reset_in_zh = match remaining_sec {
                    Some(s) => format_countdown_seconds(s.round() as u64, true),
                    None if is_reset_elapsed => "即将重置".to_string(),
                    None => "-".to_string(),
                };
                let reset_in_en = match remaining_sec {
                    Some(s) => format_countdown_seconds(s.round() as u64, false),
                    None if is_reset_elapsed => "resetting".to_string(),
                    None => "-".to_string(),
                };

                evaluated.push(InternalBucket {
                    item: QuotaBucketItem {
                        bucket_id: bucket_id.clone(),
                        window_kind: kind,
                        display_name_zh: bucket_display_name(bucket_id, kind, true),
                        display_name_en: bucket_display_name(bucket_id, kind, false),
                        used_fraction,
                        used_percentage_int: used_pct,
                        remaining_percentage_int: remaining_pct,
                        safe_line_fraction,
                        safe_line_percentage_int: safe_line_pct,
                        is_over_pace,
                        is_reset_elapsed,
                        remaining_seconds_until_reset: remaining_sec,
                        reset_in_zh,
                        reset_in_en,
                    },
                    reset_ms,
                    is_disabled: raw_bucket.disabled.unwrap_or(false),
                });
            }
        }

        let kind_rank = |k: QuotaWindowKind| match k {
            QuotaWindowKind::FiveHour => 0u8,
            QuotaWindowKind::Weekly => 1u8,
            QuotaWindowKind::Other => 2u8,
        };

        evaluated.sort_by(|a, b| {
            kind_rank(a.item.window_kind)
                .cmp(&kind_rank(b.item.window_kind))
                .then_with(|| {
                    let ag = a.item.bucket_id.to_ascii_lowercase().contains("gemini");
                    let bg = b.item.bucket_id.to_ascii_lowercase().contains("gemini");
                    bg.cmp(&ag)
                })
                .then_with(|| a.item.bucket_id.cmp(&b.item.bucket_id))
        });

        let primary_5h = evaluated
            .iter()
            .find(|b| b.item.window_kind == QuotaWindowKind::FiveHour && !b.is_disabled)
            .or_else(|| {
                evaluated
                    .iter()
                    .find(|b| b.item.window_kind == QuotaWindowKind::FiveHour)
            });
        let primary_weekly = evaluated
            .iter()
            .find(|b| b.item.window_kind == QuotaWindowKind::Weekly && !b.is_disabled)
            .or_else(|| {
                evaluated
                    .iter()
                    .find(|b| b.item.window_kind == QuotaWindowKind::Weekly)
            });

        let primary_five_hour_reset_ms = primary_5h.and_then(|b| b.reset_ms);
        let primary_weekly_reset_ms = primary_weekly.and_then(|b| b.reset_ms);
        let primary_weekly_used_fraction = primary_weekly.map(|b| b.item.used_fraction);
        let primary_weekly_reset_elapsed =
            primary_weekly.is_some_and(|b| b.item.is_reset_elapsed);

        let clean_opt = |s: &Option<String>| {
            s.as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToString::to_string)
        };

        EvaluatedQuotaContext {
            payload: OfficialQuotaPayload {
                has_snapshot: true,
                plan_tier: clean_opt(&raw.plan_tier),
                email: clean_opt(&raw.email),
                is_stale,
                stale_age_seconds: Some(stale_age_seconds),
                synced_age_zh: format_relative_age(stale_age_seconds, true),
                synced_age_en: format_relative_age(stale_age_seconds, false),
                buckets: evaluated.into_iter().map(|b| b.item).collect(),
                setup_hint_command: build_setup_hint_command(),
            },
            primary_five_hour_reset_ms,
            primary_weekly_reset_ms,
            primary_weekly_used_fraction,
            primary_weekly_reset_elapsed,
            snapshot_conversation_id: clean_opt(&raw.conversation_id),
            snapshot_conversation_title: clean_opt(&raw.conversation_title),
            active_model_name: raw
                .model
                .as_ref()
                .and_then(|m| clean_opt(&m.display_name).or_else(|| clean_opt(&m.id))),
        }
    }

    pub fn empty_context(&self) -> EvaluatedQuotaContext {
        EvaluatedQuotaContext {
            payload: OfficialQuotaPayload {
                has_snapshot: false,
                plan_tier: None,
                email: None,
                is_stale: true,
                stale_age_seconds: None,
                synced_age_zh: "未同步".to_string(),
                synced_age_en: "Not synced".to_string(),
                buckets: Vec::new(),
                setup_hint_command: build_setup_hint_command(),
            },
            primary_five_hour_reset_ms: None,
            primary_weekly_reset_ms: None,
            primary_weekly_used_fraction: None,
            primary_weekly_reset_elapsed: false,
            snapshot_conversation_id: None,
            snapshot_conversation_title: None,
            active_model_name: None,
        }
    }
}
