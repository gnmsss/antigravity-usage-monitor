use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::pricing::{
    cache_savings_usd, cost_usd, display_name, is_gemini_quota_family, normalize_pricing_key,
    price_for,
};
use crate::routing_anomaly::{RoutingEvent, SessionRoutingAnalysis, SessionRoutingHealth};
use crate::telemetry::TranscriptRecord;

const DEFAULT_CONTEXT_WINDOW_TOKENS: u64 = 1_000_000;
const UPSCALE_WINDOW_TIERS: [u64; 4] = [1_000_000, 2_000_000, 4_000_000, 8_000_000];
const COMPACTION_MIN_PREV_TOKENS: u64 = 60_000;
const COMPACTION_MIN_DROP_TOKENS: u64 = 35_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactionEvent {
    pub from_tokens: u64,
    pub to_tokens: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionContextSummary {
    pub current_tokens: u64,
    pub context_window_tokens: u64,
    pub peak_context_tokens: u64,
    pub latest_cache_read_tokens: u64,
    pub latest_uncached_input_tokens: u64,
    pub latest_thinking_tokens: u64,
    pub latest_reply_tokens: u64,
    pub compaction_count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPeakRequestSummary {
    pub turn_index: usize,
    pub timestamp_ms: i64,
    pub model: String,
    pub display_model: String,
    pub estimated_cost_usd: f64,
    pub uncached_input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<u64>,
    pub share_of_session_cost: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRequestItem {
    pub turn_index: usize,
    pub timestamp_ms: i64,
    pub model: String,
    pub display_model: String,
    pub uncached_input_tokens: u64,
    pub cache_read_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_tokens: Option<u64>,
    pub reply_tokens: u64,
    pub context_tokens: u64,
    pub cache_hit_rate: f64,
    pub estimated_cost_usd: f64,
    pub cache_savings_usd: f64,
    pub is_unpriced: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttft_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub streaming_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens_per_sec: Option<f64>,
    pub is_peak_cost: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction_from_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compaction_to_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing_event: Option<RoutingEvent>,
}

#[derive(Debug, Clone)]
pub struct SessionDetailsBuildResult {
    pub items: Vec<SessionRequestItem>,
    pub context_summary: Option<SessionContextSummary>,
    pub peak_request: Option<SessionPeakRequestSummary>,
    pub total_cost_usd: f64,
    pub compaction_count: usize,
    pub peak_turn_index: Option<usize>,
    pub routing_summary: Option<SessionRoutingHealth>,
}

pub fn context_window_for_model(model_id: &str, observed_max_tokens: Option<u64>) -> u64 {
    let key = normalize_pricing_key(model_id);
    let mut base = DEFAULT_CONTEXT_WINDOW_TOKENS;

    if !key.is_empty() {
        let tokens: HashSet<&str> = key.split(' ').filter(|s| !s.is_empty()).collect();
        if tokens.contains("claude") {
            if tokens.contains("haiku") {
                base = 200_000;
            } else if tokens.contains("5.5")
                && (tokens.contains("opus") || tokens.contains("sonnet"))
            {
                base = 1_000_000;
            } else {
                let mut is_legacy_claude = false;
                let mut is_five_plus = false;
                for &tok in &tokens {
                    if tok == "3" || tok.starts_with("3.") || tok == "4" || tok.starts_with("4.") {
                        is_legacy_claude = true;
                    } else if tok == "5" || tok.starts_with("5.") {
                        is_five_plus = true;
                    }
                }
                base = if is_legacy_claude || !is_five_plus {
                    200_000
                } else {
                    1_000_000
                };
            }
        } else if key == "gpt 5" || key.starts_with("gpt 5 ") || key.starts_with("gpt 5.") {
            base = 400_000;
        } else if key == "gpt 4.1" || key.starts_with("gpt 4.1 ") {
            base = 1_000_000;
        } else if key == "gpt 4o"
            || key.starts_with("gpt 4o ")
            || key == "o1"
            || key.starts_with("o1 ")
            || key == "o3"
            || key.starts_with("o3 ")
            || key == "o4"
            || key.starts_with("o4 ")
        {
            base = 200_000;
        } else if is_gemini_quota_family(model_id) {
            base = 1_000_000;
        }
    }

    if let Some(obs) = observed_max_tokens {
        if obs > base {
            for tier in UPSCALE_WINDOW_TIERS {
                if tier > base && tier >= obs {
                    return tier;
                }
            }
            return obs.div_ceil(1_000_000) * 1_000_000;
        }
    }
    base
}

pub fn sort_session_records_chronologically(records: &[TranscriptRecord]) -> Vec<TranscriptRecord> {
    let mut indexed: Vec<(usize, &TranscriptRecord)> = records.iter().enumerate().collect();
    indexed.sort_by(|a, b| {
        a.1.timestamp_ms
            .cmp(&b.1.timestamp_ms)
            .then_with(|| a.0.cmp(&b.0))
    });
    indexed.into_iter().map(|(_, r)| r.clone()).collect()
}

pub fn detect_context_compactions(
    chronological: &[TranscriptRecord],
) -> HashMap<usize, CompactionEvent> {
    let mut events = HashMap::new();
    let n = chronological.len();
    if n < 2 {
        return events;
    }
    let prompt_tokens: Vec<u64> = chronological
        .iter()
        .map(|r| r.input_tokens.saturating_add(r.cache_read_tokens))
        .collect();

    for i in 1..n {
        let prev = prompt_tokens[i - 1];
        let cur = prompt_tokens[i];
        let next = if i + 1 < n { prompt_tokens[i + 1] } else { cur };

        if prev >= COMPACTION_MIN_PREV_TOKENS
            && prev.saturating_sub(cur) >= COMPACTION_MIN_DROP_TOKENS
            && cur.saturating_mul(100) <= prev.saturating_mul(70)
            && next.saturating_mul(100) <= prev.saturating_mul(85)
        {
            events.insert(
                i + 1,
                CompactionEvent {
                    from_tokens: prev,
                    to_tokens: cur,
                },
            );
        }
    }
    events
}

pub fn build_session_request_items(
    records: &[TranscriptRecord],
    routing_analysis: Option<&SessionRoutingAnalysis>,
) -> SessionDetailsBuildResult {
    if records.is_empty() {
        return SessionDetailsBuildResult {
            items: Vec::new(),
            context_summary: None,
            peak_request: None,
            total_cost_usd: 0.0,
            compaction_count: 0,
            peak_turn_index: None,
            routing_summary: routing_analysis.map(|a| a.health.clone()),
        };
    }

    let ordered = sort_session_records_chronologically(records);
    let compactions = detect_context_compactions(&ordered);

    let mut items = Vec::with_capacity(ordered.len());
    let mut total_cost_usd = 0.0;
    let mut peak_context_tokens = 0u64;

    for (i, rec) in ordered.iter().enumerate() {
        let turn_index = i + 1;
        let thinking = rec.thinking_tokens.filter(|&v| v > 0);
        let reply_tokens = rec.output_tokens.saturating_sub(thinking.unwrap_or(0));
        let context_tokens = rec.input_tokens.saturating_add(rec.cache_read_tokens);
        let cache_hit_rate = if context_tokens > 0 {
            rec.cache_read_tokens as f64 / context_tokens as f64
        } else {
            0.0
        };
        if context_tokens > peak_context_tokens {
            peak_context_tokens = context_tokens;
        }

        let price = price_for(&rec.model, rec.timestamp_ms);
        let is_unpriced = price.is_none();
        let estimated_cost_usd = price
            .as_ref()
            .map_or(0.0, |p| cost_usd(p, rec.input_tokens, rec.cache_read_tokens, rec.output_tokens));
        let savings_usd = price
            .as_ref()
            .map_or(0.0, |p| cache_savings_usd(p, rec.cache_read_tokens, rec.input_tokens));
        total_cost_usd += estimated_cost_usd;

        let tokens_per_sec = rec.streaming_ms.and_then(|ms| {
            if ms > 0 && rec.output_tokens > 0 {
                let rate = rec.output_tokens as f64 / (ms as f64 / 1000.0);
                if rate.is_finite() && rate > 0.0 {
                    Some((rate * 10.0).round() / 10.0)
                } else {
                    None
                }
            } else {
                None
            }
        });

        let comp = compactions.get(&turn_index);
        let routing_event = routing_analysis
            .and_then(|a| a.events_by_turn.get(&turn_index))
            .cloned();

        items.push(SessionRequestItem {
            turn_index,
            timestamp_ms: rec.timestamp_ms,
            model: rec.model.clone(),
            display_model: display_name(&rec.model),
            uncached_input_tokens: rec.input_tokens,
            cache_read_tokens: rec.cache_read_tokens,
            output_tokens: rec.output_tokens,
            thinking_tokens: thinking,
            reply_tokens,
            context_tokens,
            cache_hit_rate,
            estimated_cost_usd,
            cache_savings_usd: savings_usd,
            is_unpriced,
            ttft_ms: rec.ttft_ms,
            streaming_ms: rec.streaming_ms,
            tokens_per_sec,
            is_peak_cost: false,
            compaction_from_tokens: comp.map(|c| c.from_tokens),
            compaction_to_tokens: comp.map(|c| c.to_tokens),
            routing_event,
        });
    }

    let mut peak_idx: Option<usize> = None;
    for (i, cur) in items.iter().enumerate() {
        if cur.is_unpriced || !(cur.estimated_cost_usd > 0.0) {
            continue;
        }
        match peak_idx {
            None => peak_idx = Some(i),
            Some(best_i) => {
                let best = &items[best_i];
                if cur.estimated_cost_usd > best.estimated_cost_usd + 1e-12 {
                    peak_idx = Some(i);
                } else if (cur.estimated_cost_usd - best.estimated_cost_usd).abs() <= 1e-12 {
                    let cur_tot = cur.uncached_input_tokens + cur.cache_read_tokens + cur.output_tokens;
                    let best_tot = best.uncached_input_tokens + best.cache_read_tokens + best.output_tokens;
                    if cur_tot >= best_tot {
                        peak_idx = Some(i);
                    }
                }
            }
        }
    }

    let mut peak_turn_index = None;
    let mut peak_request = None;
    if let Some(pi) = peak_idx {
        items[pi].is_peak_cost = true;
        let peak = &items[pi];
        peak_turn_index = Some(peak.turn_index);
        peak_request = Some(SessionPeakRequestSummary {
            turn_index: peak.turn_index,
            timestamp_ms: peak.timestamp_ms,
            model: peak.model.clone(),
            display_model: peak.display_model.clone(),
            estimated_cost_usd: peak.estimated_cost_usd,
            uncached_input_tokens: peak.uncached_input_tokens,
            cache_read_tokens: peak.cache_read_tokens,
            output_tokens: peak.output_tokens,
            thinking_tokens: peak.thinking_tokens,
            share_of_session_cost: if total_cost_usd > 0.0 {
                (peak.estimated_cost_usd / total_cost_usd).clamp(0.0, 1.0)
            } else {
                0.0
            },
        });
    }

    let latest = items.last().expect("non-empty items");
    let latest_thinking = latest.output_tokens.min(latest.thinking_tokens.unwrap_or(0));
    let latest_reply = latest.output_tokens.saturating_sub(latest_thinking);
    let current_tokens =
        latest.cache_read_tokens + latest.uncached_input_tokens + latest.output_tokens;
    let context_window_tokens =
        context_window_for_model(&latest.model, Some(current_tokens.max(peak_context_tokens)));

    let context_summary = Some(SessionContextSummary {
        current_tokens,
        context_window_tokens,
        peak_context_tokens,
        latest_cache_read_tokens: latest.cache_read_tokens,
        latest_uncached_input_tokens: latest.uncached_input_tokens,
        latest_thinking_tokens: latest_thinking,
        latest_reply_tokens: latest_reply,
        compaction_count: compactions.len(),
    });

    SessionDetailsBuildResult {
        items,
        context_summary,
        peak_request,
        total_cost_usd,
        compaction_count: compactions.len(),
        peak_turn_index,
        routing_summary: routing_analysis.map(|a| a.health.clone()),
    }
}
