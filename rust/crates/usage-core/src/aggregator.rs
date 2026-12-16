use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::formatting::{format_day_key, format_month_day, format_period_date_time};
use crate::paths::SessionSource;
use crate::pricing::{
    cache_savings_usd, cost_usd, display_name, effective_rates, is_gemini_quota_family,
    known_model_enums, normalize_pricing_key, price_for,
};
use crate::routing_anomaly::{
    AnalyzeSessionRoutingParams, DashboardRoutingSessionInput, DashboardRoutingSummary,
    ModelBaselineIndex, SessionRoutingAnalysis, SessionRoutingHealth, analyze_session_routing,
    apply_session_routing_read_keys, build_model_baseline_index, summarize_dashboard_routing,
};
use crate::running_agents::ConversationMeta;
use crate::session_details::{
    SessionContextSummary, SessionPeakRequestSummary, build_session_request_items,
};
use crate::telemetry::{TranscriptRecord, TurnTelemetryEvidence};
use crate::topology::CollaborationMode;
use crate::transcript::TurnSwitchSignal;

const MAX_SESSION_SPEED_SAMPLES: usize = 120;
const WEEK_MS: i64 = 7 * 86_400 * 1000;
const DESKTOP_RECENT_PREFERENCE_MS: i64 = 2 * 3600 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PeriodKey {
    #[serde(rename = "5h")]
    FiveHour,
    #[serde(rename = "today")]
    Today,
    #[serde(rename = "week")]
    Week,
    #[serde(rename = "month")]
    Month,
    #[serde(rename = "all")]
    All,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeriodSummary {
    pub key: PeriodKey,
    pub label_zh: String,
    pub label_en: String,
    pub period_range_zh: String,
    pub period_range_en: String,
    pub elapsed_days: u32,
    pub total_days: u32,
    pub estimated_cost_usd: f64,
    pub projected_cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projected_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projected_remaining_cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projection_is_run_rate: Option<bool>,
    pub cache_savings_usd: f64,
    pub uncached_input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_share: Option<f64>,
    pub total_tokens: u64,
    pub cache_hit_rate: f64,
    pub request_count: usize,
    pub has_unpriced_models: bool,
    pub unpriced_models: Vec<String>,
    pub gemini_cost_usd: f64,
    pub gemini_uncached_input_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSourceShare {
    pub mode: CollaborationMode,
    pub share: f64,
    pub cost_usd: f64,
    pub total_tokens: u64,
    pub request_count: usize,
    pub conversation_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelBreakdownItem {
    pub model_id: String,
    pub display_name: String,
    pub cost_usd: f64,
    pub share: f64,
    pub total_tokens: u64,
    pub uncached_input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_share: Option<f64>,
    pub cache_savings_usd: f64,
    pub cache_hit_rate: f64,
    pub request_count: usize,
    pub is_unpriced: bool,
    pub source_breakdown: Vec<ModelSourceShare>,
    pub has_non_solo_sources: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollaborationModeSummary {
    pub mode: CollaborationMode,
    pub cost_usd: f64,
    pub share: f64,
    pub total_tokens: u64,
    pub request_count: usize,
    pub conversation_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyTrendPoint {
    pub day_key: String,
    pub cost_usd: f64,
    pub total_tokens: u64,
    pub request_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputSpeedSample {
    pub id: usize,
    pub timestamp_ms: i64,
    pub tokens_per_sec: f64,
    pub output_tokens: u64,
    pub model_display_name: String,
    pub is_exact: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionOutputSpeed {
    pub recent_5m_tok_per_sec: Option<f64>,
    pub session_tok_per_sec: Option<f64>,
    pub display_tok_per_sec: Option<f64>,
    pub reply_count: usize,
    pub latest_model_name: String,
    pub samples: Vec<OutputSpeedSample>,
    pub is_recently_active: bool,
    pub last_response_age_seconds: f64,
    pub is_exact: bool,
    pub average_ttft_ms: Option<f64>,
    pub exact_sample_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionChildItem {
    pub conversation_id: String,
    pub short_id: String,
    pub title: String,
    pub agent_name: String,
    pub mode: CollaborationMode,
    pub primary_model: String,
    pub display_model: String,
    pub estimated_cost_usd: f64,
    pub uncached_input_cost_usd: f64,
    pub output_cost_usd: f64,
    pub cache_read_cost_usd: f64,
    pub cache_savings_usd: f64,
    pub uncached_input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_share: Option<f64>,
    pub cache_hit_rate: f64,
    pub total_tokens: u64,
    pub turn_count: usize,
    pub last_updated_at: String,
    pub is_running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_speed: Option<SessionOutputSpeed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_summary: Option<SessionContextSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_request: Option<SessionPeakRequestSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_health: Option<SessionRoutingHealth>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionUsageItem {
    pub conversation_id: String,
    pub short_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SessionSource>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    pub primary_model: String,
    pub display_model: String,
    pub estimated_cost_usd: f64,
    pub uncached_input_cost_usd: f64,
    pub output_cost_usd: f64,
    pub cache_read_cost_usd: f64,
    pub cache_savings_usd: f64,
    pub uncached_input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_share: Option<f64>,
    pub total_tokens: u64,
    pub cache_hit_rate: f64,
    pub turn_count: usize,
    pub last_updated_at: String,
    pub is_running: bool,
    pub subagent_count: usize,
    pub collaboration_mode: CollaborationMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_conversation_id: Option<String>,
    pub root_conversation_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_sessions: Option<Vec<SessionChildItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtree_estimated_cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtree_total_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtree_turn_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtree_last_updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dominant_child_mode: Option<CollaborationMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_primary_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_primary_display_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_model_drift: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_speed: Option<SessionOutputSpeed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_summary: Option<SessionContextSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peak_request: Option<SessionPeakRequestSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_health: Option<SessionRoutingHealth>,
}

pub struct AggregationInput<'a> {
    pub records: &'a [TranscriptRecord],
    pub now_ms: i64,
    pub official_five_hour_reset_ms: Option<i64>,
    pub official_weekly_reset_ms: Option<i64>,
    pub official_weekly_used_fraction: Option<f64>,
    pub official_quota_is_stale: bool,
    pub official_weekly_reset_elapsed: bool,
    pub billing_day: i32,
    pub saved_full_week_cost_usd: Option<f64>,
    pub saved_full_week_tokens: Option<u64>,
    pub conversations_by_id: &'a HashMap<String, ConversationMeta>,
    pub sources_by_conversation_id: &'a HashMap<String, SessionSource>,
    pub source_labels_by_conversation_id: &'a HashMap<String, String>,
    pub snapshot_conversation_id: Option<&'a str>,
    pub snapshot_conversation_title: Option<&'a str>,
    pub session_limit: usize,
    pub focus_conversation_id: Option<&'a str>,
    pub evidence_by_conversation_id: Option<&'a HashMap<String, HashMap<String, TurnTelemetryEvidence>>>,
    pub switch_signals_by_conversation_id: Option<&'a HashMap<String, HashMap<String, TurnSwitchSignal>>>,
    pub evidence_revision: u64,
    pub calibration_excluded_conversation_ids: Option<&'a HashSet<String>>,
    pub routing_read_event_keys: Option<&'a HashSet<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AggregationResult {
    pub periods: HashMap<PeriodKey, PeriodSummary>,
    pub models_by_period: HashMap<PeriodKey, Vec<ModelBreakdownItem>>,
    pub collaboration_by_period: HashMap<PeriodKey, Vec<CollaborationModeSummary>>,
    pub daily_trend: Vec<DailyTrendPoint>,
    pub sessions: Vec<SessionUsageItem>,
    pub active_session: Option<SessionUsageItem>,
    pub active_session_explicit: bool,
    pub routing_summary: DashboardRoutingSummary,
    pub baseline_revision: String,
}

fn local_dt_from_ms(ms: i64) -> DateTime<Local> {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .with_timezone(&Local)
}

fn format_iso_utc(ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn local_naive_to_ms(naive: NaiveDateTime) -> i64 {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .or_else(|| Local.from_local_datetime(&naive).latest())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or_else(|| naive.and_utc().timestamp_millis())
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(30)
}

fn resolve_billing_month_bounds(
    now_local: &DateTime<Local>,
    billing_day: i32,
    clock_reference_ms: Option<i64>,
) -> Option<(i64, i64)> {
    if !(1..=31).contains(&billing_day) {
        return None;
    }
    let bday = billing_day as u32;
    let year = now_local.year();
    let month = now_local.month();

    let (hour, minute, second) = clock_reference_ms
        .map(|ms| {
            let dt = local_dt_from_ms(ms);
            (dt.hour(), dt.minute(), dt.second())
        })
        .unwrap_or((0, 0, 0));

    let clamped_anchor = |y: i32, m: u32| -> i64 {
        let max_d = days_in_month(y, m);
        let d = bday.min(max_d);
        let date = NaiveDate::from_ymd_opt(y, m, d).unwrap_or_else(|| now_local.date_naive());
        let time = NaiveTime::from_hms_opt(hour, minute, second).unwrap_or_default();
        local_naive_to_ms(NaiveDateTime::new(date, time))
    };

    let this_anchor = clamped_anchor(year, month);
    if now_local.timestamp_millis() >= this_anchor {
        let (ny, nm) = if month == 12 {
            (year + 1, 1)
        } else {
            (year, month + 1)
        };
        let next_anchor = clamped_anchor(ny, nm);
        Some((this_anchor, next_anchor - 1000))
    } else {
        let (py, pm) = if month == 1 {
            (year - 1, 12)
        } else {
            (year, month - 1)
        };
        let prev_anchor = clamped_anchor(py, pm);
        Some((prev_anchor, this_anchor - 1000))
    }
}

struct ElapsedDaysInfo {
    elapsed_days: u32,
    total_days: u32,
    elapsed_days_exact: f64,
}

fn compute_elapsed_and_total_days(
    start_ms: i64,
    end_ms: i64,
    now_ms: i64,
    fallback_days: u32,
) -> ElapsedDaysInfo {
    let total_sec = (((end_ms - start_ms) as f64) / 1000.0 + 1.0).max(86_400.0);
    let rounded_days = (total_sec / 86_400.0).round() as i64;
    let total_days = if rounded_days >= 1 {
        rounded_days as u32
    } else {
        fallback_days.max(1)
    };
    let elapsed_ms = (now_ms - start_ms).max(0) as f64;
    let elapsed_sec = elapsed_ms / 1000.0;
    let elapsed_days = ((elapsed_sec / 86_400.0).floor() as u32 + 1).clamp(1, total_days);
    let elapsed_days_exact = (elapsed_ms / 86_400_000.0).clamp(0.0, total_days as f64);
    ElapsedDaysInfo {
        elapsed_days,
        total_days,
        elapsed_days_exact,
    }
}

struct ProjectionResult {
    cost_usd: f64,
    tokens: Option<f64>,
    remaining_cost_usd: f64,
    is_run_rate: bool,
}

fn summarize_records<F>(
    key: PeriodKey,
    records: &[&TranscriptRecord],
    label_zh: String,
    label_en: String,
    period_range_zh: String,
    period_range_en: String,
    elapsed_days: u32,
    total_days: u32,
    compute_projection: Option<F>,
) -> PeriodSummary
where
    F: FnOnce(f64, u64, f64) -> Option<ProjectionResult>,
{
    let mut uncached = 0u64;
    let mut cache_read = 0u64;
    let mut output = 0u64;
    let mut thinking = 0u64;
    let mut cost = 0.0f64;
    let mut savings = 0.0f64;
    let mut gemini_cost = 0.0f64;
    let mut gemini_uncached = 0u64;
    let mut unpriced = HashSet::<String>::new();

    for rec in records {
        uncached = uncached.saturating_add(rec.input_tokens);
        cache_read = cache_read.saturating_add(rec.cache_read_tokens);
        output = output.saturating_add(rec.output_tokens);
        if let Some(k) = rec.thinking_tokens.filter(|&v| v > 0) {
            thinking = thinking.saturating_add(k);
        }
        let is_gemini = is_gemini_quota_family(&rec.model);
        if is_gemini {
            gemini_uncached = gemini_uncached.saturating_add(rec.input_tokens);
        }
        if let Some(price) = price_for(&rec.model, rec.timestamp_ms) {
            let rec_cost = cost_usd(&price, rec.input_tokens, rec.cache_read_tokens, rec.output_tokens);
            cost += rec_cost;
            if is_gemini {
                gemini_cost += rec_cost;
            }
            savings += cache_savings_usd(&price, rec.cache_read_tokens, rec.input_tokens);
        } else {
            unpriced.insert(rec.model.clone());
        }
    }

    let total_input = uncached.saturating_add(cache_read);
    let total_tokens = total_input.saturating_add(output);
    let cache_hit_rate = if total_input > 0 {
        cache_read as f64 / total_input as f64
    } else {
        0.0
    };

    let proj = compute_projection.and_then(|f| f(cost, total_tokens, gemini_cost));
    let projected_cost_usd = proj
        .as_ref()
        .map(|p| p.cost_usd)
        .filter(|&v| v.is_finite() && v > 0.0);
    let projected_tokens = if projected_cost_usd.is_some() {
        proj.as_ref()
            .and_then(|p| p.tokens)
            .filter(|&v| v.is_finite() && v > 0.0)
            .map(|v| v.round() as u64)
    } else {
        None
    };
    let projected_remaining_cost_usd = if projected_cost_usd.is_some() {
        proj.as_ref()
            .map(|p| p.remaining_cost_usd)
            .filter(|v| v.is_finite())
            .map(|v| v.max(0.0))
    } else {
        None
    };
    let projection_is_run_rate = if projected_cost_usd.is_some() {
        proj.as_ref().map(|p| p.is_run_rate)
    } else {
        None
    };

    let mut unpriced_models: Vec<String> = unpriced.into_iter().collect();
    unpriced_models.sort();

    PeriodSummary {
        key,
        label_zh,
        label_en,
        period_range_zh,
        period_range_en,
        elapsed_days,
        total_days,
        estimated_cost_usd: cost,
        projected_cost_usd,
        projected_tokens,
        projected_remaining_cost_usd,
        projection_is_run_rate,
        cache_savings_usd: savings,
        uncached_input_tokens: uncached,
        cache_read_tokens: cache_read,
        output_tokens: output,
        thinking_tokens: if thinking > 0 { Some(thinking) } else { None },
        thinking_share: if thinking > 0 {
            Some(if output > 0 {
                (thinking as f64 / output as f64).min(1.0)
            } else {
                0.0
            })
        } else {
            None
        },
        total_tokens,
        cache_hit_rate,
        request_count: records.len(),
        has_unpriced_models: !unpriced_models.is_empty(),
        unpriced_models,
        gemini_cost_usd: gemini_cost,
        gemini_uncached_input_tokens: gemini_uncached,
    }
}

fn summarize_by_model(
    records: &[&TranscriptRecord],
    conversations_by_id: &HashMap<String, ConversationMeta>,
) -> Vec<ModelBreakdownItem> {
    #[derive(Default)]
    struct ModeBucket {
        tokens: u64,
        count: usize,
        cost_usd: f64,
        conversation_ids: HashSet<String>,
    }

    #[derive(Default)]
    struct Acc {
        uncached: u64,
        cache_read: u64,
        output: u64,
        thinking: u64,
        count: usize,
        cost_usd: f64,
        savings_usd: f64,
        any_priced: bool,
        by_mode: HashMap<CollaborationMode, ModeBucket>,
    }

    let mut grouped: HashMap<String, Acc> = HashMap::new();
    for rec in records {
        let acc = grouped.entry(rec.model.clone()).or_default();
        acc.uncached = acc.uncached.saturating_add(rec.input_tokens);
        acc.cache_read = acc.cache_read.saturating_add(rec.cache_read_tokens);
        acc.output = acc.output.saturating_add(rec.output_tokens);
        if let Some(k) = rec.thinking_tokens.filter(|&v| v > 0) {
            acc.thinking = acc.thinking.saturating_add(k);
        }
        acc.count += 1;

        let mode = conversations_by_id
            .get(&rec.conversation_id)
            .map(|m| m.collaboration_mode)
            .unwrap_or(CollaborationMode::Solo);
        let mb = acc.by_mode.entry(mode).or_default();
        mb.tokens = mb
            .tokens
            .saturating_add(rec.input_tokens)
            .saturating_add(rec.cache_read_tokens)
            .saturating_add(rec.output_tokens);
        mb.count += 1;
        mb.conversation_ids.insert(rec.conversation_id.clone());

        if let Some(price) = price_for(&rec.model, rec.timestamp_ms) {
            let rec_cost = cost_usd(&price, rec.input_tokens, rec.cache_read_tokens, rec.output_tokens);
            acc.any_priced = true;
            acc.cost_usd += rec_cost;
            acc.savings_usd += cache_savings_usd(&price, rec.cache_read_tokens, rec.input_tokens);
            mb.cost_usd += rec_cost;
        }
    }

    let mut rows: Vec<ModelBreakdownItem> = grouped
        .into_iter()
        .map(|(model_id, acc)| {
            let total_input = acc.uncached.saturating_add(acc.cache_read);
            let total_tokens = total_input.saturating_add(acc.output);
            let use_mode_cost = acc.any_priced && acc.cost_usd > 1e-9;
            let mode_weight_denom = if use_mode_cost {
                acc.cost_usd
            } else {
                total_tokens.max(1) as f64
            };

            let mut source_breakdown: Vec<ModelSourceShare> = acc
                .by_mode
                .into_iter()
                .map(|(mode, b)| {
                    let w = if use_mode_cost {
                        b.cost_usd
                    } else {
                        b.tokens as f64
                    };
                    ModelSourceShare {
                        mode,
                        share: (w / mode_weight_denom).clamp(0.0, 1.0),
                        cost_usd: if acc.any_priced { b.cost_usd } else { 0.0 },
                        total_tokens: b.tokens,
                        request_count: b.count,
                        conversation_count: b.conversation_ids.len(),
                    }
                })
                .collect();

            source_breakdown.sort_by(|a, b| {
                if (a.share - b.share).abs() > 1e-6 {
                    b.share.total_cmp(&a.share)
                } else if a.total_tokens != b.total_tokens {
                    b.total_tokens.cmp(&a.total_tokens)
                } else {
                    a.mode.as_str().cmp(b.mode.as_str())
                }
            });

            let has_non_solo_sources = source_breakdown
                .iter()
                .any(|s| s.mode != CollaborationMode::Solo);

            ModelBreakdownItem {
                display_name: display_name(&model_id),
                model_id,
                cost_usd: if acc.any_priced { acc.cost_usd } else { 0.0 },
                share: 0.0,
                total_tokens,
                uncached_input_tokens: acc.uncached,
                cache_read_tokens: acc.cache_read,
                output_tokens: acc.output,
                thinking_tokens: if acc.thinking > 0 { Some(acc.thinking) } else { None },
                thinking_share: if acc.thinking > 0 {
                    Some(if acc.output > 0 {
                        (acc.thinking as f64 / acc.output as f64).min(1.0)
                    } else {
                        0.0
                    })
                } else {
                    None
                },
                cache_savings_usd: if acc.any_priced { acc.savings_usd } else { 0.0 },
                cache_hit_rate: if total_input > 0 {
                    acc.cache_read as f64 / total_input as f64
                } else {
                    0.0
                },
                request_count: acc.count,
                is_unpriced: !acc.any_priced,
                source_breakdown,
                has_non_solo_sources,
            }
        })
        .collect();

    rows.sort_by(|a, b| {
        let ca = if a.is_unpriced { -1.0 } else { a.cost_usd };
        let cb = if b.is_unpriced { -1.0 } else { b.cost_usd };
        if (ca - cb).abs() > 1e-9 {
            cb.total_cmp(&ca)
        } else if a.total_tokens != b.total_tokens {
            b.total_tokens.cmp(&a.total_tokens)
        } else {
            a.model_id.cmp(&b.model_id)
        }
    });

    let total_cost: f64 = rows.iter().map(|r| r.cost_usd).sum();
    let total_tok: u64 = rows.iter().map(|r| r.total_tokens).sum();
    let use_cost_weight = total_cost > 1e-9;

    for r in &mut rows {
        r.share = if use_cost_weight {
            r.cost_usd / total_cost
        } else if total_tok > 0 {
            r.total_tokens as f64 / total_tok as f64
        } else {
            0.0
        };
    }

    rows
}

fn summarize_by_collaboration(
    records: &[&TranscriptRecord],
    conversations_by_id: &HashMap<String, ConversationMeta>,
) -> Vec<CollaborationModeSummary> {
    #[derive(Default)]
    struct Bucket {
        cost_usd: f64,
        total_tokens: u64,
        request_count: usize,
        conversation_ids: HashSet<String>,
    }

    let mut by_mode: HashMap<CollaborationMode, Bucket> = HashMap::new();
    for rec in records {
        let mode = conversations_by_id
            .get(&rec.conversation_id)
            .map(|m| m.collaboration_mode)
            .unwrap_or(CollaborationMode::Solo);
        let b = by_mode.entry(mode).or_default();
        b.total_tokens = b
            .total_tokens
            .saturating_add(rec.input_tokens)
            .saturating_add(rec.cache_read_tokens)
            .saturating_add(rec.output_tokens);
        b.request_count += 1;
        b.conversation_ids.insert(rec.conversation_id.clone());
        if let Some(price) = price_for(&rec.model, rec.timestamp_ms) {
            b.cost_usd += cost_usd(&price, rec.input_tokens, rec.cache_read_tokens, rec.output_tokens);
        }
    }

    let total_cost: f64 = by_mode.values().map(|b| b.cost_usd).sum();
    let total_tok: u64 = by_mode.values().map(|b| b.total_tokens).sum();
    let use_cost = total_cost > 1e-9;

    let mut out: Vec<CollaborationModeSummary> = by_mode
        .into_iter()
        .map(|(mode, b)| CollaborationModeSummary {
            mode,
            cost_usd: b.cost_usd,
            share: if use_cost {
                b.cost_usd / total_cost
            } else if total_tok > 0 {
                b.total_tokens as f64 / total_tok as f64
            } else {
                0.0
            },
            total_tokens: b.total_tokens,
            request_count: b.request_count,
            conversation_count: b.conversation_ids.len(),
        })
        .collect();

    out.sort_by(|a, b| {
        if (a.share - b.share).abs() > 1e-6 {
            b.share.total_cmp(&a.share)
        } else if a.total_tokens != b.total_tokens {
            b.total_tokens.cmp(&a.total_tokens)
        } else {
            a.mode.as_str().cmp(b.mode.as_str())
        }
    });
    out
}

fn build_daily_trend(
    records: &[TranscriptRecord],
    now_local: &DateTime<Local>,
    now_ms: i64,
    days: usize,
) -> Vec<DailyTrendPoint> {
    let today_date = now_local.date_naive();
    let mut day_dates = Vec::with_capacity(days);
    for back in (0..days).rev() {
        if let Some(d) = today_date.checked_sub_days(chrono::Days::new(back as u64)) {
            day_dates.push(d);
        }
    }
    if day_dates.is_empty() {
        return Vec::new();
    }
    let earliest_ms = local_naive_to_ms(NaiveDateTime::new(day_dates[0], NaiveTime::MIN));

    #[derive(Default)]
    struct DayAcc {
        cost_usd: f64,
        total_tokens: u64,
        request_count: usize,
    }

    let mut buckets: HashMap<String, DayAcc> = HashMap::new();
    for rec in records {
        if rec.timestamp_ms < earliest_ms || rec.timestamp_ms > now_ms {
            continue;
        }
        let dt = local_dt_from_ms(rec.timestamp_ms);
        let key = format_day_key(&dt);
        let b = buckets.entry(key).or_default();
        b.total_tokens = b
            .total_tokens
            .saturating_add(rec.input_tokens)
            .saturating_add(rec.cache_read_tokens)
            .saturating_add(rec.output_tokens);
        b.request_count += 1;
        if let Some(price) = price_for(&rec.model, rec.timestamp_ms) {
            b.cost_usd += cost_usd(&price, rec.input_tokens, rec.cache_read_tokens, rec.output_tokens);
        }
    }

    day_dates
        .into_iter()
        .map(|d| {
            let day_key = format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day());
            let b = buckets.get(&day_key);
            DailyTrendPoint {
                day_key,
                cost_usd: b.map_or(0.0, |v| v.cost_usd),
                total_tokens: b.map_or(0, |v| v.total_tokens),
                request_count: b.map_or(0, |v| v.request_count),
            }
        })
        .collect()
}

fn median_sorted(sorted: &[f64]) -> f64 {
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) * 0.5
    }
}

pub fn estimate_session_output_speed(
    records: &[TranscriptRecord],
    now_ms: i64,
) -> Option<SessionOutputSpeed> {
    let mut sorted: Vec<&TranscriptRecord> = records
        .iter()
        .filter(|rec| rec.timestamp_ms <= now_ms && rec.output_tokens > 0)
        .collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by_key(|r| r.timestamp_ms);

    let latest = sorted.last().copied().unwrap();
    let last_response_age_seconds = ((now_ms - latest.timestamp_ms) as f64 / 1000.0).max(0.0);
    let is_recently_active = last_response_age_seconds <= 60.0;
    let five_minutes_ago_ms = now_ms - 300_000;
    let latest_model_name = display_name(&latest.model);

    let exact_records: Vec<&TranscriptRecord> = sorted
        .iter()
        .copied()
        .filter(|rec| {
            rec.streaming_ms.is_some_and(|ms| {
                ms > 0 && {
                    let rate = (rec.output_tokens as f64 * 1000.0) / ms as f64;
                    rate.is_finite() && rate > 0.0
                }
            })
        })
        .collect();

    let meets_exact_threshold = exact_records.len() >= 3
        || (!exact_records.is_empty() && exact_records.len() * 2 >= sorted.len());

    if meets_exact_threshold {
        let mut total_tokens_all = 0.0f64;
        let mut total_ms_all = 0.0f64;
        let mut total_tokens_5m = 0.0f64;
        let mut total_ms_5m = 0.0f64;
        let mut ttft_sum = 0.0f64;
        let mut ttft_count = 0usize;

        for rec in &exact_records {
            let ms = rec.streaming_ms.unwrap() as f64;
            total_tokens_all += rec.output_tokens as f64;
            total_ms_all += ms;
            if rec.timestamp_ms >= five_minutes_ago_ms {
                total_tokens_5m += rec.output_tokens as f64;
                total_ms_5m += ms;
            }
            if let Some(ttft) = rec.ttft_ms {
                ttft_sum += ttft as f64;
                ttft_count += 1;
            }
        }

        let start = exact_records.len().saturating_sub(MAX_SESSION_SPEED_SAMPLES);
        let samples: Vec<OutputSpeedSample> = exact_records[start..]
            .iter()
            .enumerate()
            .map(|(idx, rec)| {
                let ms = rec.streaming_ms.unwrap() as f64;
                let rate = (rec.output_tokens as f64 * 1000.0) / ms;
                OutputSpeedSample {
                    id: idx,
                    timestamp_ms: rec.timestamp_ms,
                    tokens_per_sec: (rate * 10.0).round() / 10.0,
                    output_tokens: rec.output_tokens,
                    model_display_name: display_name(&rec.model),
                    is_exact: true,
                    ttft_ms: rec.ttft_ms,
                }
            })
            .collect();

        let recent_5m_tok_per_sec = if total_ms_5m > 0.0 {
            Some((total_tokens_5m * 1000.0) / total_ms_5m)
        } else {
            None
        };
        let session_tok_per_sec = if total_ms_all > 0.0 {
            Some((total_tokens_all * 1000.0) / total_ms_all)
        } else {
            None
        };
        let display_tok_per_sec = recent_5m_tok_per_sec.or(session_tok_per_sec);
        let average_ttft_ms = if ttft_count > 0 {
            Some(ttft_sum / ttft_count as f64)
        } else {
            None
        };

        return Some(SessionOutputSpeed {
            recent_5m_tok_per_sec,
            session_tok_per_sec,
            display_tok_per_sec,
            reply_count: exact_records.len(),
            latest_model_name,
            samples,
            is_recently_active,
            last_response_age_seconds,
            is_exact: true,
            average_ttft_ms,
            exact_sample_count: exact_records.len(),
        });
    }

    struct RawSpeedSample {
        timestamp_ms: i64,
        rate: f64,
        output_tokens: u64,
        model_key: String,
        model_display_name: String,
    }

    let mut raw_samples = Vec::new();
    for (i, rec) in sorted.iter().enumerate() {
        let dt = if i > 0 {
            (rec.timestamp_ms - sorted[i - 1].timestamp_ms) as f64 / 1000.0
        } else {
            (rec.output_tokens as f64 / 45.0).max(3.0)
        };
        if !(2.0..=90.0).contains(&dt) {
            continue;
        }
        let rate = rec.output_tokens as f64 / dt;
        if !rate.is_finite() || !(1.0..=400.0).contains(&rate) {
            continue;
        }
        raw_samples.push(RawSpeedSample {
            timestamp_ms: rec.timestamp_ms,
            rate,
            output_tokens: rec.output_tokens,
            model_key: normalize_pricing_key(&rec.model),
            model_display_name: display_name(&rec.model),
        });
    }

    if raw_samples.is_empty() {
        return None;
    }

    let mut by_model: HashMap<String, Vec<f64>> = HashMap::new();
    for item in &raw_samples {
        by_model
            .entry(item.model_key.clone())
            .or_default()
            .push(item.rate);
    }

    let mut model_upper_bound: HashMap<String, f64> = HashMap::new();
    for (model_key, mut rates) in by_model {
        if rates.len() < 5 {
            continue;
        }
        rates.sort_by(|a, b| a.total_cmp(b));
        let med = median_sorted(&rates);
        let mut deviations: Vec<f64> = rates.iter().map(|r| (r - med).abs()).collect();
        deviations.sort_by(|a, b| a.total_cmp(b));
        let mad = median_sorted(&deviations);
        model_upper_bound.insert(model_key, (8.0 * med).max(med + 12.0 * mad));
    }

    let kept: Vec<RawSpeedSample> = raw_samples
        .into_iter()
        .filter(|item| {
            model_upper_bound
                .get(&item.model_key)
                .is_none_or(|&bound| item.rate <= bound)
        })
        .collect();

    if kept.is_empty() {
        return None;
    }

    let mut sum_all = 0.0;
    let mut sum_5m = 0.0;
    let mut count_5m = 0usize;
    for item in &kept {
        sum_all += item.rate;
        if item.timestamp_ms >= five_minutes_ago_ms {
            sum_5m += item.rate;
            count_5m += 1;
        }
    }

    let recent_5m_tok_per_sec = if count_5m > 0 {
        Some(sum_5m / count_5m as f64)
    } else {
        None
    };
    let session_tok_per_sec = Some(sum_all / kept.len() as f64);
    let display_tok_per_sec = recent_5m_tok_per_sec.or(session_tok_per_sec);

    let start = kept.len().saturating_sub(MAX_SESSION_SPEED_SAMPLES);
    let samples: Vec<OutputSpeedSample> = kept[start..]
        .iter()
        .enumerate()
        .map(|(idx, item)| OutputSpeedSample {
            id: idx,
            timestamp_ms: item.timestamp_ms,
            tokens_per_sec: (item.rate * 10.0).round() / 10.0,
            output_tokens: item.output_tokens,
            model_display_name: item.model_display_name.clone(),
            is_exact: false,
            ttft_ms: None,
        })
        .collect();

    Some(SessionOutputSpeed {
        recent_5m_tok_per_sec,
        session_tok_per_sec,
        display_tok_per_sec,
        reply_count: kept.len(),
        latest_model_name,
        samples,
        is_recently_active,
        last_response_age_seconds,
        is_exact: false,
        average_ttft_ms: None,
        exact_sample_count: 0,
    })
}

fn build_sessions(
    input: &AggregationInput<'_>,
    baseline_index: &ModelBaselineIndex,
) -> (
    Vec<SessionUsageItem>,
    Option<SessionUsageItem>,
    bool,
    DashboardRoutingSummary,
) {
    struct SessionAcc {
        records: Vec<TranscriptRecord>,
        uncached: u64,
        cache_read: u64,
        output: u64,
        thinking: u64,
        cost_usd: f64,
        uncached_input_cost_usd: f64,
        output_cost_usd: f64,
        cache_read_cost_usd: f64,
        savings_usd: f64,
        turn_count: usize,
        last_updated_ms: i64,
        model_cost_or_tokens: HashMap<String, f64>,
        latest_model: String,
    }

    let mut by_conv: HashMap<String, SessionAcc> = HashMap::new();
    for rec in input.records {
        let acc = by_conv
            .entry(rec.conversation_id.clone())
            .or_insert_with(|| SessionAcc {
                records: Vec::new(),
                uncached: 0,
                cache_read: 0,
                output: 0,
                thinking: 0,
                cost_usd: 0.0,
                uncached_input_cost_usd: 0.0,
                output_cost_usd: 0.0,
                cache_read_cost_usd: 0.0,
                savings_usd: 0.0,
                turn_count: 0,
                last_updated_ms: 0,
                model_cost_or_tokens: HashMap::new(),
                latest_model: rec.model.clone(),
            });

        acc.records.push(rec.clone());
        acc.uncached = acc.uncached.saturating_add(rec.input_tokens);
        acc.cache_read = acc.cache_read.saturating_add(rec.cache_read_tokens);
        acc.output = acc.output.saturating_add(rec.output_tokens);
        if let Some(k) = rec.thinking_tokens.filter(|&v| v > 0) {
            acc.thinking = acc.thinking.saturating_add(k);
        }
        acc.turn_count += 1;
        if rec.timestamp_ms >= acc.last_updated_ms {
            acc.last_updated_ms = rec.timestamp_ms;
            acc.latest_model = rec.model.clone();
        }

        let mut weight = (rec.input_tokens + rec.cache_read_tokens + rec.output_tokens) as f64;
        if let Some(price) = price_for(&rec.model, rec.timestamp_ms) {
            let rates = effective_rates(&price, rec.input_tokens.saturating_add(rec.cache_read_tokens));
            let in_cost = (rec.input_tokens as f64 * rates.input) / 1_000_000.0;
            let cache_cost = (rec.cache_read_tokens as f64 * rates.cache_read) / 1_000_000.0;
            let out_cost = (rec.output_tokens as f64 * rates.output) / 1_000_000.0;
            let c = in_cost + cache_cost + out_cost;
            let s = cache_savings_usd(&price, rec.cache_read_tokens, rec.input_tokens);
            acc.uncached_input_cost_usd += in_cost;
            acc.cache_read_cost_usd += cache_cost;
            acc.output_cost_usd += out_cost;
            acc.cost_usd += c;
            acc.savings_usd += s;
            if c > 0.0 {
                weight = c * 1_000_000.0;
            }
        }
        *acc.model_cost_or_tokens.entry(rec.model.clone()).or_insert(0.0) += weight;
    }

    let enums = known_model_enums();
    let mut routing_by_conv: HashMap<String, SessionRoutingAnalysis> = HashMap::new();
    let mut all_sessions: Vec<SessionUsageItem> = by_conv
        .iter()
        .map(|(conversation_id, acc)| {
            let mut primary_model = acc.latest_model.clone();
            let mut best_weight = -1.0f64;
            for (model, &w) in &acc.model_cost_or_tokens {
                if w > best_weight {
                    best_weight = w;
                    primary_model = model.clone();
                }
            }

            let meta = input.conversations_by_id.get(conversation_id);
            let short_id: String = conversation_id.chars().take(8).collect();
            let title = meta
                .map(|m| m.title.as_str())
                .filter(|t| !t.is_empty())
                .map(ToString::to_string)
                .or_else(|| {
                    if input.snapshot_conversation_id == Some(conversation_id.as_str()) {
                        input
                            .snapshot_conversation_title
                            .filter(|t| !t.is_empty())
                            .map(ToString::to_string)
                    } else {
                        None
                    }
                })
                .unwrap_or_else(|| short_id.clone());

            let total_input = acc.uncached.saturating_add(acc.cache_read);
            let total_tokens = total_input.saturating_add(acc.output);

            let analysis = analyze_session_routing(AnalyzeSessionRoutingParams {
                conversation_id,
                records: &acc.records,
                evidence_by_key: input
                    .evidence_by_conversation_id
                    .and_then(|m| m.get(conversation_id)),
                switch_signals_by_key: input
                    .switch_signals_by_conversation_id
                    .and_then(|m| m.get(conversation_id)),
                baseline_index: Some(baseline_index),
                known_enums: enums,
                evidence_revision: input.evidence_revision,
            });
            let projected_health = apply_session_routing_read_keys(
                conversation_id,
                &analysis,
                input.routing_read_event_keys,
            );
            routing_by_conv.insert(conversation_id.clone(), analysis);

            let source = input
                .sources_by_conversation_id
                .get(conversation_id)
                .copied()
                .or_else(|| meta.and_then(|m| m.source));
            let raw_label = input
                .source_labels_by_conversation_id
                .get(conversation_id)
                .cloned()
                .or_else(|| meta.and_then(|m| m.source_label.clone()));
            let source_label = if matches!(source, Some(SessionSource::External | SessionSource::Cli))
            {
                raw_label
            } else {
                None
            };
            let collaboration_mode = meta
                .map(|m| m.collaboration_mode)
                .unwrap_or(CollaborationMode::Solo);
            let root_conversation_id = meta
                .map(|m| m.root_conversation_id.clone())
                .filter(|r| !r.is_empty())
                .unwrap_or_else(|| conversation_id.clone());

            SessionUsageItem {
                conversation_id: conversation_id.clone(),
                short_id,
                title,
                source,
                source_label,
                display_model: display_name(&primary_model),
                primary_model,
                estimated_cost_usd: acc.cost_usd,
                uncached_input_cost_usd: acc.uncached_input_cost_usd,
                output_cost_usd: acc.output_cost_usd,
                cache_read_cost_usd: acc.cache_read_cost_usd,
                cache_savings_usd: acc.savings_usd,
                uncached_input_tokens: acc.uncached,
                cache_read_tokens: acc.cache_read,
                output_tokens: acc.output,
                thinking_tokens: if acc.thinking > 0 { Some(acc.thinking) } else { None },
                thinking_share: if acc.thinking > 0 {
                    Some(if acc.output > 0 {
                        (acc.thinking as f64 / acc.output as f64).min(1.0)
                    } else {
                        0.0
                    })
                } else {
                    None
                },
                total_tokens,
                cache_hit_rate: if total_input > 0 {
                    acc.cache_read as f64 / total_input as f64
                } else {
                    0.0
                },
                turn_count: acc.turn_count,
                last_updated_at: format_iso_utc(acc.last_updated_ms),
                is_running: meta.is_some_and(|m| m.is_running),
                subagent_count: meta.map_or(0, |m| m.subagent_count),
                collaboration_mode,
                agent_name: meta
                    .map(|m| m.agent_name.clone())
                    .filter(|s| !s.is_empty()),
                parent_conversation_id: meta
                    .map(|m| m.parent_conversation_id.clone())
                    .filter(|s| !s.is_empty()),
                root_conversation_id,
                child_sessions: None,
                subtree_estimated_cost_usd: None,
                subtree_total_tokens: None,
                subtree_turn_count: None,
                subtree_last_updated_at: None,
                dominant_child_mode: None,
                child_primary_model: None,
                child_primary_display_model: None,
                has_model_drift: None,
                output_speed: None,
                context_summary: None,
                peak_request: None,
                routing_health: Some(projected_health),
            }
        })
        .collect();

    let session_index_by_id: HashMap<String, usize> = all_sessions
        .iter()
        .enumerate()
        .map(|(i, s)| (s.conversation_id.clone(), i))
        .collect();

    let mut children_by_root: HashMap<String, Vec<usize>> = HashMap::new();
    let mut attached_child_ids: HashSet<String> = HashSet::new();
    for (idx, s) in all_sessions.iter().enumerate() {
        let root_id = &s.root_conversation_id;
        if root_id != &s.conversation_id && session_index_by_id.contains_key(root_id) {
            children_by_root.entry(root_id.clone()).or_default().push(idx);
            attached_child_ids.insert(s.conversation_id.clone());
        }
    }

    for (root_id, child_indices) in children_by_root {
        let Some(&root_idx) = session_index_by_id.get(&root_id) else {
            continue;
        };
        if child_indices.is_empty() {
            continue;
        }
        let mut children_cloned: Vec<SessionUsageItem> = child_indices
            .into_iter()
            .map(|i| all_sessions[i].clone())
            .collect();
        children_cloned.sort_by(|a, b| {
            if (a.estimated_cost_usd - b.estimated_cost_usd).abs() > 1e-6 {
                b.estimated_cost_usd.total_cmp(&a.estimated_cost_usd)
            } else {
                b.total_tokens.cmp(&a.total_tokens)
            }
        });

        let root = &mut all_sessions[root_idx];
        let mut mode_tokens: HashMap<CollaborationMode, u64> = HashMap::new();
        let mut model_tokens: HashMap<String, u64> = HashMap::new();
        let mut subtree_cost = root.estimated_cost_usd;
        let mut subtree_tokens = root.total_tokens;
        let mut subtree_turns = root.turn_count;
        let mut subtree_last_updated_at = root.last_updated_at.clone();

        for c in &children_cloned {
            subtree_cost += c.estimated_cost_usd;
            subtree_tokens = subtree_tokens.saturating_add(c.total_tokens);
            subtree_turns += c.turn_count;
            if c.last_updated_at > subtree_last_updated_at {
                subtree_last_updated_at = c.last_updated_at.clone();
            }
            let cm = c.collaboration_mode;
            *mode_tokens.entry(cm).or_insert(0) += c.total_tokens.max(1);
            *model_tokens.entry(c.primary_model.clone()).or_insert(0) += c.total_tokens.max(1);
        }

        let mut dominant_child_mode = CollaborationMode::Subagent;
        let mut best_mode_tok = 0u64;
        for (m, t) in mode_tokens {
            if t > best_mode_tok {
                best_mode_tok = t;
                dominant_child_mode = m;
            }
        }

        let mut child_primary_model = children_cloned[0].primary_model.clone();
        let mut best_model_tok = 0u64;
        for (m, t) in model_tokens {
            if t > best_model_tok {
                best_model_tok = t;
                child_primary_model = m;
            }
        }

        let parent_key = normalize_pricing_key(&root.primary_model);
        let child_key = normalize_pricing_key(&child_primary_model);
        let has_model_drift = !parent_key.is_empty() && !child_key.is_empty() && parent_key != child_key;

        let child_items: Vec<SessionChildItem> = children_cloned
            .into_iter()
            .map(|c| SessionChildItem {
                conversation_id: c.conversation_id,
                short_id: c.short_id,
                title: c.title,
                agent_name: c.agent_name.unwrap_or_default(),
                mode: c.collaboration_mode,
                primary_model: c.primary_model,
                display_model: c.display_model,
                estimated_cost_usd: c.estimated_cost_usd,
                uncached_input_cost_usd: c.uncached_input_cost_usd,
                output_cost_usd: c.output_cost_usd,
                cache_read_cost_usd: c.cache_read_cost_usd,
                cache_savings_usd: c.cache_savings_usd,
                uncached_input_tokens: c.uncached_input_tokens,
                cache_read_tokens: c.cache_read_tokens,
                output_tokens: c.output_tokens,
                thinking_tokens: c.thinking_tokens,
                thinking_share: c.thinking_share,
                cache_hit_rate: c.cache_hit_rate,
                total_tokens: c.total_tokens,
                turn_count: c.turn_count,
                last_updated_at: c.last_updated_at,
                is_running: c.is_running,
                output_speed: None,
                context_summary: None,
                peak_request: None,
                routing_health: c.routing_health,
            })
            .collect();

        root.child_sessions = Some(child_items);
        root.subtree_estimated_cost_usd = Some(subtree_cost);
        root.subtree_total_tokens = Some(subtree_tokens);
        root.subtree_turn_count = Some(subtree_turns);
        root.subtree_last_updated_at = Some(subtree_last_updated_at);
        root.dominant_child_mode = Some(dominant_child_mode);
        root.child_primary_display_model = Some(display_name(&child_primary_model));
        root.child_primary_model = Some(child_primary_model);
        root.has_model_drift = Some(has_model_drift);
    }

    all_sessions.sort_by(|a, b| {
        b.last_updated_at
            .cmp(&a.last_updated_at)
            .then_with(|| b.estimated_cost_usd.total_cmp(&a.estimated_cost_usd))
    });

    let mut root_or_orphan: Vec<SessionUsageItem> = all_sessions
        .iter()
        .filter(|s| !attached_child_ids.contains(&s.conversation_id))
        .cloned()
        .collect();
    root_or_orphan.sort_by(|a, b| {
        let at = a.subtree_last_updated_at.as_deref().unwrap_or(&a.last_updated_at);
        let bt = b.subtree_last_updated_at.as_deref().unwrap_or(&b.last_updated_at);
        bt.cmp(at).then_with(|| {
            let ac = a.subtree_estimated_cost_usd.unwrap_or(a.estimated_cost_usd);
            let bc = b.subtree_estimated_cost_usd.unwrap_or(b.estimated_cost_usd);
            bc.total_cmp(&ac)
        })
    });

    let mut active_session_id: Option<String> = None;
    let mut active_session_explicit = false;
    if let Some(focus) = input.focus_conversation_id {
        let trimmed = focus.trim();
        let stripped = trimmed
            .strip_prefix("conversation://")
            .or_else(|| trimmed.strip_prefix("CONVERSATION://"))
            .unwrap_or(trimmed);
        let needle = stripped.to_ascii_lowercase();
        if !needle.is_empty() {
            let found = all_sessions
                .iter()
                .find(|s| s.conversation_id.to_ascii_lowercase() == needle)
                .or_else(|| {
                    all_sessions
                        .iter()
                        .find(|s| s.conversation_id.to_ascii_lowercase().starts_with(&needle))
                })
                .or_else(|| {
                    all_sessions
                        .iter()
                        .find(|s| s.title.to_ascii_lowercase().contains(&needle))
                });
            if let Some(s) = found {
                active_session_id = Some(s.conversation_id.clone());
                active_session_explicit = true;
            }
        }
    }

    if active_session_id.is_none() {
        let top_level: Vec<&SessionUsageItem> = root_or_orphan
            .iter()
            .filter(|s| {
                input
                    .conversations_by_id
                    .get(&s.conversation_id)
                    .map_or(0, |m| m.nesting_depth)
                    == 0
            })
            .collect();

        let is_subtree_running = |s: &SessionUsageItem| -> bool {
            s.is_running
                || s.child_sessions
                    .as_ref()
                    .is_some_and(|cs| cs.iter().any(|c| c.is_running))
        };
        let is_recent_desktop = |s: &SessionUsageItem| -> bool {
            if s.source != Some(SessionSource::Desktop) {
                return false;
            }
            let subtree_ms = s
                .subtree_last_updated_at
                .as_deref()
                .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
                .map(|dt| dt.timestamp_millis());
            let own_ms = by_conv
                .get(&s.conversation_id)
                .map(|a| a.last_updated_ms);
            let updated_ms = match (own_ms, subtree_ms) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            updated_ms.is_some_and(|ms| input.now_ms - ms <= DESKTOP_RECENT_PREFERENCE_MS)
        };

        let snapshot_session = input.snapshot_conversation_id.and_then(|sid| {
            all_sessions
                .iter()
                .find(|s| s.conversation_id == sid)
        });

        let picked = top_level
            .iter()
            .copied()
            .find(|s| s.source == Some(SessionSource::Desktop) && is_subtree_running(s))
            .or_else(|| top_level.iter().copied().find(|s| is_recent_desktop(s)))
            .or_else(|| top_level.iter().copied().find(|s| is_subtree_running(s)))
            .or(snapshot_session)
            .or_else(|| top_level.first().copied())
            .or_else(|| {
                root_or_orphan
                    .iter()
                    .find(|s| s.source == Some(SessionSource::Desktop) && is_subtree_running(s))
            })
            .or_else(|| root_or_orphan.iter().find(|s| is_subtree_running(s)))
            .or_else(|| root_or_orphan.first())
            .or_else(|| all_sessions.iter().find(|s| s.is_running))
            .or_else(|| all_sessions.first());

        active_session_id = picked.map(|s| s.conversation_id.clone());
    }

    let limit = input.session_limit.max(1);
    let mut limited: Vec<SessionUsageItem> = root_or_orphan.into_iter().take(limit).collect();
    if let Some(ref active_id) = active_session_id {
        if !limited.iter().any(|s| &s.conversation_id == active_id) {
            if let Some(found) = all_sessions.iter().find(|s| &s.conversation_id == active_id) {
                limited.insert(0, found.clone());
            }
        }
    }

    for session in &mut limited {
        if let Some(acc) = by_conv.get(&session.conversation_id) {
            if !acc.records.is_empty() {
                session.output_speed = estimate_session_output_speed(&acc.records, input.now_ms);
                let details = build_session_request_items(
                    &acc.records,
                    routing_by_conv.get(&session.conversation_id),
                );
                session.context_summary = details.context_summary;
                session.peak_request = details.peak_request;
            }
        }
        if let Some(ref mut children) = session.child_sessions {
            for child in children.iter_mut() {
                if let Some(acc) = by_conv.get(&child.conversation_id) {
                    if !acc.records.is_empty() {
                        child.output_speed =
                            estimate_session_output_speed(&acc.records, input.now_ms);
                        let details = build_session_request_items(
                            &acc.records,
                            routing_by_conv.get(&child.conversation_id),
                        );
                        child.context_summary = details.context_summary;
                        child.peak_request = details.peak_request;
                    }
                }
            }
        }
    }

    let active_session = active_session_id
        .as_deref()
        .and_then(|aid| limited.iter().find(|s| s.conversation_id == aid).cloned());

    let routing_inputs: Vec<DashboardRoutingSessionInput<'_>> = all_sessions
        .iter()
        .map(|s| DashboardRoutingSessionInput {
            conversation_id: &s.conversation_id,
            title: &s.title,
            last_updated_ms: by_conv.get(&s.conversation_id).map_or(0, |a| a.last_updated_ms),
            health: s.routing_health.as_ref(),
        })
        .collect();
    let routing_summary = summarize_dashboard_routing(&routing_inputs, input.now_ms);

    (limited, active_session, active_session_explicit, routing_summary)
}

pub fn aggregate_usage(input: &AggregationInput<'_>) -> AggregationResult {
    let now_ms = input.now_ms;
    let now_local = local_dt_from_ms(now_ms);
    let start_of_today_ms = local_naive_to_ms(NaiveDateTime::new(
        now_local.date_naive(),
        NaiveTime::MIN,
    ));

    let five_hour_active = input
        .official_five_hour_reset_ms
        .filter(|&ms| ms > now_ms);
    let five_hour_start_ms = five_hour_active
        .map(|ms| ms - 5 * 3600 * 1000)
        .unwrap_or(now_ms - 5 * 3600 * 1000);
    let five_hour_end_ms = five_hour_active.unwrap_or(now_ms);

    let (week_start_ms, week_end_ms) = if let Some(raw_reset) = input
        .official_weekly_reset_ms
        .filter(|&ms| ms > 0)
    {
        let mut next_reset_ms = raw_reset;
        if next_reset_ms <= now_ms {
            let weeks_to_advance = (now_ms - next_reset_ms) / WEEK_MS + 1;
            next_reset_ms += weeks_to_advance * WEEK_MS;
            while next_reset_ms <= now_ms {
                next_reset_ms += WEEK_MS;
            }
        }
        (next_reset_ms - WEEK_MS, next_reset_ms - 1000)
    } else {
        (now_ms - WEEK_MS, now_ms)
    };

    let month_bounds = resolve_billing_month_bounds(
        &now_local,
        input.billing_day,
        input.official_weekly_reset_ms,
    );
    let (month_start_ms, month_end_ms) = month_bounds.unwrap_or((now_ms - 30 * 86_400 * 1000, now_ms));

    let trailing_7d_start_ms = now_ms - WEEK_MS;
    let mut trailing_7d_cost_usd = 0.0f64;
    let mut trailing_7d_tokens = 0u64;

    let mut records_5h: Vec<&TranscriptRecord> = Vec::new();
    let mut records_today: Vec<&TranscriptRecord> = Vec::new();
    let mut records_week: Vec<&TranscriptRecord> = Vec::new();
    let mut records_month: Vec<&TranscriptRecord> = Vec::new();
    let all_refs: Vec<&TranscriptRecord> = input.records.iter().collect();
    let mut earliest_ms: Option<i64> = None;

    for rec in input.records {
        earliest_ms = Some(match earliest_ms {
            None => rec.timestamp_ms,
            Some(prev) => prev.min(rec.timestamp_ms),
        });
        if rec.timestamp_ms > now_ms {
            continue;
        }
        if rec.timestamp_ms >= five_hour_start_ms {
            records_5h.push(rec);
        }
        if rec.timestamp_ms >= start_of_today_ms {
            records_today.push(rec);
        }
        if rec.timestamp_ms >= week_start_ms {
            records_week.push(rec);
        }
        if rec.timestamp_ms >= month_start_ms {
            records_month.push(rec);
        }
        if rec.timestamp_ms >= trailing_7d_start_ms {
            trailing_7d_tokens = trailing_7d_tokens
                .saturating_add(rec.input_tokens)
                .saturating_add(rec.cache_read_tokens)
                .saturating_add(rec.output_tokens);
            if let Some(price) = price_for(&rec.model, rec.timestamp_ms) {
                trailing_7d_cost_usd +=
                    cost_usd(&price, rec.input_tokens, rec.cache_read_tokens, rec.output_tokens);
            }
        }
    }

    let week_days = compute_elapsed_and_total_days(week_start_ms, week_end_ms, now_ms, 7);
    let month_days = if month_bounds.is_some() {
        compute_elapsed_and_total_days(month_start_ms, month_end_ms, now_ms, 30)
    } else {
        ElapsedDaysInfo {
            elapsed_days: 30,
            total_days: 30,
            elapsed_days_exact: 30.0,
        }
    };
    let all_days = earliest_ms
        .map(|ems| compute_elapsed_and_total_days(ems, now_ms, now_ms, 1))
        .unwrap_or(ElapsedDaysInfo {
            elapsed_days: 1,
            total_days: 1,
            elapsed_days_exact: 1.0,
        });

    let five_hour_fraction = five_hour_active.map(|_| {
        ((now_ms - five_hour_start_ms) as f64 / (5.0 * 3600.0 * 1000.0)).clamp(0.0, 1.0)
    });

    let full_week_cost_usd = input
        .saved_full_week_cost_usd
        .filter(|&v| v.is_finite() && v > 0.0);
    let full_week_tokens = input.saved_full_week_tokens.filter(|&v| v > 0);
    let has_fresh_official_weekly = input
        .official_weekly_used_fraction
        .is_some_and(|v| v.is_finite() && (0.0..=1.0).contains(&v))
        && !input.official_quota_is_stale
        && !input.official_weekly_reset_elapsed;

    let calibration_week_gemini_cost_usd = input
        .calibration_excluded_conversation_ids
        .filter(|s| !s.is_empty())
        .map(|excl| {
            records_week
                .iter()
                .filter(|rec| {
                    !excl.contains(&rec.conversation_id) && is_gemini_quota_family(&rec.model)
                })
                .filter_map(|rec| {
                    price_for(&rec.model, rec.timestamp_ms)
                        .map(|p| cost_usd(&p, rec.input_tokens, rec.cache_read_tokens, rec.output_tokens))
                })
                .sum::<f64>()
        });

    let five_hour_end_dt = local_dt_from_ms(five_hour_end_ms);
    let five_hour_hhmm = format!("{:02}:{:02}", five_hour_end_dt.hour(), five_hour_end_dt.minute());

    let p_5h = summarize_records(
        PeriodKey::FiveHour,
        &records_5h,
        "5 小时".to_string(),
        "5h Window".to_string(),
        if five_hour_active.is_some() {
            format!("当前 5h 窗口（至 {five_hour_hhmm}）")
        } else {
            "最近 5 小时".to_string()
        },
        if five_hour_active.is_some() {
            format!("Current 5h window (until {five_hour_hhmm})")
        } else {
            "Last 5 hours".to_string()
        },
        1,
        1,
        Some(|cost: f64, tok: u64, _gemini_cost: f64| {
            let frac = five_hour_fraction?;
            if frac > 0.05 && frac < 1.0 && cost > 0.0 {
                let proj_cost = cost / frac;
                Some(ProjectionResult {
                    cost_usd: proj_cost,
                    tokens: Some(tok as f64 / frac),
                    remaining_cost_usd: (proj_cost - cost).max(0.0),
                    is_run_rate: true,
                })
            } else {
                None
            }
        }),
    );

    let p_today = summarize_records::<fn(f64, u64, f64) -> Option<ProjectionResult>>(
        PeriodKey::Today,
        &records_today,
        "今日".to_string(),
        "Today".to_string(),
        format_month_day(&now_local, true),
        format_month_day(&now_local, false),
        1,
        1,
        None,
    );

    let week_start_dt = local_dt_from_ms(week_start_ms);
    let week_end_dt = local_dt_from_ms(week_end_ms);
    let p_week = summarize_records(
        PeriodKey::Week,
        &records_week,
        "本周".to_string(),
        "This Week".to_string(),
        format!(
            "{} – {}",
            format_period_date_time(&week_start_dt, true),
            format_period_date_time(&week_end_dt, true)
        ),
        format!(
            "{} – {}",
            format_period_date_time(&week_start_dt, false),
            format_period_date_time(&week_end_dt, false)
        ),
        week_days.elapsed_days,
        week_days.total_days,
        Some(|cost: f64, tok: u64, week_gemini_cost_usd: f64| {
            if let Some(fw_cost) = full_week_cost_usd {
                let cal_week_gemini = calibration_week_gemini_cost_usd.unwrap_or(week_gemini_cost_usd);
                let remaining = if has_fresh_official_weekly {
                    ((1.0 - input.official_weekly_used_fraction.unwrap()) * fw_cost).max(0.0)
                } else {
                    (fw_cost - cal_week_gemini).max(0.0)
                };
                return Some(ProjectionResult {
                    cost_usd: fw_cost,
                    tokens: full_week_tokens.map(|t| t as f64),
                    remaining_cost_usd: remaining,
                    is_run_rate: false,
                });
            }
            if cost > 0.0 {
                let denom = week_days.elapsed_days_exact.max(1.0);
                let scale = week_days.total_days as f64 / denom;
                let proj_cost = cost * scale;
                return Some(ProjectionResult {
                    cost_usd: proj_cost,
                    tokens: Some(tok as f64 * scale),
                    remaining_cost_usd: (proj_cost - cost).max(0.0),
                    is_run_rate: true,
                });
            }
            None
        }),
    );

    let month_start_dt = local_dt_from_ms(month_start_ms);
    let month_end_dt = local_dt_from_ms(month_end_ms);
    let p_month = summarize_records(
        PeriodKey::Month,
        &records_month,
        if month_bounds.is_some() {
            "本月周期".to_string()
        } else {
            "近 30 天".to_string()
        },
        if month_bounds.is_some() {
            "Billing Cycle".to_string()
        } else {
            "Last 30 Days".to_string()
        },
        format!(
            "{} – {}",
            format_period_date_time(&month_start_dt, true),
            format_period_date_time(&month_end_dt, true)
        ),
        format!(
            "{} – {}",
            format_period_date_time(&month_start_dt, false),
            format_period_date_time(&month_end_dt, false)
        ),
        month_days.elapsed_days,
        month_days.total_days,
        Some(|cost: f64, tok: u64, _gemini_cost: f64| {
            month_bounds?;
            let elapsed = month_days.elapsed_days_exact;
            let total = month_days.total_days as f64;
            let rem_days = (total - elapsed).max(0.0);
            if elapsed >= 3.0 {
                if !(cost > 0.0) {
                    return None;
                }
                let daily_cost = cost / elapsed;
                let daily_tok = tok as f64 / elapsed;
                let proj_cost = daily_cost * total;
                return Some(ProjectionResult {
                    cost_usd: proj_cost,
                    tokens: Some(daily_tok * total),
                    remaining_cost_usd: (proj_cost - cost).max(0.0),
                    is_run_rate: true,
                });
            }
            if trailing_7d_cost_usd > 0.0 {
                let daily_cost = trailing_7d_cost_usd / 7.0;
                let daily_tok = trailing_7d_tokens as f64 / 7.0;
                let proj_cost = cost + daily_cost * rem_days;
                return Some(ProjectionResult {
                    cost_usd: proj_cost,
                    tokens: Some(tok as f64 + daily_tok * rem_days),
                    remaining_cost_usd: (proj_cost - cost).max(0.0),
                    is_run_rate: true,
                });
            }
            if cost > 0.0 {
                let denom = elapsed.max(1.0);
                let scale = total / denom;
                let proj_cost = cost * scale;
                return Some(ProjectionResult {
                    cost_usd: proj_cost,
                    tokens: Some(tok as f64 * scale),
                    remaining_cost_usd: (proj_cost - cost).max(0.0),
                    is_run_rate: true,
                });
            }
            None
        }),
    );

    let all_range = match earliest_ms {
        Some(ems) => format!(
            "{} – {}",
            format_day_key(&local_dt_from_ms(ems)),
            format_day_key(&now_local)
        ),
        None => format_day_key(&now_local),
    };
    let p_all = summarize_records::<fn(f64, u64, f64) -> Option<ProjectionResult>>(
        PeriodKey::All,
        &all_refs,
        "全部历史".to_string(),
        "All Time".to_string(),
        all_range.clone(),
        all_range,
        all_days.elapsed_days,
        all_days.total_days,
        None,
    );

    let mut periods = HashMap::new();
    periods.insert(PeriodKey::FiveHour, p_5h);
    periods.insert(PeriodKey::Today, p_today);
    periods.insert(PeriodKey::Week, p_week);
    periods.insert(PeriodKey::Month, p_month);
    periods.insert(PeriodKey::All, p_all);

    let mut models_by_period = HashMap::new();
    models_by_period.insert(
        PeriodKey::FiveHour,
        summarize_by_model(&records_5h, input.conversations_by_id),
    );
    models_by_period.insert(
        PeriodKey::Today,
        summarize_by_model(&records_today, input.conversations_by_id),
    );
    models_by_period.insert(
        PeriodKey::Week,
        summarize_by_model(&records_week, input.conversations_by_id),
    );
    models_by_period.insert(
        PeriodKey::Month,
        summarize_by_model(&records_month, input.conversations_by_id),
    );
    models_by_period.insert(
        PeriodKey::All,
        summarize_by_model(&all_refs, input.conversations_by_id),
    );

    let mut collaboration_by_period = HashMap::new();
    collaboration_by_period.insert(
        PeriodKey::FiveHour,
        summarize_by_collaboration(&records_5h, input.conversations_by_id),
    );
    collaboration_by_period.insert(
        PeriodKey::Today,
        summarize_by_collaboration(&records_today, input.conversations_by_id),
    );
    collaboration_by_period.insert(
        PeriodKey::Week,
        summarize_by_collaboration(&records_week, input.conversations_by_id),
    );
    collaboration_by_period.insert(
        PeriodKey::Month,
        summarize_by_collaboration(&records_month, input.conversations_by_id),
    );
    collaboration_by_period.insert(
        PeriodKey::All,
        summarize_by_collaboration(&all_refs, input.conversations_by_id),
    );

    let daily_trend = build_daily_trend(input.records, &now_local, now_ms, 14);
    let baseline_index = build_model_baseline_index(
        input.records,
        now_ms,
        input.evidence_by_conversation_id,
        known_model_enums(),
    );
    let (sessions, active_session, active_session_explicit, routing_summary) =
        build_sessions(input, &baseline_index);

    AggregationResult {
        periods,
        models_by_period,
        collaboration_by_period,
        daily_trend,
        sessions,
        active_session,
        active_session_explicit,
        routing_summary,
        baseline_revision: baseline_index.revision,
    }
}
