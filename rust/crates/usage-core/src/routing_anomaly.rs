use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::fs_safe::{VersionedLoadResult, load_versioned_json, save_private_file_atomic};
use crate::telemetry::{
    TelemetryMatchConfidence, ThinkingAccountingState, TranscriptRecord, TurnTelemetryEvidence,
    turn_evidence_key,
};
use crate::transcript::TurnSwitchSignal;

pub const ROUTING_RULE_VERSION: u32 = 1;

const BASELINE_WINDOW_MS: i64 = 30 * 86_400 * 1000;
const BASELINE_MAX_SAMPLES_PER_MODEL: usize = 500;
const BASELINE_MIN_SAMPLES: usize = 20;
const MAX_CHAIN_GAP_MS: i64 = 30 * 60 * 1000;
const CACHE_CLIFF_MAX_GAP_MS: i64 = 180 * 1000;
const MIN_TPS_STREAMING_MS: u64 = 1000;
const MAX_REALISTIC_TPS: f64 = 2000.0;
const DRIFT_MAX_THINKING_TOKENS: u64 = 120;
const COMPACTION_MIN_PREV_TOKENS: u64 = 60_000;
const COMPACTION_MIN_DROP_TOKENS: u64 = 35_000;
const SUMMARY_RECENT_WINDOW_MS: i64 = 24 * 3600 * 1000;

const READ_ALERTS_TTL_MS: i64 = 30 * 86_400 * 1000;
const READ_ALERTS_MAX_ENTRIES: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelEffort {
    Xhigh,
    High,
    Medium,
    Low,
    Minimal,
    Unspecified,
}

impl ModelEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Xhigh => "xhigh",
            Self::High => "high",
            Self::Medium => "medium",
            Self::Low => "low",
            Self::Minimal => "minimal",
            Self::Unspecified => "unspecified",
        }
    }

    fn rank(self) -> i32 {
        match self {
            Self::Unspecified => 0,
            Self::Minimal => 1,
            Self::Low => 2,
            Self::Medium => 3,
            Self::High => 4,
            Self::Xhigh => 5,
        }
    }

    fn display_suffix(self) -> &'static str {
        match self {
            Self::Xhigh => " (XHigh)",
            Self::High => " (High)",
            Self::Medium => " (Medium)",
            Self::Low => " (Low)",
            Self::Minimal => " (Minimal)",
            Self::Unspecified => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelIdentity {
    pub family: &'static str,
    pub effort: ModelEffort,
    pub is_orchestrator_wrapper: bool,
    pub is_reasoning_model: bool,
    pub tier_group: Option<&'static str>,
    pub family_rank: Option<i32>,
    pub baseline_key: String,
    pub canonical_label: String,
}

impl ModelIdentity {
    pub fn unknown() -> Self {
        Self {
            family: "unknown",
            effort: ModelEffort::Unspecified,
            is_orchestrator_wrapper: false,
            is_reasoning_model: false,
            tier_group: None,
            family_rank: None,
            baseline_key: "unknown".to_string(),
            canonical_label: "Unknown".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct FamilySpec {
    family: &'static str,
    label: &'static str,
    tier_group: &'static str,
    family_rank: i32,
    reasoning_by_default: bool,
}

const FAMILY_SPECS: &[FamilySpec] = &[
    FamilySpec { family: "gemini-4-neon", label: "Gemini 4 Neon", tier_group: "gemini", family_rank: 600, reasoning_by_default: true },
    FamilySpec { family: "gemini-4-carbon", label: "Gemini 4 Carbon", tier_group: "gemini", family_rank: 500, reasoning_by_default: true },
    FamilySpec { family: "gemini-4-argon", label: "Gemini 4 Argon", tier_group: "gemini", family_rank: 450, reasoning_by_default: true },
    FamilySpec { family: "gemini-4-hydrogen", label: "Gemini 4 Hydrogen", tier_group: "gemini", family_rank: 400, reasoning_by_default: true },
    FamilySpec { family: "gemini-3.1-pro", label: "Gemini 3.1 Pro", tier_group: "gemini", family_rank: 360, reasoning_by_default: true },
    FamilySpec { family: "gemini-3-pro", label: "Gemini 3 Pro", tier_group: "gemini", family_rank: 350, reasoning_by_default: true },
    FamilySpec { family: "gemini-2.5-pro", label: "Gemini 2.5 Pro", tier_group: "gemini", family_rank: 320, reasoning_by_default: true },
    FamilySpec { family: "gemini-3.8-flash", label: "Gemini 3.8 Flash", tier_group: "gemini", family_rank: 230, reasoning_by_default: false },
    FamilySpec { family: "gemini-3.7-flash", label: "Gemini 3.7 Flash", tier_group: "gemini", family_rank: 220, reasoning_by_default: false },
    FamilySpec { family: "gemini-3.6-flash", label: "Gemini 3.6 Flash", tier_group: "gemini", family_rank: 210, reasoning_by_default: false },
    FamilySpec { family: "gemini-3.5-flash", label: "Gemini 3.5 Flash", tier_group: "gemini", family_rank: 200, reasoning_by_default: false },
    FamilySpec { family: "gemini-3-flash", label: "Gemini 3 Flash", tier_group: "gemini", family_rank: 190, reasoning_by_default: false },
    FamilySpec { family: "gemini-2.5-flash", label: "Gemini 2.5 Flash", tier_group: "gemini", family_rank: 180, reasoning_by_default: false },
    FamilySpec { family: "model-tier-flash", label: "Flash", tier_group: "gemini", family_rank: 180, reasoning_by_default: false },
    FamilySpec { family: "gemini-3.5-flash-lite", label: "Gemini 3.5 Flash Lite", tier_group: "gemini", family_rank: 120, reasoning_by_default: false },
    FamilySpec { family: "gemini-3.1-flash-lite", label: "Gemini 3.1 Flash Lite", tier_group: "gemini", family_rank: 110, reasoning_by_default: false },
    FamilySpec { family: "gemini-2.5-flash-lite", label: "Gemini 2.5 Flash Lite", tier_group: "gemini", family_rank: 100, reasoning_by_default: false },
    FamilySpec { family: "gemini-2.0-flash", label: "Gemini 2.0 Flash", tier_group: "gemini", family_rank: 90, reasoning_by_default: false },
    FamilySpec { family: "model-tier-flash-lite", label: "Flash Lite", tier_group: "gemini", family_rank: 100, reasoning_by_default: false },
    FamilySpec { family: "claude-opus-5.5", label: "Claude Opus 5.5", tier_group: "claude", family_rank: 600, reasoning_by_default: true },
    FamilySpec { family: "claude-opus-4.6", label: "Claude Opus 4.6", tier_group: "claude", family_rank: 520, reasoning_by_default: true },
    FamilySpec { family: "claude-opus-4.5", label: "Claude Opus 4.5", tier_group: "claude", family_rank: 510, reasoning_by_default: false },
    FamilySpec { family: "claude-opus-4", label: "Claude Opus 4", tier_group: "claude", family_rank: 500, reasoning_by_default: false },
    FamilySpec { family: "claude-sonnet-4.6", label: "Claude Sonnet 4.6", tier_group: "claude", family_rank: 340, reasoning_by_default: false },
    FamilySpec { family: "claude-sonnet-4.5", label: "Claude Sonnet 4.5", tier_group: "claude", family_rank: 330, reasoning_by_default: false },
    FamilySpec { family: "claude-sonnet-4", label: "Claude Sonnet 4", tier_group: "claude", family_rank: 320, reasoning_by_default: false },
    FamilySpec { family: "claude-sonnet-3.7", label: "Claude Sonnet 3.7", tier_group: "claude", family_rank: 310, reasoning_by_default: false },
    FamilySpec { family: "claude-sonnet-3.5", label: "Claude Sonnet 3.5", tier_group: "claude", family_rank: 300, reasoning_by_default: false },
    FamilySpec { family: "claude-haiku-4.5", label: "Claude Haiku 4.5", tier_group: "claude", family_rank: 120, reasoning_by_default: false },
    FamilySpec { family: "claude-haiku-3.5", label: "Claude Haiku 3.5", tier_group: "claude", family_rank: 100, reasoning_by_default: false },
    FamilySpec { family: "gpt-oss-120b", label: "GPT-OSS 120B", tier_group: "openai", family_rank: 300, reasoning_by_default: false },
    FamilySpec { family: "gpt-5.4", label: "GPT-5.4", tier_group: "openai", family_rank: 540, reasoning_by_default: true },
    FamilySpec { family: "gpt-5.3", label: "GPT-5.3", tier_group: "openai", family_rank: 530, reasoning_by_default: true },
    FamilySpec { family: "gpt-5.2", label: "GPT-5.2", tier_group: "openai", family_rank: 520, reasoning_by_default: true },
    FamilySpec { family: "gpt-5.1", label: "GPT-5.1", tier_group: "openai", family_rank: 510, reasoning_by_default: true },
    FamilySpec { family: "gpt-5", label: "GPT-5", tier_group: "openai", family_rank: 500, reasoning_by_default: true },
    FamilySpec { family: "gpt-4.1", label: "GPT-4.1", tier_group: "openai", family_rank: 350, reasoning_by_default: false },
    FamilySpec { family: "gpt-4o", label: "GPT-4o", tier_group: "openai", family_rank: 300, reasoning_by_default: false },
    FamilySpec { family: "o3-pro", label: "o3 Pro", tier_group: "openai", family_rank: 550, reasoning_by_default: true },
    FamilySpec { family: "o3", label: "o3", tier_group: "openai", family_rank: 500, reasoning_by_default: true },
    FamilySpec { family: "o4-mini", label: "o4-mini", tier_group: "openai", family_rank: 360, reasoning_by_default: true },
    FamilySpec { family: "o3-mini", label: "o3-mini", tier_group: "openai", family_rank: 350, reasoning_by_default: true },
    FamilySpec { family: "o1", label: "o1", tier_group: "openai", family_rank: 480, reasoning_by_default: true },
];

fn find_family_spec(family: &str) -> Option<&'static FamilySpec> {
    FAMILY_SPECS.iter().find(|s| s.family == family)
}

fn build_identity(
    spec: &'static FamilySpec,
    effort: ModelEffort,
    is_orchestrator_wrapper: bool,
    explicit_thinking: bool,
) -> ModelIdentity {
    let is_reasoning_model =
        effort != ModelEffort::Minimal && (spec.reasoning_by_default || explicit_thinking);
    let baseline_key = if effort != ModelEffort::Unspecified {
        format!("{}:{}", spec.family, effort.as_str())
    } else {
        spec.family.to_string()
    };
    let canonical_label = if is_orchestrator_wrapper {
        format!("{} (Orchestrator)", spec.label)
    } else {
        format!("{}{}", spec.label, effort.display_suffix())
    };
    ModelIdentity {
        family: spec.family,
        effort,
        is_orchestrator_wrapper,
        is_reasoning_model,
        tier_group: Some(spec.tier_group),
        family_rank: Some(spec.family_rank),
        baseline_key,
        canonical_label,
    }
}

fn is_strict_allowed(s: &str) -> bool {
    if s.is_empty() || s.len() > 64 {
        return false;
    }
    s.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b' ' | b'.' | b'(' | b')' | b'_' | b'/' | b'-')
    })
}

fn is_eight_digit_date(tok: &str) -> bool {
    tok.len() == 8 && tok.bytes().all(|b| b.is_ascii_digit())
}

/// Strictly parses a model identifier or display label into a canonical `ModelIdentity`.
/// Rejects arbitrary prose sentences by requiring every token to be consumed by known
/// model family tokens or allowed modifier tokens.
pub fn parse_strict_model_identity(raw: &str) -> ModelIdentity {
    let trimmed = raw.trim();
    if !is_strict_allowed(trimmed) {
        return ModelIdentity::unknown();
    }

    let mut cleaned = trimmed.to_ascii_lowercase();
    for prefix in [
        "publishers/google/models/",
        "publishers/anthropic/models/",
        "publishers/openai/models/",
        "models/",
    ] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            cleaned = rest.to_string();
            break;
        }
    }
    if cleaned.is_empty() || cleaned.contains('/') {
        return ModelIdentity::unknown();
    }

    let normalized: String = cleaned
        .chars()
        .map(|ch| {
            if matches!(ch, '(' | ')' | '_' | '-') {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let raw_tokens: Vec<&str> = normalized.split_whitespace().collect();
    if raw_tokens.is_empty() || raw_tokens.len() > 8 {
        return ModelIdentity::unknown();
    }

    let mut is_orchestrator_wrapper = false;
    let mut explicit_thinking = false;
    let mut effort = ModelEffort::Unspecified;
    let mut core: Vec<&str> = Vec::with_capacity(raw_tokens.len());

    let mut i = 0usize;
    while i < raw_tokens.len() {
        let tok = raw_tokens[i];
        match tok {
            "orchestrator" => is_orchestrator_wrapper = true,
            "thinking" => explicit_thinking = true,
            "xhigh" => effort = ModelEffort::Xhigh,
            "extra" if raw_tokens.get(i + 1).copied() == Some("high") => {
                effort = ModelEffort::Xhigh;
                i += 1;
            }
            "high" => {
                if effort == ModelEffort::Unspecified {
                    effort = ModelEffort::High;
                }
            }
            "medium" | "med" => {
                if effort == ModelEffort::Unspecified {
                    effort = ModelEffort::Medium;
                }
            }
            "low" => {
                if effort == ModelEffort::Unspecified {
                    effort = ModelEffort::Low;
                }
            }
            "minimal" => effort = ModelEffort::Minimal,
            "tiered" | "preview" | "latest" | "trial" | "exp" | "max" | "n" => {}
            other if is_eight_digit_date(other) => {}
            other => core.push(other),
        }
        i += 1;
    }

    if core.is_empty() {
        let mut id = ModelIdentity::unknown();
        id.is_orchestrator_wrapper = is_orchestrator_wrapper;
        id.canonical_label = if is_orchestrator_wrapper {
            "Orchestrator".to_string()
        } else {
            "Unknown".to_string()
        };
        return id;
    }

    let key = core.join(" ");
    if key == "gemini pro" && is_orchestrator_wrapper {
        let mut id = ModelIdentity::unknown();
        id.is_orchestrator_wrapper = true;
        id.canonical_label = "Orchestrator".to_string();
        return id;
    }

    let family_name: Option<&'static str> = match key.as_str() {
        "gemini 4 neon" => Some("gemini-4-neon"),
        "neon" if is_orchestrator_wrapper => Some("gemini-4-neon"),
        "gemini 4 carbon" => Some("gemini-4-carbon"),
        "carbon" if is_orchestrator_wrapper => Some("gemini-4-carbon"),
        "gemini 4 argon" => Some("gemini-4-argon"),
        "argon" if is_orchestrator_wrapper => Some("gemini-4-argon"),
        "gemini 4 hydrogen" => Some("gemini-4-hydrogen"),
        "hydrogen" if is_orchestrator_wrapper => Some("gemini-4-hydrogen"),
        "gemini 3.1 pro" | "gemini 3 1 pro" => Some("gemini-3.1-pro"),
        "gemini 3 pro" => Some("gemini-3-pro"),
        "gemini 2.5 pro" | "gemini 2 5 pro" => Some("gemini-2.5-pro"),
        "gemini 3.8 flash" | "gemini 3 8 flash" => Some("gemini-3.8-flash"),
        "gemini 3.7 flash" | "gemini 3 7 flash" => Some("gemini-3.7-flash"),
        "gemini 3.6 flash" | "gemini 3 6 flash" => Some("gemini-3.6-flash"),
        "gemini 3.5 flash" | "gemini 3 5 flash" => Some("gemini-3.5-flash"),
        "gemini 3 flash" => Some("gemini-3-flash"),
        "gemini 2.5 flash" | "gemini 2 5 flash" => Some("gemini-2.5-flash"),
        "gemini 3.5 flash lite" | "gemini 3 5 flash lite" => Some("gemini-3.5-flash-lite"),
        "gemini 3.1 flash lite" | "gemini 3 1 flash lite" => Some("gemini-3.1-flash-lite"),
        "gemini 2.5 flash lite" | "gemini 2 5 flash lite" => Some("gemini-2.5-flash-lite"),
        "gemini 2.0 flash" | "gemini 2 0 flash" => Some("gemini-2.0-flash"),
        "model tier flash" => Some("model-tier-flash"),
        "model tier flash lite" => Some("model-tier-flash-lite"),
        "claude opus 5.5" | "claude opus 5 5" | "claude 5.5 opus" | "claude 5 5 opus" => {
            Some("claude-opus-5.5")
        }
        "claude opus 4.6" | "claude opus 4 6" | "claude 4.6 opus" | "claude 4 6 opus" => {
            Some("claude-opus-4.6")
        }
        "claude opus 4.5" | "claude opus 4 5" | "claude 4.5 opus" | "claude 4 5 opus" => {
            Some("claude-opus-4.5")
        }
        "claude opus 4" | "claude 4 opus" => Some("claude-opus-4"),
        "claude sonnet 4.6" | "claude sonnet 4 6" | "claude 4.6 sonnet" | "claude 4 6 sonnet" => {
            Some("claude-sonnet-4.6")
        }
        "claude sonnet 4.5" | "claude sonnet 4 5" | "claude 4.5 sonnet" | "claude 4 5 sonnet" => {
            Some("claude-sonnet-4.5")
        }
        "claude sonnet 4" | "claude 4 sonnet" => Some("claude-sonnet-4"),
        "claude sonnet 3.7" | "claude sonnet 3 7" | "claude 3.7 sonnet" | "claude 3 7 sonnet" => {
            Some("claude-sonnet-3.7")
        }
        "claude sonnet 3.5" | "claude sonnet 3 5" | "claude 3.5 sonnet" | "claude 3 5 sonnet" => {
            Some("claude-sonnet-3.5")
        }
        "claude haiku 4.5" | "claude haiku 4 5" | "claude 4.5 haiku" | "claude 4 5 haiku" => {
            Some("claude-haiku-4.5")
        }
        "claude haiku 3.5" | "claude haiku 3 5" | "claude 3.5 haiku" | "claude 3 5 haiku" => {
            Some("claude-haiku-3.5")
        }
        "gpt oss 120b" => Some("gpt-oss-120b"),
        "gpt 5.4" | "gpt 5 4" => Some("gpt-5.4"),
        "gpt 5.3" | "gpt 5 3" | "gpt 5.3 codex" => Some("gpt-5.3"),
        "gpt 5.2" | "gpt 5 2" | "gpt 5.2 codex" => Some("gpt-5.2"),
        "gpt 5.1" | "gpt 5 1" | "gpt 5.1 codex" => Some("gpt-5.1"),
        "gpt 5" | "gpt 5 codex" => Some("gpt-5"),
        "gpt 4.1" | "gpt 4 1" => Some("gpt-4.1"),
        "gpt 4o" => Some("gpt-4o"),
        "o3 pro" => Some("o3-pro"),
        "o3" => Some("o3"),
        "o4 mini" => Some("o4-mini"),
        "o3 mini" => Some("o3-mini"),
        "o1" => Some("o1"),
        _ => None,
    };

    let Some(spec) = family_name.and_then(find_family_spec) else {
        return ModelIdentity::unknown();
    };
    build_identity(spec, effort, is_orchestrator_wrapper, explicit_thinking)
}

fn parse_strict_opt(raw: Option<&str>) -> ModelIdentity {
    raw.map(parse_strict_model_identity)
        .unwrap_or_else(ModelIdentity::unknown)
}

/// Compares two model tiers within the same ecosystem (`tier_group`).
/// Returns `1` if `from` > `to` (downgrade), `-1` if `from` < `to` (upgrade), `0` if equal/incomparable.
pub fn compare_model_tier(from: &ModelIdentity, to: &ModelIdentity) -> i8 {
    if from.family == "unknown"
        || to.family == "unknown"
        || from.is_orchestrator_wrapper
        || to.is_orchestrator_wrapper
        || from.tier_group.is_none()
        || from.tier_group != to.tier_group
    {
        return 0;
    }
    let (Some(from_rank), Some(to_rank)) = (from.family_rank, to.family_rank) else {
        return 0;
    };
    if from.family != to.family {
        return if from_rank > to_rank {
            1
        } else if from_rank < to_rank {
            -1
        } else {
            0
        };
    }
    if from.effort == ModelEffort::Unspecified || to.effort == ModelEffort::Unspecified {
        return 0;
    }
    let rf = from.effort.rank();
    let rt = to.effort.rank();
    if rf > rt {
        1
    } else if rf < rt {
        -1
    } else {
        0
    }
}

pub fn identities_conflict(a: &ModelIdentity, b: &ModelIdentity) -> bool {
    if a.family == "unknown"
        || b.family == "unknown"
        || a.is_orchestrator_wrapper
        || b.is_orchestrator_wrapper
    {
        return false;
    }
    if a.family != b.family {
        return true;
    }
    a.effort != ModelEffort::Unspecified
        && b.effort != ModelEffort::Unspecified
        && a.effort != b.effort
}

pub fn resolve_model_identity_from_enum(
    enum_val: Option<i64>,
    known_enums: &HashMap<i64, String>,
) -> ModelIdentity {
    let Some(val) = enum_val else {
        return ModelIdentity::unknown();
    };
    let Some(label) = known_enums.get(&val) else {
        return ModelIdentity::unknown();
    };
    parse_strict_model_identity(label)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoutingSeverity {
    Hard,
    Suspected,
    Switch,
}

impl RoutingSeverity {
    fn priority(self) -> u8 {
        match self {
            Self::Hard => 3,
            Self::Suspected => 2,
            Self::Switch => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingEventKind {
    ModelFieldMismatch,
    ThinkingDropped,
    TransientDowngradeDip,
    TelemetryDrift,
    ModelSwitch,
}

impl RoutingEventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ModelFieldMismatch => "model_field_mismatch",
            Self::ThinkingDropped => "thinking_dropped",
            Self::TransientDowngradeDip => "transient_downgrade_dip",
            Self::TelemetryDrift => "telemetry_drift",
            Self::ModelSwitch => "model_switch",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RoutingHealthStatus {
    Ok,
    Suspected,
    Hard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingEvent {
    pub severity: RoutingSeverity,
    pub kind: RoutingEventKind,
    pub turn_index: usize,
    pub affected_turns: Vec<usize>,
    pub anchor_timestamp_ms: i64,
    pub model_key: String,
    pub summary_zh: String,
    pub summary_en: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail_zh: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail_en: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub with_cache_cliff: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suspected_target_model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRoutingHealth {
    pub status: RoutingHealthStatus,
    pub hard_count: usize,
    pub suspected_count: usize,
    pub switch_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_anomaly: Option<RoutingEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anomaly_event_keys: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_status: Option<RoutingHealthStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_hard_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_suspected_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_latest_anomaly: Option<RoutingEvent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unread_event_keys: Option<Vec<String>>,
    pub evidence_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardRoutingSummary {
    pub status: RoutingHealthStatus,
    pub hard_count: usize,
    pub suspected_count: usize,
    pub affected_session_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_session_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_anomaly: Option<RoutingEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldMismatchMatch {
    pub left_source: &'static str,
    pub left_label: String,
    pub right_source: &'static str,
    pub right_label: String,
}

pub fn detect_field_mismatch(
    evidence: &TurnTelemetryEvidence,
    known_enums: &HashMap<i64, String>,
) -> Option<FieldMismatchMatch> {
    if evidence.match_confidence == TelemetryMatchConfidence::Unmatched {
        return None;
    }

    let chat_id = resolve_model_identity_from_enum(evidence.chat_model_enum, known_enums);
    let usage_id = resolve_model_identity_from_enum(evidence.usage_model_enum, known_enums);
    let exec_id = resolve_model_identity_from_enum(evidence.execution_model_enum, known_enums);
    let raw_id = parse_strict_opt(evidence.raw_model_id.as_deref());
    let disp_id = parse_strict_opt(evidence.display_model_name.as_deref());
    let nominal_id = if evidence.match_confidence == TelemetryMatchConfidence::ExactUnique {
        parse_strict_model_identity(&evidence.nominal_model)
    } else {
        ModelIdentity::unknown()
    };

    let is_orchestrator_turn = chat_id.is_orchestrator_wrapper
        || nominal_id.is_orchestrator_wrapper
        || disp_id.is_orchestrator_wrapper;

    if identities_conflict(&chat_id, &usage_id) {
        return Some(FieldMismatchMatch {
            left_source: "chatEnum",
            left_label: chat_id.canonical_label,
            right_source: "usageEnum",
            right_label: usage_id.canonical_label,
        });
    }

    if !is_orchestrator_turn
        && identities_conflict(&chat_id, &exec_id)
        && compare_model_tier(&chat_id, &exec_id) != -1
    {
        return Some(FieldMismatchMatch {
            left_source: "chatEnum",
            left_label: chat_id.canonical_label,
            right_source: "execEnum",
            right_label: exec_id.canonical_label,
        });
    }

    if identities_conflict(&raw_id, &disp_id) {
        return Some(FieldMismatchMatch {
            left_source: "rawModelId",
            left_label: raw_id.canonical_label,
            right_source: "displayName",
            right_label: disp_id.canonical_label,
        });
    }

    if !is_orchestrator_turn {
        if identities_conflict(&raw_id, &chat_id) {
            return Some(FieldMismatchMatch {
                left_source: "rawModelId",
                left_label: raw_id.canonical_label,
                right_source: "chatEnum",
                right_label: chat_id.canonical_label,
            });
        }
        if identities_conflict(&disp_id, &chat_id) {
            return Some(FieldMismatchMatch {
                left_source: "displayName",
                left_label: disp_id.canonical_label,
                right_source: "chatEnum",
                right_label: chat_id.canonical_label,
            });
        }
        if identities_conflict(&raw_id, &usage_id) {
            return Some(FieldMismatchMatch {
                left_source: "rawModelId",
                left_label: raw_id.canonical_label,
                right_source: "usageEnum",
                right_label: usage_id.canonical_label,
            });
        }
    }

    if evidence.match_confidence == TelemetryMatchConfidence::ExactUnique && !is_orchestrator_turn {
        for (src, target) in [
            ("usageEnum", &usage_id),
            ("chatEnum", &chat_id),
            ("rawModelId", &raw_id),
            ("displayName", &disp_id),
        ] {
            if identities_conflict(&nominal_id, target) {
                return Some(FieldMismatchMatch {
                    left_source: "transcript",
                    left_label: nominal_id.canonical_label,
                    right_source: src,
                    right_label: target.canonical_label.clone(),
                });
            }
        }
    }

    None
}

fn format_field_source_label(source: &str, zh: bool) -> &str {
    match source {
        "chatEnum" => if zh { "请求模型" } else { "Requested model" },
        "usageEnum" => if zh { "计费模型" } else { "Billed model" },
        "execEnum" => if zh { "执行模型" } else { "Executed model" },
        "rawModelId" => if zh { "后端模型" } else { "Backend model" },
        "displayName" => if zh { "显示模型" } else { "Displayed model" },
        "transcript" => if zh { "日志模型" } else { "Transcript model" },
        other => other,
    }
}

pub fn build_field_mismatch_event(
    turn_index: usize,
    timestamp_ms: i64,
    mismatch: &FieldMismatchMatch,
    fallback_model_key: &str,
) -> RoutingEvent {
    let left_zh = format_field_source_label(mismatch.left_source, true);
    let right_zh = format_field_source_label(mismatch.right_source, true);
    let left_en = format_field_source_label(mismatch.left_source, false);
    let right_en = format_field_source_label(mismatch.right_source, false);
    RoutingEvent {
        severity: RoutingSeverity::Hard,
        kind: RoutingEventKind::ModelFieldMismatch,
        turn_index,
        affected_turns: vec![turn_index],
        anchor_timestamp_ms: timestamp_ms,
        model_key: fallback_model_key.to_string(),
        summary_zh: format!("模型不符：{} ≠ {}", mismatch.left_label, mismatch.right_label),
        summary_en: format!("Model mismatch: {} ≠ {}", mismatch.left_label, mismatch.right_label),
        detail_zh: Some(format!(
            "{left_zh}为 {}，{right_zh}为 {}",
            mismatch.left_label, mismatch.right_label
        )),
        detail_en: Some(format!(
            "{left_en} is {}, while {right_en} is {}",
            mismatch.left_label, mismatch.right_label
        )),
        with_cache_cliff: None,
        suspected_target_model: None,
    }
}

pub fn routing_event_key(conversation_id: &str, event: &RoutingEvent) -> String {
    format!(
        "v{ROUTING_RULE_VERSION}|{conversation_id}|{}|{}|{}",
        event.kind.as_str(),
        event.anchor_timestamp_ms,
        event.model_key
    )
}

fn sort_records_chronologically(records: &[TranscriptRecord]) -> Vec<&TranscriptRecord> {
    let mut indexed: Vec<(usize, &TranscriptRecord)> = records.iter().enumerate().collect();
    indexed.sort_by(|a, b| {
        a.1.timestamp_ms
            .cmp(&b.1.timestamp_ms)
            .then_with(|| a.0.cmp(&b.0))
    });
    indexed.into_iter().map(|(_, r)| r).collect()
}

fn detect_compaction_turn_set(ordered: &[&TranscriptRecord]) -> HashSet<usize> {
    let mut out = HashSet::new();
    let n = ordered.len();
    if n < 2 {
        return out;
    }
    let ctx: Vec<u64> = ordered
        .iter()
        .map(|r| r.input_tokens.saturating_add(r.cache_read_tokens))
        .collect();
    for i in 1..n {
        let prev = ctx[i - 1];
        let cur = ctx[i];
        let next = if i + 1 < n { ctx[i + 1] } else { cur };
        if prev >= COMPACTION_MIN_PREV_TOKENS
            && prev.saturating_sub(cur) >= COMPACTION_MIN_DROP_TOKENS
            && cur.saturating_mul(100) <= prev.saturating_mul(70)
            && next.saturating_mul(100) <= prev.saturating_mul(85)
        {
            out.insert(i + 1);
        }
    }
    out
}

fn nearest_rank_percentile(sorted_asc: &[f64], p: f64) -> f64 {
    let n = sorted_asc.len();
    if n == 0 {
        return 0.0;
    }
    let raw = ((n - 1) as f64 * p).floor();
    let idx = (raw as isize).clamp(0, (n - 1) as isize) as usize;
    sorted_asc[idx]
}

fn median3(a: f64, b: f64, c: f64) -> f64 {
    if a <= b {
        if b <= c {
            b
        } else if a <= c {
            c
        } else {
            a
        }
    } else if a <= c {
        a
    } else if b <= c {
        c
    } else {
        b
    }
}

fn resolve_effective_identity(
    rec: &TranscriptRecord,
    evidence: Option<&TurnTelemetryEvidence>,
    known_enums: &HashMap<i64, String>,
) -> ModelIdentity {
    let from_rec = parse_strict_model_identity(&rec.model);
    if from_rec.family != "unknown" && !from_rec.is_orchestrator_wrapper {
        return from_rec;
    }
    if let Some(ev) = evidence {
        let from_usage = resolve_model_identity_from_enum(ev.usage_model_enum, known_enums);
        if from_usage.family != "unknown" && !from_usage.is_orchestrator_wrapper {
            return from_usage;
        }
        let from_chat = resolve_model_identity_from_enum(ev.chat_model_enum, known_enums);
        if from_chat.family != "unknown" && !from_chat.is_orchestrator_wrapper {
            return from_chat;
        }
        let from_disp = parse_strict_opt(ev.display_model_name.as_deref());
        if from_disp.family != "unknown" && !from_disp.is_orchestrator_wrapper {
            return from_disp;
        }
        let from_raw = parse_strict_opt(ev.raw_model_id.as_deref());
        if from_raw.family != "unknown" && !from_raw.is_orchestrator_wrapper {
            return from_raw;
        }
    }
    from_rec
}

#[derive(Debug, Clone)]
struct BaselineSample {
    conversation_id: String,
    timestamp_ms: i64,
    value: f64,
}

#[derive(Debug, Default)]
struct BaselineSeries {
    samples: Vec<BaselineSample>,
    prev_other_idx: Vec<isize>,
}

impl BaselineSeries {
    fn push(&mut self, sample: BaselineSample) {
        let len = self.samples.len();
        if len == 0 {
            self.prev_other_idx.push(-1);
        } else if self.samples[len - 1].conversation_id != sample.conversation_id {
            self.prev_other_idx.push((len - 1) as isize);
        } else {
            self.prev_other_idx.push(self.prev_other_idx[len - 1]);
        }
        self.samples.push(sample);
    }

    fn find_eligible_end_index(&self, excluding_conversation_id: &str, before_timestamp_ms: i64) -> isize {
        let mut lo = 0usize;
        let mut hi = self.samples.len();
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.samples[mid].timestamp_ms < before_timestamp_ms {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut idx = lo as isize - 1;
        if idx >= 0 && self.samples[idx as usize].conversation_id == excluding_conversation_id {
            idx = self.prev_other_idx[idx as usize];
        }
        idx
    }

    fn collect_eligible_tail_values(
        &self,
        excluding_conversation_id: &str,
        end_idx: isize,
        limit: usize,
    ) -> Vec<f64> {
        let mut vals = Vec::new();
        let mut idx = end_idx;
        while idx >= 0 && vals.len() < limit {
            let s = &self.samples[idx as usize];
            if s.conversation_id == excluding_conversation_id {
                idx = self.prev_other_idx[idx as usize];
                continue;
            }
            vals.push(s.value);
            idx -= 1;
        }
        vals
    }
}

struct ModelBaselineBucket {
    identity: ModelIdentity,
    think_shares: BaselineSeries,
    tps: BaselineSeries,
    ttft: BaselineSeries,
}

#[derive(Debug, Clone, Default)]
pub struct ModelBaselineStats {
    pub think_p10: Option<f64>,
    pub think_p25: Option<f64>,
    pub think_p50: Option<f64>,
    pub think_count: usize,
    pub tps_p10: Option<f64>,
    pub tps_p50: Option<f64>,
    pub tps_p75: Option<f64>,
    pub tps_p90: Option<f64>,
    pub tps_count: usize,
    pub ttft_p10: Option<f64>,
    pub ttft_p25: Option<f64>,
    pub ttft_p50: Option<f64>,
    pub ttft_p90: Option<f64>,
    pub ttft_count: usize,
}

#[derive(Debug, Clone)]
pub struct BaselineQueryCache {
    baseline_key: String,
    excluding_conversation_id: String,
    think_end: isize,
    tps_end: isize,
    ttft_end: isize,
    stats: ModelBaselineStats,
}

pub struct ModelBaselineIndex {
    pub revision: String,
    pub identities: Vec<ModelIdentity>,
    buckets: HashMap<String, ModelBaselineBucket>,
}

impl ModelBaselineIndex {
    pub fn query(
        &self,
        baseline_key: &str,
        excluding_conversation_id: &str,
        before_timestamp_ms: i64,
        mut cache: Option<&mut Option<BaselineQueryCache>>,
    ) -> ModelBaselineStats {
        let Some(bucket) = self.buckets.get(baseline_key) else {
            return ModelBaselineStats::default();
        };

        let think_end = bucket
            .think_shares
            .find_eligible_end_index(excluding_conversation_id, before_timestamp_ms);
        let tps_end = bucket
            .tps
            .find_eligible_end_index(excluding_conversation_id, before_timestamp_ms);
        let ttft_end = bucket
            .ttft
            .find_eligible_end_index(excluding_conversation_id, before_timestamp_ms);

        if let Some(Some(hit)) = cache.as_deref() {
            if hit.baseline_key == baseline_key
                && hit.excluding_conversation_id == excluding_conversation_id
                && hit.think_end == think_end
                && hit.tps_end == tps_end
                && hit.ttft_end == ttft_end
            {
                return hit.stats.clone();
            }
        }

        let mut think_vals = bucket.think_shares.collect_eligible_tail_values(
            excluding_conversation_id,
            think_end,
            BASELINE_MAX_SAMPLES_PER_MODEL,
        );
        let mut tps_vals = bucket.tps.collect_eligible_tail_values(
            excluding_conversation_id,
            tps_end,
            BASELINE_MAX_SAMPLES_PER_MODEL,
        );
        let mut ttft_vals = bucket.ttft.collect_eligible_tail_values(
            excluding_conversation_id,
            ttft_end,
            BASELINE_MAX_SAMPLES_PER_MODEL,
        );

        let (think_p10, think_p25, think_p50) = if think_vals.len() >= BASELINE_MIN_SAMPLES {
            think_vals.sort_by(|a, b| a.total_cmp(b));
            (
                Some(nearest_rank_percentile(&think_vals, 0.1)),
                Some(nearest_rank_percentile(&think_vals, 0.25)),
                Some(nearest_rank_percentile(&think_vals, 0.5)),
            )
        } else {
            (None, None, None)
        };

        let (tps_p10, tps_p50, tps_p75, tps_p90) = if tps_vals.len() >= BASELINE_MIN_SAMPLES {
            tps_vals.sort_by(|a, b| a.total_cmp(b));
            (
                Some(nearest_rank_percentile(&tps_vals, 0.1)),
                Some(nearest_rank_percentile(&tps_vals, 0.5)),
                Some(nearest_rank_percentile(&tps_vals, 0.75)),
                Some(nearest_rank_percentile(&tps_vals, 0.9)),
            )
        } else {
            (None, None, None, None)
        };

        let (ttft_p10, ttft_p25, ttft_p50, ttft_p90) = if ttft_vals.len() >= BASELINE_MIN_SAMPLES {
            ttft_vals.sort_by(|a, b| a.total_cmp(b));
            (
                Some(nearest_rank_percentile(&ttft_vals, 0.1)),
                Some(nearest_rank_percentile(&ttft_vals, 0.25)),
                Some(nearest_rank_percentile(&ttft_vals, 0.5)),
                Some(nearest_rank_percentile(&ttft_vals, 0.9)),
            )
        } else {
            (None, None, None, None)
        };

        let stats = ModelBaselineStats {
            think_p10,
            think_p25,
            think_p50,
            think_count: think_vals.len(),
            tps_p10,
            tps_p50,
            tps_p75,
            tps_p90,
            tps_count: tps_vals.len(),
            ttft_p10,
            ttft_p25,
            ttft_p50,
            ttft_p90,
            ttft_count: ttft_vals.len(),
        };

        if let Some(slot) = cache.as_deref_mut() {
            *slot = Some(BaselineQueryCache {
                baseline_key: baseline_key.to_string(),
                excluding_conversation_id: excluding_conversation_id.to_string(),
                think_end,
                tps_end,
                ttft_end,
                stats: stats.clone(),
            });
        }
        stats
    }
}

pub fn build_model_baseline_index(
    all_records: &[TranscriptRecord],
    now_ms: i64,
    evidence_by_conversation_id: Option<&HashMap<String, HashMap<String, TurnTelemetryEvidence>>>,
    known_enums: &HashMap<i64, String>,
) -> ModelBaselineIndex {
    let cutoff_ms = now_ms - BASELINE_WINDOW_MS;
    let mut recent: Vec<&TranscriptRecord> = all_records
        .iter()
        .filter(|r| r.timestamp_ms >= cutoff_ms && r.timestamp_ms <= now_ms + 60_000)
        .collect();
    recent.sort_by_key(|r| r.timestamp_ms);

    let mut buckets: HashMap<String, ModelBaselineBucket> = HashMap::new();
    let mut sample_count_total = 0usize;

    for rec in recent {
        let ev = evidence_by_conversation_id
            .and_then(|m| m.get(&rec.conversation_id))
            .and_then(|m| m.get(&turn_evidence_key(rec)));
        let identity = resolve_effective_identity(rec, ev, known_enums);
        if identity.family == "unknown" || identity.is_orchestrator_wrapper {
            continue;
        }

        let out_tok = rec.output_tokens;
        let bucket = buckets
            .entry(identity.baseline_key.clone())
            .or_insert_with(|| ModelBaselineBucket {
                identity: identity.clone(),
                think_shares: BaselineSeries::default(),
                tps: BaselineSeries::default(),
                ttft: BaselineSeries::default(),
            });

        if out_tok >= 80 {
            if let Some(thinking) = rec.thinking_tokens.filter(|&v| v > 0 && v <= out_tok) {
                bucket.think_shares.push(BaselineSample {
                    conversation_id: rec.conversation_id.clone(),
                    timestamp_ms: rec.timestamp_ms,
                    value: thinking as f64 / out_tok as f64,
                });
                sample_count_total += 1;
            } else if ev.is_some_and(|e| e.thinking_state == ThinkingAccountingState::ExplicitZero) {
                bucket.think_shares.push(BaselineSample {
                    conversation_id: rec.conversation_id.clone(),
                    timestamp_ms: rec.timestamp_ms,
                    value: 0.0,
                });
                sample_count_total += 1;
            }
        }

        if out_tok >= 80 {
            if let Some(streaming_ms) = rec.streaming_ms.filter(|&ms| ms >= MIN_TPS_STREAMING_MS) {
                let rate = out_tok as f64 / (streaming_ms as f64 / 1000.0);
                if rate.is_finite() && rate > 0.0 && rate <= MAX_REALISTIC_TPS {
                    bucket.tps.push(BaselineSample {
                        conversation_id: rec.conversation_id.clone(),
                        timestamp_ms: rec.timestamp_ms,
                        value: rate,
                    });
                    sample_count_total += 1;
                }
            }
        }

        if let Some(ttft_ms) = rec.ttft_ms {
            bucket.ttft.push(BaselineSample {
                conversation_id: rec.conversation_id.clone(),
                timestamp_ms: rec.timestamp_ms,
                value: ttft_ms as f64,
            });
            sample_count_total += 1;
        }
    }

    let revision = format!(
        "v{ROUTING_RULE_VERSION}:m{}:s{sample_count_total}",
        buckets.len()
    );
    let mut identities: Vec<ModelIdentity> =
        buckets.values().map(|b| b.identity.clone()).collect();
    identities.sort_by(|a, b| a.baseline_key.cmp(&b.baseline_key));

    ModelBaselineIndex {
        revision,
        identities,
        buckets,
    }
}

#[derive(Debug, Clone)]
pub struct SessionRoutingAnalysis {
    pub health: SessionRoutingHealth,
    pub events: Vec<RoutingEvent>,
    pub events_by_turn: HashMap<usize, RoutingEvent>,
}

fn has_cache_cliff_around(
    ordered: &[&TranscriptRecord],
    compactions: &HashSet<usize>,
    start_idx: usize,
) -> bool {
    let lo = start_idx.saturating_sub(1).max(1);
    let hi = (start_idx + 1).min(ordered.len().saturating_sub(1));
    if lo > hi {
        return false;
    }
    for k in lo..=hi {
        if compactions.contains(&(k + 1)) {
            continue;
        }
        let prev = ordered[k - 1];
        let cur = ordered[k];
        let gap_ms = cur.timestamp_ms - prev.timestamp_ms;
        if !(0..=CACHE_CLIFF_MAX_GAP_MS).contains(&gap_ms) {
            continue;
        }
        let prev_ctx = prev.input_tokens.saturating_add(prev.cache_read_tokens);
        let cur_ctx = cur.input_tokens.saturating_add(cur.cache_read_tokens);
        if prev_ctx < 30_000 || (cur_ctx as f64) < (prev_ctx as f64) * 0.8 {
            continue;
        }
        let prev_hit = prev.cache_read_tokens as f64 / prev_ctx as f64;
        let cur_hit = cur.cache_read_tokens as f64 / cur_ctx as f64;
        if prev_hit >= 0.7 && cur_hit < 0.15 {
            return true;
        }
    }
    false
}

struct SuspectedTargetParams<'a> {
    current_identity: &'a ModelIdentity,
    base_think_p50: f64,
    base_tps_p50: Option<f64>,
    base_ttft_p50: Option<f64>,
    win_think: f64,
    win_tps: Option<f64>,
    win_ttft: Option<f64>,
    speed_spiked: bool,
    ttft_dropped: bool,
    baseline_index: &'a ModelBaselineIndex,
    conversation_id: &'a str,
    before_timestamp_ms: i64,
}

fn match_suspected_target_model(p: &SuspectedTargetParams<'_>) -> Option<String> {
    if !p.speed_spiked && !p.ttft_dropped {
        return None;
    }

    struct CandidateScore {
        label: String,
        score: f64,
        family_rank: i32,
    }

    let mut best_by_label: HashMap<String, CandidateScore> = HashMap::new();

    for cand in &p.baseline_index.identities {
        if cand.baseline_key == p.current_identity.baseline_key {
            continue;
        }
        if cand.family == "unknown" || cand.is_orchestrator_wrapper {
            continue;
        }
        if cand.tier_group != p.current_identity.tier_group {
            continue;
        }
        if compare_model_tier(p.current_identity, cand) != 1 {
            continue;
        }

        let cand_stats = p.baseline_index.query(
            &cand.baseline_key,
            p.conversation_id,
            p.before_timestamp_ms,
            None,
        );

        if p.speed_spiked {
            let (Some(win_tps), Some(base_tps_p50), Some(cand_tps_p50), Some(cand_tps_p10), Some(cand_tps_p90)) = (
                p.win_tps.filter(|&v| v > 0.0),
                p.base_tps_p50.filter(|&v| v > 0.0),
                cand_stats.tps_p50.filter(|&v| v > 0.0),
                cand_stats.tps_p10,
                cand_stats.tps_p90,
            ) else {
                continue;
            };
            if !(cand_tps_p50 > base_tps_p50 * 1.15) {
                continue;
            }
            if win_tps < cand_tps_p10 || win_tps > cand_tps_p90 {
                continue;
            }
            let dist_cand = (win_tps / cand_tps_p50).ln().abs();
            let dist_base = (win_tps / base_tps_p50).ln().abs();
            if !(dist_cand < dist_base * 0.65) {
                continue;
            }
        }

        if p.ttft_dropped {
            let (Some(win_ttft), Some(base_ttft_p50), Some(cand_ttft_p50), Some(cand_ttft_p10), Some(cand_ttft_p90)) = (
                p.win_ttft,
                p.base_ttft_p50,
                cand_stats.ttft_p50,
                cand_stats.ttft_p10,
                cand_stats.ttft_p90,
            ) else {
                continue;
            };
            if !(cand_ttft_p50 < base_ttft_p50 * 0.85) {
                continue;
            }
            if win_ttft < cand_ttft_p10 || win_ttft > cand_ttft_p90 {
                continue;
            }
            let dist_cand = ((win_ttft + 100.0) / (cand_ttft_p50 + 100.0)).ln().abs();
            let dist_base = ((win_ttft + 100.0) / (base_ttft_p50 + 100.0)).ln().abs();
            if !(dist_cand < dist_base * 0.65) {
                continue;
            }
        }

        if !p.ttft_dropped {
            if let (Some(win_ttft), Some(cand_ttft_p90)) = (p.win_ttft, cand_stats.ttft_p90) {
                if win_ttft > cand_ttft_p90 * 1.25 {
                    continue;
                }
            }
        }
        if !p.speed_spiked {
            if let (Some(win_tps), Some(cand_tps_p10), Some(cand_tps_p90)) =
                (p.win_tps, cand_stats.tps_p10, cand_stats.tps_p90)
            {
                if win_tps < cand_tps_p10 * 0.75 || win_tps > cand_tps_p90 * 1.25 {
                    continue;
                }
            }
        }
        if let (Some(cand_think_p25), Some(cand_think_p10)) =
            (cand_stats.think_p25, cand_stats.think_p10)
        {
            if cand_think_p25 > p.base_think_p50 * 1.1 && p.win_think < cand_think_p10 * 0.5 {
                continue;
            }
        }

        let mut weighted_sum = 0.0;
        let mut total_weight = 0.0;
        if let (Some(win_tps), Some(cand_tps_p50)) = (
            p.win_tps.filter(|&v| v > 0.0),
            cand_stats.tps_p50.filter(|&v| v > 0.0),
        ) {
            let w = if p.speed_spiked { 1.0 } else { 0.5 };
            weighted_sum += (win_tps / cand_tps_p50).ln().abs() * w;
            total_weight += w;
        }
        if let (Some(win_ttft), Some(cand_ttft_p50)) = (p.win_ttft, cand_stats.ttft_p50) {
            let w = if p.ttft_dropped { 1.0 } else { 0.5 };
            weighted_sum += ((win_ttft + 100.0) / (cand_ttft_p50 + 100.0)).ln().abs() * w;
            total_weight += w;
        }
        if let Some(cand_think_p50) = cand_stats.think_p50 {
            let w = 0.35;
            weighted_sum += (p.win_think - cand_think_p50).abs() * w;
            total_weight += w;
        }
        if total_weight <= 0.0 {
            continue;
        }
        let score = weighted_sum / total_weight;
        if score > 0.45 {
            continue;
        }

        let display_label = if cand.family != p.current_identity.family {
            find_family_spec(cand.family)
                .map(|s| s.label.to_string())
                .unwrap_or_else(|| cand.canonical_label.clone())
        } else {
            cand.canonical_label.clone()
        };

        let replace = match best_by_label.get(&display_label) {
            None => true,
            Some(existing) => score < existing.score,
        };
        if replace {
            best_by_label.insert(
                display_label.clone(),
                CandidateScore {
                    label: display_label,
                    score,
                    family_rank: cand.family_rank.unwrap_or(0),
                },
            );
        }
    }

    let mut ranked: Vec<CandidateScore> = best_by_label.into_values().collect();
    if ranked.is_empty() {
        return None;
    }
    ranked.sort_by(|a, b| {
        if (a.score - b.score).abs() >= 1e-9 {
            a.score.total_cmp(&b.score)
        } else if a.family_rank != b.family_rank {
            b.family_rank.cmp(&a.family_rank)
        } else {
            a.label.cmp(&b.label)
        }
    });

    let best = &ranked[0];
    if ranked.len() >= 2 {
        let second = &ranked[1];
        if second.score <= best.score * 1.15 && second.score - best.score < 0.08 {
            return None;
        }
    }
    Some(best.label.clone())
}

pub struct AnalyzeSessionRoutingParams<'a> {
    pub conversation_id: &'a str,
    pub records: &'a [TranscriptRecord],
    pub evidence_by_key: Option<&'a HashMap<String, TurnTelemetryEvidence>>,
    pub switch_signals_by_key: Option<&'a HashMap<String, TurnSwitchSignal>>,
    pub baseline_index: Option<&'a ModelBaselineIndex>,
    pub known_enums: &'a HashMap<i64, String>,
    pub evidence_revision: u64,
}

pub fn analyze_session_routing(params: AnalyzeSessionRoutingParams<'_>) -> SessionRoutingAnalysis {
    let rev_token = format!(
        "{}|{}",
        params.evidence_revision,
        params
            .baseline_index
            .map(|b| b.revision.as_str())
            .unwrap_or("0")
    );

    if params.records.is_empty() {
        return SessionRoutingAnalysis {
            health: SessionRoutingHealth {
                status: RoutingHealthStatus::Ok,
                hard_count: 0,
                suspected_count: 0,
                switch_count: 0,
                latest_anomaly: None,
                anomaly_event_keys: None,
                unread_status: None,
                unread_hard_count: None,
                unread_suspected_count: None,
                unread_latest_anomaly: None,
                unread_event_keys: None,
                evidence_revision: rev_token,
            },
            events: Vec::new(),
            events_by_turn: HashMap::new(),
        };
    }

    let ordered = sort_records_chronologically(params.records);
    let compactions = detect_compaction_turn_set(&ordered);
    let evidences: Vec<Option<&TurnTelemetryEvidence>> = ordered
        .iter()
        .map(|rec| {
            params
                .evidence_by_key
                .and_then(|m| m.get(&turn_evidence_key(rec)))
        })
        .collect();
    let switch_signals: Vec<Option<&TurnSwitchSignal>> = ordered
        .iter()
        .map(|rec| {
            params
                .switch_signals_by_key
                .and_then(|m| m.get(&turn_evidence_key(rec)))
        })
        .collect();

    let mut in_plan_mode_before = vec![false; ordered.len()];
    let mut plan_mode_active = false;
    for i in 0..ordered.len() {
        if let Some(sig) = switch_signals[i] {
            if sig.preceded_by_exit_plan_mode {
                plan_mode_active = false;
            }
            if sig.preceded_by_enter_plan_mode {
                plan_mode_active = true;
            }
        }
        in_plan_mode_before[i] = plan_mode_active;
        if let Some(sig) = switch_signals[i] {
            if sig.has_enter_plan_mode {
                plan_mode_active = true;
            }
            if sig.has_exit_plan_mode {
                plan_mode_active = false;
            }
        }
    }

    let identities: Vec<ModelIdentity> = ordered
        .iter()
        .enumerate()
        .map(|(i, rec)| resolve_effective_identity(rec, evidences[i], params.known_enums))
        .collect();

    let mut events: Vec<RoutingEvent> = Vec::new();
    let mut hard_turn_set: HashSet<usize> = HashSet::new();

    // 1. Hard anomaly: model_field_mismatch
    for i in 0..ordered.len() {
        let Some(ev) = evidences[i] else {
            continue;
        };
        if let Some(mismatch) = detect_field_mismatch(ev, params.known_enums) {
            let turn_index = i + 1;
            events.push(build_field_mismatch_event(
                turn_index,
                ordered[i].timestamp_ms,
                &mismatch,
                &identities[i].baseline_key,
            ));
            hard_turn_set.insert(turn_index);
        }
    }

    // 2. Hard anomaly: thinking_dropped
    let mut zero_streak_start: Option<usize> = None;
    let flush_zero_streak = |streak_start: &mut Option<usize>,
                             end_idx: usize,
                             ordered: &[&TranscriptRecord],
                             identities: &[ModelIdentity],
                             events: &mut Vec<RoutingEvent>,
                             hard_turn_set: &mut HashSet<usize>| {
        let Some(start) = *streak_start else {
            return;
        };
        if end_idx < start {
            *streak_start = None;
            return;
        }
        let len = end_idx - start + 1;
        let mut max_output = 0u64;
        for k in start..=end_idx {
            max_output = max_output.max(ordered[k].output_tokens);
        }
        if len >= 2 || max_output >= 200 {
            let mut affected = Vec::with_capacity(len);
            for k in start..=end_idx {
                affected.push(k + 1);
                hard_turn_set.insert(k + 1);
            }
            let first_out = ordered[start].output_tokens;
            let confirm_idx = if first_out >= 200 { start } else { start + 1 };
            let anchor = ordered[confirm_idx];
            let id = &identities[start];
            events.push(RoutingEvent {
                severity: RoutingSeverity::Hard,
                kind: RoutingEventKind::ThinkingDropped,
                turn_index: start + 1,
                affected_turns: affected,
                anchor_timestamp_ms: anchor.timestamp_ms,
                model_key: id.baseline_key.clone(),
                summary_zh: if len > 1 {
                    format!("连续 {len} 轮未思考（{}）", id.canonical_label)
                } else {
                    format!("长回复未思考（{}，输出 {max_output} tok）", id.canonical_label)
                },
                summary_en: if len > 1 {
                    format!("No thinking for {len} consecutive turns ({})", id.canonical_label)
                } else {
                    format!("No thinking on long reply ({}, {max_output} tok)", id.canonical_label)
                },
                detail_zh: Some(if len > 1 {
                    format!("思考量为 0，单轮最多输出 {max_output} tok")
                } else {
                    format!("思考量为 0，本次输出 {max_output} tok")
                }),
                detail_en: Some(if len > 1 {
                    format!("0 thinking tokens recorded (max output {max_output} tok)")
                } else {
                    format!("0 thinking tokens recorded (output {max_output} tok)")
                }),
                with_cache_cliff: None,
                suspected_target_model: None,
            });
        }
        *streak_start = None;
    };

    for i in 0..ordered.len() {
        let rec = ordered[i];
        let id = &identities[i];
        let ev = evidences[i];
        let qualifies = id.family != "unknown"
            && !id.is_orchestrator_wrapper
            && id.tier_group == Some("gemini")
            && id.is_reasoning_model
            && id.effort != ModelEffort::Low
            && ev.is_some_and(|e| {
                e.match_confidence == TelemetryMatchConfidence::ExactUnique
                    && e.thinking_state == ThinkingAccountingState::ExplicitZero
            })
            && rec.output_tokens >= 100;

        if !qualifies {
            if i > 0 {
                flush_zero_streak(
                    &mut zero_streak_start,
                    i - 1,
                    &ordered,
                    &identities,
                    &mut events,
                    &mut hard_turn_set,
                );
            } else {
                zero_streak_start = None;
            }
            continue;
        }
        if zero_streak_start.is_some() {
            let prev_rec = ordered[i - 1];
            let prev_id = &identities[i - 1];
            let gap_ms = rec.timestamp_ms - prev_rec.timestamp_ms;
            if prev_id.family != id.family
                || !(0..=MAX_CHAIN_GAP_MS).contains(&gap_ms)
                || compactions.contains(&(i + 1))
            {
                flush_zero_streak(
                    &mut zero_streak_start,
                    i - 1,
                    &ordered,
                    &identities,
                    &mut events,
                    &mut hard_turn_set,
                );
                zero_streak_start = Some(i);
            }
        } else {
            zero_streak_start = Some(i);
        }
    }
    if !ordered.is_empty() {
        flush_zero_streak(
            &mut zero_streak_start,
            ordered.len() - 1,
            &ordered,
            &identities,
            &mut events,
            &mut hard_turn_set,
        );
    }

    // 3. Hard anomaly: transient_downgrade_dip vs neutral model_switch
    struct ModelRun {
        start_idx: usize,
        end_idx: usize,
        identity: ModelIdentity,
        had_unknown_gap_before: bool,
        is_dip: bool,
        skip_switch: bool,
    }
    let mut runs: Vec<ModelRun> = Vec::new();
    let mut saw_unknown_gap = false;
    for (i, id) in identities.iter().enumerate() {
        if id.family == "unknown" || id.is_orchestrator_wrapper {
            saw_unknown_gap = true;
            continue;
        }
        let extend_prev = runs.last().is_some_and(|prev| {
            !saw_unknown_gap
                && prev.identity.family == id.family
                && prev.identity.effort == id.effort
        });
        if extend_prev {
            runs.last_mut().unwrap().end_idx = i;
        } else {
            runs.push(ModelRun {
                start_idx: i,
                end_idx: i,
                identity: id.clone(),
                had_unknown_gap_before: saw_unknown_gap,
                is_dip: false,
                skip_switch: false,
            });
            saw_unknown_gap = false;
        }
    }

    for m in 1..runs.len() {
        let cur_start = runs[m].start_idx;
        let cur_end = runs[m].end_idx;
        let cur_had_gap = runs[m].had_unknown_gap_before;
        let cur_identity = runs[m].identity.clone();
        let prev_identity = runs[m - 1].identity.clone();
        let next_info = if m + 1 < runs.len() {
            Some((
                runs[m + 1].start_idx,
                runs[m + 1].had_unknown_gap_before,
                runs[m + 1].identity.clone(),
            ))
        } else {
            None
        };
        let run_len = cur_end - cur_start + 1;

        let mut dip_within_window = false;
        if let Some((next_start, next_had_gap, ref next_identity)) = next_info {
            if !cur_had_gap
                && !next_had_gap
                && run_len <= 2
                && prev_identity.family == next_identity.family
                && prev_identity.effort == next_identity.effort
                && compare_model_tier(&prev_identity, &cur_identity) == 1
            {
                let cur_start_sig = switch_signals[cur_start];
                let next_start_sig = switch_signals[next_start];

                let entry_by_user = cur_start_sig.is_some_and(|s| s.preceded_by_user_input);
                let exit_by_user = next_start_sig.is_some_and(|s| s.preceded_by_user_input);
                let mut exit_by_plan_mode =
                    next_start_sig.is_some_and(|s| s.preceded_by_exit_plan_mode);
                if !exit_by_plan_mode {
                    for idx in cur_start..=cur_end {
                        let sig = switch_signals[idx];
                        if sig.is_some_and(|s| s.has_exit_plan_mode)
                            || (idx > cur_start
                                && sig.is_some_and(|s| s.preceded_by_exit_plan_mode)
                                && !in_plan_mode_before[idx])
                        {
                            exit_by_plan_mode = true;
                            break;
                        }
                    }
                }
                let entry_by_plan_mode = in_plan_mode_before[cur_start]
                    || cur_start_sig.is_some_and(|s| s.has_enter_plan_mode);

                let intentional_boundary =
                    (entry_by_user || entry_by_plan_mode) && (exit_by_user || exit_by_plan_mode);
                if !intentional_boundary {
                    dip_within_window = true;
                    for k in cur_start..=next_start {
                        let gap_ms = ordered[k].timestamp_ms - ordered[k - 1].timestamp_ms;
                        if !(0..=MAX_CHAIN_GAP_MS).contains(&gap_ms) {
                            dip_within_window = false;
                            break;
                        }
                    }
                }
            }
        }

        if dip_within_window {
            let next_start = runs[m + 1].start_idx;
            runs[m].is_dip = true;
            runs[m + 1].skip_switch = true;
            let mut affected = Vec::with_capacity(run_len);
            for k in cur_start..=cur_end {
                affected.push(k + 1);
                hard_turn_set.insert(k + 1);
            }
            let confirmed_ts = ordered[next_start].timestamp_ms;
            let turn_range_zh = if run_len > 1 {
                format!("{}–{}", cur_start + 1, cur_end + 1)
            } else {
                format!("{}", cur_start + 1)
            };
            events.push(RoutingEvent {
                severity: RoutingSeverity::Hard,
                kind: RoutingEventKind::TransientDowngradeDip,
                turn_index: cur_start + 1,
                affected_turns: affected,
                anchor_timestamp_ms: confirmed_ts,
                model_key: format!("{}->{}", prev_identity.baseline_key, cur_identity.baseline_key),
                summary_zh: format!(
                    "临时降级：{} → {}（{run_len} 轮后恢复）",
                    prev_identity.canonical_label, cur_identity.canonical_label
                ),
                summary_en: format!(
                    "Temporary downgrade: {} → {} ({run_len} turn{})",
                    prev_identity.canonical_label,
                    cur_identity.canonical_label,
                    if run_len > 1 { "s" } else { "" }
                ),
                detail_zh: Some(format!(
                    "第 {turn_range_zh} 轮短暂切到低档模型，随后恢复原模型"
                )),
                detail_en: Some(format!(
                    "Briefly dropped to a lower model on turn {turn_range_zh} before returning"
                )),
                with_cache_cliff: None,
                suspected_target_model: None,
            });
        } else if !runs[m].is_dip && !runs[m].skip_switch {
            let differs = cur_identity.family != prev_identity.family
                || (cur_identity.effort != ModelEffort::Unspecified
                    && prev_identity.effort != ModelEffort::Unspecified
                    && cur_identity.effort != prev_identity.effort);
            if differs {
                events.push(RoutingEvent {
                    severity: RoutingSeverity::Switch,
                    kind: RoutingEventKind::ModelSwitch,
                    turn_index: cur_start + 1,
                    affected_turns: vec![cur_start + 1],
                    anchor_timestamp_ms: ordered[cur_start].timestamp_ms,
                    model_key: format!(
                        "{}->{}",
                        prev_identity.baseline_key, cur_identity.baseline_key
                    ),
                    summary_zh: format!(
                        "切换模型：{} → {}",
                        prev_identity.canonical_label, cur_identity.canonical_label
                    ),
                    summary_en: format!(
                        "Switched model: {} → {}",
                        prev_identity.canonical_label, cur_identity.canonical_label
                    ),
                    detail_zh: None,
                    detail_en: None,
                    with_cache_cliff: None,
                    suspected_target_model: None,
                });
            }
        }
    }

    // 4. Suspected fingerprint: telemetry_drift
    if let Some(baseline_index) = params.baseline_index {
        struct DriftTurnInfo {
            idx: usize,
            think_tokens: u64,
            think_share: f64,
            tps: Option<f64>,
            ttft: Option<f64>,
        }
        struct DriftSummaryStats {
            win_think: f64,
            base_think_p50: f64,
            win_tps: Option<f64>,
            base_tps_p50: Option<f64>,
            win_ttft: Option<f64>,
            base_ttft_p50: Option<f64>,
            speed_spiked: bool,
            ttft_dropped: bool,
        }

        let flush_drift_run = |run: &[DriftTurnInfo],
                               identity: &ModelIdentity,
                               events: &mut Vec<RoutingEvent>| {
            if run.len() < 3 {
                return;
            }
            let mut merged_start: Option<usize> = None;
            let mut merged_end: usize = 0;
            let mut best_summary: Option<DriftSummaryStats> = None;

            let emit_merged = |merged_start: &mut Option<usize>,
                               merged_end: &mut usize,
                               best_summary: &mut Option<DriftSummaryStats>,
                               events: &mut Vec<RoutingEvent>| {
                let (Some(ms), Some(stats)) = (*merged_start, best_summary.take()) else {
                    *merged_start = None;
                    return;
                };
                if *merged_end < ms {
                    *merged_start = None;
                    return;
                }
                let first_info = &run[ms];
                let confirm_info = &run[(ms + 2).min(*merged_end)];
                let affected: Vec<usize> = (ms..=*merged_end).map(|k| run[k].idx + 1).collect();
                let with_cliff = has_cache_cliff_around(&ordered, &compactions, first_info.idx);
                let think_pct = (stats.win_think * 100.0).round() as i64;
                let base_think_pct = (stats.base_think_p50 * 100.0).round() as i64;
                let mut detail_zh = vec![format!("思考占比 {think_pct}%（平时 {base_think_pct}%）")];
                let mut detail_en =
                    vec![format!("thinking {think_pct}% (typical {base_think_pct}%)")];

                if stats.speed_spiked {
                    if let (Some(wt), Some(bt)) = (stats.win_tps, stats.base_tps_p50) {
                        detail_zh.push(format!(
                            "速度 {} tok/s（平时 {}）",
                            wt.round() as i64,
                            bt.round() as i64
                        ));
                        detail_en.push(format!(
                            "speed {} tok/s (typical {})",
                            wt.round() as i64,
                            bt.round() as i64
                        ));
                    }
                }
                if stats.ttft_dropped {
                    if let (Some(wf), Some(bf)) = (stats.win_ttft, stats.base_ttft_p50) {
                        detail_zh.push(format!("首字 {:.1}s（平时 {:.1}s）", wf / 1000.0, bf / 1000.0));
                        detail_en.push(format!("TTFT {:.1}s (typical {:.1}s)", wf / 1000.0, bf / 1000.0));
                    }
                }
                if with_cliff {
                    detail_zh.push("缓存突然失效".to_string());
                    detail_en.push("cache dropped".to_string());
                }

                let suspected_target_model = match_suspected_target_model(&SuspectedTargetParams {
                    current_identity: identity,
                    base_think_p50: stats.base_think_p50,
                    base_tps_p50: stats.base_tps_p50,
                    base_ttft_p50: stats.base_ttft_p50,
                    win_think: stats.win_think,
                    win_tps: stats.win_tps,
                    win_ttft: stats.win_ttft,
                    speed_spiked: stats.speed_spiked,
                    ttft_dropped: stats.ttft_dropped,
                    baseline_index,
                    conversation_id: params.conversation_id,
                    before_timestamp_ms: ordered[first_info.idx].timestamp_ms,
                });

                let summary_zh = if let Some(ref target) = suspected_target_model {
                    format!(
                        "{} 连续 {} 轮表现接近 {target}",
                        identity.canonical_label,
                        affected.len()
                    )
                } else {
                    format!(
                        "连续 {} 轮与 {} 平时表现不符",
                        affected.len(),
                        identity.canonical_label
                    )
                };
                let summary_en = if let Some(ref target) = suspected_target_model {
                    format!(
                        "{} behaved like {target} for {} turns",
                        identity.canonical_label,
                        affected.len()
                    )
                } else {
                    format!(
                        "{} turns diverged from typical {} behavior",
                        affected.len(),
                        identity.canonical_label
                    )
                };

                events.push(RoutingEvent {
                    severity: RoutingSeverity::Suspected,
                    kind: RoutingEventKind::TelemetryDrift,
                    turn_index: first_info.idx + 1,
                    affected_turns: affected,
                    anchor_timestamp_ms: ordered[confirm_info.idx].timestamp_ms,
                    model_key: identity.baseline_key.clone(),
                    summary_zh,
                    summary_en,
                    detail_zh: Some(detail_zh.join(" · ")),
                    detail_en: Some(detail_en.join(" · ")),
                    with_cache_cliff: if with_cliff { Some(true) } else { None },
                    suspected_target_model,
                });

                *merged_start = None;
                *merged_end = 0;
            };

            let mut query_cache: Option<BaselineQueryCache> = None;
            for w in 0..(run.len() - 2) {
                let a = &run[w];
                let b = &run[w + 1];
                let c = &run[w + 2];
                let max_think = a.think_share.max(b.think_share).max(c.think_share);
                if max_think >= 0.2
                    || a.think_tokens >= DRIFT_MAX_THINKING_TOKENS
                    || b.think_tokens >= DRIFT_MAX_THINKING_TOKENS
                    || c.think_tokens >= DRIFT_MAX_THINKING_TOKENS
                {
                    continue;
                }

                let baseline = baseline_index.query(
                    &identity.baseline_key,
                    params.conversation_id,
                    ordered[a.idx].timestamp_ms,
                    Some(&mut query_cache),
                );
                let (Some(think_p25), Some(think_p50)) = (baseline.think_p25, baseline.think_p50)
                else {
                    continue;
                };
                if baseline.tps_p75.is_none() && baseline.ttft_p25.is_none() {
                    continue;
                }

                let think_threshold = (think_p25 * 0.55).min(0.2);
                if !(max_think < think_threshold) {
                    continue;
                }
                let win_think = median3(a.think_share, b.think_share, c.think_share);

                let win_tps = match (a.tps, b.tps, c.tps) {
                    (Some(ta), Some(tb), Some(tc)) => Some(median3(ta, tb, tc)),
                    _ => None,
                };
                let speed_spiked = baseline
                    .tps_p75
                    .zip(win_tps)
                    .is_some_and(|(p75, wt)| wt > p75 * 1.35);

                let win_ttft = match (a.ttft, b.ttft, c.ttft) {
                    (Some(fa), Some(fb), Some(fc)) => Some(median3(fa, fb, fc)),
                    _ => None,
                };
                let ttft_dropped = baseline
                    .ttft_p25
                    .zip(win_ttft)
                    .is_some_and(|(p25, wf)| wf < p25 * 0.6);

                if speed_spiked || ttft_dropped {
                    let make_stats = || DriftSummaryStats {
                        win_think,
                        base_think_p50: think_p50,
                        win_tps,
                        base_tps_p50: baseline.tps_p50,
                        win_ttft,
                        base_ttft_p50: baseline.ttft_p50,
                        speed_spiked,
                        ttft_dropped,
                    };
                    match merged_start {
                        None => {
                            merged_start = Some(w);
                            merged_end = w + 2;
                            best_summary = Some(make_stats());
                        }
                        Some(_) if w <= merged_end + 1 => {
                            merged_end = merged_end.max(w + 2);
                        }
                        Some(_) => {
                            emit_merged(&mut merged_start, &mut merged_end, &mut best_summary, events);
                            merged_start = Some(w);
                            merged_end = w + 2;
                            best_summary = Some(make_stats());
                        }
                    }
                }
            }
            emit_merged(&mut merged_start, &mut merged_end, &mut best_summary, events);
        };

        let mut cur_run: Vec<DriftTurnInfo> = Vec::new();
        let mut cur_identity: Option<ModelIdentity> = None;
        for i in 0..ordered.len() {
            let rec = ordered[i];
            let id = &identities[i];
            let ev = evidences[i];
            let out_tok = rec.output_tokens;
            let has_known_thinking = rec
                .thinking_tokens
                .is_some_and(|v| v > 0 && v <= out_tok)
                || ev.is_some_and(|e| e.thinking_state == ThinkingAccountingState::ExplicitZero);
            let qualifies = !hard_turn_set.contains(&(i + 1))
                && id.family != "unknown"
                && !id.is_orchestrator_wrapper
                && id.tier_group == Some("gemini")
                && id.is_reasoning_model
                && out_tok >= 80
                && has_known_thinking;

            if !qualifies {
                if let Some(ref cid) = cur_identity {
                    flush_drift_run(&cur_run, cid, &mut events);
                }
                cur_run.clear();
                cur_identity = None;
                continue;
            }

            if let (Some(prev), Some(cid)) = (cur_run.last(), cur_identity.as_ref()) {
                let gap_ms = rec.timestamp_ms - ordered[prev.idx].timestamp_ms;
                if prev.idx != i - 1
                    || cid.baseline_key != id.baseline_key
                    || !(0..=MAX_CHAIN_GAP_MS).contains(&gap_ms)
                    || compactions.contains(&(i + 1))
                {
                    flush_drift_run(&cur_run, cid, &mut events);
                    cur_run.clear();
                }
            }

            let think_tok = rec.thinking_tokens.unwrap_or(0);
            let tps = rec
                .streaming_ms
                .filter(|&ms| ms >= MIN_TPS_STREAMING_MS)
                .and_then(|ms| {
                    let r = out_tok as f64 / (ms as f64 / 1000.0);
                    if r.is_finite() && r > 0.0 && r <= MAX_REALISTIC_TPS {
                        Some(r)
                    } else {
                        None
                    }
                });
            let ttft = rec.ttft_ms.map(|v| v as f64);

            cur_identity = Some(id.clone());
            cur_run.push(DriftTurnInfo {
                idx: i,
                think_tokens: think_tok,
                think_share: think_tok as f64 / out_tok as f64,
                tps,
                ttft,
            });
        }
        if let Some(ref cid) = cur_identity {
            flush_drift_run(&cur_run, cid, &mut events);
        }
    }

    events.sort_by(|a, b| {
        a.turn_index
            .cmp(&b.turn_index)
            .then_with(|| b.severity.priority().cmp(&a.severity.priority()))
    });

    let mut events_by_turn: HashMap<usize, RoutingEvent> = HashMap::new();
    let mut hard_count = 0usize;
    let mut suspected_count = 0usize;
    let mut switch_count = 0usize;
    let mut latest_hard: Option<RoutingEvent> = None;
    let mut latest_suspected: Option<RoutingEvent> = None;

    for ev in &events {
        match ev.severity {
            RoutingSeverity::Hard => {
                hard_count += 1;
                let replace = latest_hard.as_ref().is_none_or(|cur| {
                    ev.anchor_timestamp_ms > cur.anchor_timestamp_ms
                        || (ev.anchor_timestamp_ms == cur.anchor_timestamp_ms
                            && ev.turn_index >= cur.turn_index)
                });
                if replace {
                    latest_hard = Some(ev.clone());
                }
            }
            RoutingSeverity::Suspected => {
                suspected_count += 1;
                let replace = latest_suspected.as_ref().is_none_or(|cur| {
                    ev.anchor_timestamp_ms > cur.anchor_timestamp_ms
                        || (ev.anchor_timestamp_ms == cur.anchor_timestamp_ms
                            && ev.turn_index >= cur.turn_index)
                });
                if replace {
                    latest_suspected = Some(ev.clone());
                }
            }
            RoutingSeverity::Switch => {
                switch_count += 1;
            }
        }

        for &t in &ev.affected_turns {
            let replace = events_by_turn
                .get(&t)
                .is_none_or(|ex| ev.severity.priority() > ex.severity.priority());
            if replace {
                events_by_turn.insert(t, ev.clone());
            }
        }
    }

    let status = if hard_count > 0 {
        RoutingHealthStatus::Hard
    } else if suspected_count > 0 {
        RoutingHealthStatus::Suspected
    } else {
        RoutingHealthStatus::Ok
    };
    let latest_anomaly = latest_hard.or(latest_suspected);

    let mut anomaly_event_keys = Vec::new();
    let mut seen_keys = HashSet::new();
    for ev in &events {
        if !matches!(ev.severity, RoutingSeverity::Hard | RoutingSeverity::Suspected) {
            continue;
        }
        let key = routing_event_key(params.conversation_id, ev);
        if seen_keys.insert(key.clone()) {
            anomaly_event_keys.push(key);
        }
    }

    SessionRoutingAnalysis {
        health: SessionRoutingHealth {
            status,
            hard_count,
            suspected_count,
            switch_count,
            latest_anomaly,
            anomaly_event_keys: if anomaly_event_keys.is_empty() {
                None
            } else {
                Some(anomaly_event_keys)
            },
            unread_status: None,
            unread_hard_count: None,
            unread_suspected_count: None,
            unread_latest_anomaly: None,
            unread_event_keys: None,
            evidence_revision: rev_token,
        },
        events,
        events_by_turn,
    }
}

pub fn apply_session_routing_read_keys(
    conversation_id: &str,
    analysis: &SessionRoutingAnalysis,
    read_event_keys: Option<&HashSet<String>>,
) -> SessionRoutingHealth {
    let base = &analysis.health;
    let Some(read_keys) = read_event_keys.filter(|s| !s.is_empty()) else {
        return base.clone();
    };
    if base.status == RoutingHealthStatus::Ok {
        return base.clone();
    }

    let mut unread_hard_count = 0usize;
    let mut unread_suspected_count = 0usize;
    let mut latest_unread_hard: Option<RoutingEvent> = None;
    let mut latest_unread_suspected: Option<RoutingEvent> = None;
    let mut unread_event_keys = Vec::new();
    let mut seen_unread = HashSet::new();

    for ev in &analysis.events {
        if !matches!(ev.severity, RoutingSeverity::Hard | RoutingSeverity::Suspected) {
            continue;
        }
        let key = routing_event_key(conversation_id, ev);
        if read_keys.contains(&key) {
            continue;
        }
        if seen_unread.insert(key.clone()) {
            unread_event_keys.push(key);
        }
        if ev.severity == RoutingSeverity::Hard {
            unread_hard_count += 1;
            let replace = latest_unread_hard.as_ref().is_none_or(|cur| {
                ev.anchor_timestamp_ms > cur.anchor_timestamp_ms
                    || (ev.anchor_timestamp_ms == cur.anchor_timestamp_ms
                        && ev.turn_index >= cur.turn_index)
            });
            if replace {
                latest_unread_hard = Some(ev.clone());
            }
        } else {
            unread_suspected_count += 1;
            let replace = latest_unread_suspected.as_ref().is_none_or(|cur| {
                ev.anchor_timestamp_ms > cur.anchor_timestamp_ms
                    || (ev.anchor_timestamp_ms == cur.anchor_timestamp_ms
                        && ev.turn_index >= cur.turn_index)
            });
            if replace {
                latest_unread_suspected = Some(ev.clone());
            }
        }
    }

    let unread_status = if unread_hard_count > 0 {
        RoutingHealthStatus::Hard
    } else if unread_suspected_count > 0 {
        RoutingHealthStatus::Suspected
    } else {
        RoutingHealthStatus::Ok
    };
    let unread_latest_anomaly = latest_unread_hard.or(latest_unread_suspected);

    let mut out = base.clone();
    out.unread_status = Some(unread_status);
    out.unread_hard_count = Some(unread_hard_count);
    out.unread_suspected_count = Some(unread_suspected_count);
    out.unread_latest_anomaly = unread_latest_anomaly;
    out.unread_event_keys = Some(unread_event_keys);
    out
}

pub struct DashboardRoutingSessionInput<'a> {
    pub conversation_id: &'a str,
    pub title: &'a str,
    pub last_updated_ms: i64,
    pub health: Option<&'a SessionRoutingHealth>,
}

pub fn summarize_dashboard_routing(
    sessions: &[DashboardRoutingSessionInput<'_>],
    now_ms: i64,
) -> DashboardRoutingSummary {
    let cutoff_ms = now_ms - SUMMARY_RECENT_WINDOW_MS;
    let mut hard_count = 0usize;
    let mut suspected_count = 0usize;
    let mut affected_session_count = 0usize;
    let mut best_session: Option<(String, String, RoutingEvent)> = None;

    for s in sessions {
        let Some(h) = s.health else {
            continue;
        };
        if h.status == RoutingHealthStatus::Ok || s.last_updated_ms < cutoff_ms {
            continue;
        }
        hard_count += h.hard_count;
        suspected_count += h.suspected_count;
        affected_session_count += 1;
        if let Some(ref cand) = h.latest_anomaly {
            let replace = match best_session {
                None => true,
                Some((_, _, ref cur)) => {
                    cand.severity.priority() > cur.severity.priority()
                        || (cand.severity.priority() == cur.severity.priority()
                            && cand.anchor_timestamp_ms > cur.anchor_timestamp_ms)
                }
            };
            if replace {
                best_session = Some((
                    s.conversation_id.to_string(),
                    s.title.to_string(),
                    cand.clone(),
                ));
            }
        }
    }

    let status = if hard_count > 0 {
        RoutingHealthStatus::Hard
    } else if suspected_count > 0 {
        RoutingHealthStatus::Suspected
    } else {
        RoutingHealthStatus::Ok
    };

    let (latest_session_id, latest_session_title, latest_anomaly) = match best_session {
        Some((id, title, anomaly)) => (Some(id), Some(title), Some(anomaly)),
        None => (None, None, None),
    };

    DashboardRoutingSummary {
        status,
        hard_count,
        suspected_count,
        affected_session_count,
        latest_session_id,
        latest_session_title,
        latest_anomaly,
    }
}

// =========================================================================
// Read Alerts Persistence Store (`usage-monitor-read-alerts-v1.json`)
// =========================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadAlertsFile {
    version: u32,
    updated_at: String,
    read_keys: HashMap<String, i64>,
}

fn validate_read_alerts_file(raw: &serde_json::Value) -> Option<ReadAlertsFile> {
    let obj = raw.as_object()?;
    if obj.get("version")?.as_u64()? != 1 {
        return None;
    }
    let map = obj.get("readKeys")?.as_object()?;
    let mut read_keys = HashMap::new();
    for (k, v) in map {
        if k.is_empty() || k.len() > 256 {
            continue;
        }
        if let Some(ts) = v.as_i64() {
            read_keys.insert(k.clone(), ts);
        }
    }
    let updated_at = obj
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    Some(ReadAlertsFile {
        version: 1,
        updated_at,
        read_keys,
    })
}

pub struct ReadAlertsStore {
    pub file_path: PathBuf,
    entries: HashMap<String, i64>,
    loaded: bool,
    read_only_future_version: bool,
}

impl ReadAlertsStore {
    pub fn new(file_path: PathBuf) -> Self {
        Self {
            file_path,
            entries: HashMap::new(),
            loaded: false,
            read_only_future_version: false,
        }
    }

    pub fn snapshot(&mut self, now_ms: i64) -> HashSet<String> {
        self.ensure_loaded(now_ms);
        self.prune_expired(now_ms);
        self.entries.keys().cloned().collect()
    }

    pub fn mark_read(&mut self, keys: &[String], now_ms: i64) -> HashSet<String> {
        let can_persist = self.ensure_loaded(now_ms);
        let mut dirty = self.prune_expired(now_ms);

        for key in keys {
            let trimmed = key.trim();
            if trimmed.is_empty() || trimmed.len() > 256 {
                continue;
            }
            if !self.entries.contains_key(trimmed) {
                self.entries.insert(trimmed.to_string(), now_ms);
                dirty = true;
            }
        }

        if self.entries.len() > READ_ALERTS_MAX_ENTRIES {
            let mut pairs: Vec<(String, i64)> = self
                .entries
                .iter()
                .map(|(k, &v)| (k.clone(), v))
                .collect();
            pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            pairs.truncate(READ_ALERTS_MAX_ENTRIES);
            self.entries = pairs.into_iter().collect();
            dirty = true;
        }

        if dirty && can_persist && !self.read_only_future_version {
            self.persist(now_ms);
        }

        self.entries.keys().cloned().collect()
    }

    fn ensure_loaded(&mut self, now_ms: i64) -> bool {
        if self.loaded {
            return !self.read_only_future_version;
        }
        match load_versioned_json(
            &self.file_path,
            1,
            validate_read_alerts_file,
            now_ms,
            2 * 1024 * 1024,
            false,
        ) {
            VersionedLoadResult::Unreadable => return false,
            VersionedLoadResult::FutureVersion => {
                self.read_only_future_version = true;
                self.loaded = true;
                return false;
            }
            VersionedLoadResult::Loaded(data) => {
                self.entries = data.read_keys;
            }
            VersionedLoadResult::Empty => {}
        }
        self.loaded = true;
        true
    }

    fn prune_expired(&mut self, now_ms: i64) -> bool {
        let cutoff = now_ms - READ_ALERTS_TTL_MS;
        let before = self.entries.len();
        self.entries.retain(|_, ts| *ts >= cutoff);
        self.entries.len() != before
    }

    fn persist(&self, now_ms: i64) {
        let dt = DateTime::<Utc>::from_timestamp_millis(now_ms).unwrap_or_else(Utc::now);
        let payload = ReadAlertsFile {
            version: 1,
            updated_at: dt.to_rfc3339(),
            read_keys: self.entries.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec(&payload) {
            let _ = save_private_file_atomic(&self.file_path, &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pricing::known_model_enums;

    const ROUTING_FIXTURES_JSON: &str =
        include_str!("../../../../shared/routing-anomaly-fixtures.json");

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SharedFixtures {
        identity_cases: Vec<IdentityCase>,
        tier_compare_cases: Vec<TierCompareCase>,
        field_mismatch_cases: Vec<FieldMismatchCase>,
        session_cases: Vec<SessionCase>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct IdentityCase {
        input: String,
        family: String,
        effort: String,
        is_orchestrator_wrapper: bool,
        is_reasoning_model: bool,
        tier_group: Option<String>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct TierCompareCase {
        from: String,
        to: String,
        expected: i8,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct FieldMismatchCase {
        name: String,
        nominal_model: String,
        match_confidence: TelemetryMatchConfidence,
        chat_model_enum: Option<i64>,
        usage_model_enum: Option<i64>,
        execution_model_enum: Option<i64>,
        raw_model_id: Option<String>,
        display_model_name: Option<String>,
        expect_conflict: bool,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SessionTurnFixture {
        offset_sec: i64,
        model: String,
        input: u64,
        cache: u64,
        output: u64,
        thinking: Option<u64>,
        ttft_ms: Option<u64>,
        streaming_ms: Option<u64>,
        thinking_state: Option<ThinkingAccountingState>,
        match_confidence: Option<TelemetryMatchConfidence>,
        #[serde(default)]
        preceded_by_user_input: bool,
        #[serde(default)]
        has_enter_plan_mode: bool,
        #[serde(default)]
        has_exit_plan_mode: bool,
        #[serde(default)]
        preceded_by_enter_plan_mode: bool,
        #[serde(default)]
        preceded_by_exit_plan_mode: bool,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct SessionCase {
        name: String,
        baseline_count: usize,
        #[serde(default)]
        baseline_in_future: bool,
        turns: Vec<SessionTurnFixture>,
        expect_status: RoutingHealthStatus,
        expect_kinds: Vec<String>,
        expect_hard_count: usize,
        expect_suspected_count: usize,
        expect_switch_count: usize,
        expect_with_cache_cliff: Option<bool>,
        expect_anchor_offset_sec: Option<i64>,
    }

    #[test]
    fn shared_routing_anomaly_fixtures_pass_100_percent() {
        let fixtures: SharedFixtures =
            serde_json::from_str(ROUTING_FIXTURES_JSON).expect("valid routing fixtures JSON");
        let enums = known_model_enums();

        for c in &fixtures.identity_cases {
            let id = parse_strict_model_identity(&c.input);
            assert_eq!(id.family, c.family, "family mismatch for {:?}", c.input);
            assert_eq!(
                id.effort.as_str(),
                c.effort,
                "effort mismatch for {:?}",
                c.input
            );
            assert_eq!(
                id.is_orchestrator_wrapper, c.is_orchestrator_wrapper,
                "orchestrator mismatch for {:?}",
                c.input
            );
            assert_eq!(
                id.is_reasoning_model, c.is_reasoning_model,
                "reasoning mismatch for {:?}",
                c.input
            );
            assert_eq!(
                id.tier_group,
                c.tier_group.as_deref(),
                "tierGroup mismatch for {:?}",
                c.input
            );
        }

        for c in &fixtures.tier_compare_cases {
            let got = compare_model_tier(
                &parse_strict_model_identity(&c.from),
                &parse_strict_model_identity(&c.to),
            );
            assert_eq!(got, c.expected, "tierCompare {} vs {}", c.from, c.to);
        }

        for c in &fixtures.field_mismatch_cases {
            let ev = TurnTelemetryEvidence {
                db_row_idx: None,
                match_confidence: c.match_confidence,
                nominal_model: c.nominal_model.clone(),
                thinking_state: ThinkingAccountingState::Positive,
                thinking_tokens: None,
                chat_model_enum: c.chat_model_enum,
                usage_model_enum: c.usage_model_enum,
                execution_model_enum: c.execution_model_enum,
                raw_model_id: c.raw_model_id.clone(),
                display_model_name: c.display_model_name.clone(),
            };
            let matched = detect_field_mismatch(&ev, enums).is_some();
            assert_eq!(matched, c.expect_conflict, "fieldMismatch: {}", c.name);
        }

        let base_ts: i64 = DateTime::parse_from_rfc3339("2026-12-13T10:00:00.000Z")
            .unwrap()
            .timestamp_millis();
        let now_ms = base_ts + 3600 * 1000;

        for c in &fixtures.session_cases {
            let mut all_records: Vec<TranscriptRecord> = Vec::new();
            let mut all_evidence: HashMap<String, HashMap<String, TurnTelemetryEvidence>> =
                HashMap::new();

            if c.baseline_count > 0 {
                let mut base_ev = HashMap::new();
                for i in 0..c.baseline_count {
                    let ts = if c.baseline_in_future {
                        base_ts + ((i + 1) as i64) * 60_000 + 300_000
                    } else {
                        base_ts - ((c.baseline_count - i + 5) as i64) * 60_000
                    };
                    let rec = TranscriptRecord {
                        conversation_id: "baseline-conv".to_string(),
                        timestamp_ms: ts,
                        model: "gemini-4-neon-xhigh".to_string(),
                        input_tokens: 2000,
                        cache_read_tokens: 45000,
                        output_tokens: 300,
                        thinking_tokens: Some(150),
                        ttft_ms: Some(5000),
                        streaming_ms: Some(1500),
                    };
                    base_ev.insert(
                        turn_evidence_key(&rec),
                        TurnTelemetryEvidence {
                            db_row_idx: None,
                            match_confidence: TelemetryMatchConfidence::ExactUnique,
                            nominal_model: rec.model.clone(),
                            thinking_state: ThinkingAccountingState::Positive,
                            thinking_tokens: Some(150),
                            chat_model_enum: None,
                            usage_model_enum: None,
                            execution_model_enum: None,
                            raw_model_id: None,
                            display_model_name: None,
                        },
                    );
                    all_records.push(rec);
                }
                all_evidence.insert("baseline-conv".to_string(), base_ev);
            }

            let mut session_records: Vec<TranscriptRecord> = Vec::new();
            let mut session_ev: HashMap<String, TurnTelemetryEvidence> = HashMap::new();
            let mut session_signals: HashMap<String, TurnSwitchSignal> = HashMap::new();

            for t in &c.turns {
                let rec = TranscriptRecord {
                    conversation_id: "target-conv".to_string(),
                    timestamp_ms: base_ts + t.offset_sec * 1000,
                    model: t.model.clone(),
                    input_tokens: t.input,
                    cache_read_tokens: t.cache,
                    output_tokens: t.output,
                    thinking_tokens: t.thinking,
                    ttft_ms: t.ttft_ms,
                    streaming_ms: t.streaming_ms,
                };
                let key = turn_evidence_key(&rec);
                session_ev.insert(
                    key.clone(),
                    TurnTelemetryEvidence {
                        db_row_idx: None,
                        match_confidence: t
                            .match_confidence
                            .unwrap_or(TelemetryMatchConfidence::ExactUnique),
                        nominal_model: rec.model.clone(),
                        thinking_state: t
                            .thinking_state
                            .unwrap_or(ThinkingAccountingState::Unknown),
                        thinking_tokens: t.thinking,
                        chat_model_enum: None,
                        usage_model_enum: None,
                        execution_model_enum: None,
                        raw_model_id: None,
                        display_model_name: None,
                    },
                );
                if t.preceded_by_user_input
                    || t.has_enter_plan_mode
                    || t.has_exit_plan_mode
                    || t.preceded_by_enter_plan_mode
                    || t.preceded_by_exit_plan_mode
                {
                    session_signals.insert(
                        key,
                        TurnSwitchSignal {
                            preceded_by_user_input: t.preceded_by_user_input,
                            has_enter_plan_mode: t.has_enter_plan_mode,
                            has_exit_plan_mode: t.has_exit_plan_mode,
                            preceded_by_enter_plan_mode: t.preceded_by_enter_plan_mode,
                            preceded_by_exit_plan_mode: t.preceded_by_exit_plan_mode,
                        },
                    );
                }
                session_records.push(rec.clone());
                all_records.push(rec);
            }
            all_evidence.insert("target-conv".to_string(), session_ev.clone());

            let baseline_index = build_model_baseline_index(
                &all_records,
                if c.baseline_in_future {
                    now_ms + 10 * 3600 * 1000
                } else {
                    now_ms
                },
                Some(&all_evidence),
                enums,
            );

            let analysis = analyze_session_routing(AnalyzeSessionRoutingParams {
                conversation_id: "target-conv",
                records: &session_records,
                evidence_by_key: Some(&session_ev),
                switch_signals_by_key: if session_signals.is_empty() {
                    None
                } else {
                    Some(&session_signals)
                },
                baseline_index: Some(&baseline_index),
                known_enums: enums,
                evidence_revision: 1,
            });

            assert_eq!(analysis.health.status, c.expect_status, "status: {}", c.name);
            assert_eq!(
                analysis.health.hard_count, c.expect_hard_count,
                "hardCount: {}",
                c.name
            );
            assert_eq!(
                analysis.health.suspected_count, c.expect_suspected_count,
                "suspectedCount: {}",
                c.name
            );
            assert_eq!(
                analysis.health.switch_count, c.expect_switch_count,
                "switchCount: {}",
                c.name
            );
            let got_kinds: Vec<&str> = analysis.events.iter().map(|e| e.kind.as_str()).collect();
            let exp_kinds: Vec<&str> = c.expect_kinds.iter().map(String::as_str).collect();
            assert_eq!(got_kinds, exp_kinds, "kinds: {}", c.name);

            if let Some(exp_cliff) = c.expect_with_cache_cliff {
                assert_eq!(
                    analysis.events.first().and_then(|e| e.with_cache_cliff).unwrap_or(false),
                    exp_cliff,
                    "withCacheCliff: {}",
                    c.name
                );
            }
            if let Some(exp_anchor) = c.expect_anchor_offset_sec {
                assert_eq!(
                    analysis.events.first().map(|e| e.anchor_timestamp_ms),
                    Some(base_ts + exp_anchor * 1000),
                    "anchorTimestampMs: {}",
                    c.name
                );
            }
        }
    }
}
