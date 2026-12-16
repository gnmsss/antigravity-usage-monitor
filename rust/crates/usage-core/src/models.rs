use serde::{Deserialize, Serialize};

use crate::aggregator::{
    CollaborationModeSummary, OutputSpeedSample, SessionChildItem, SessionUsageItem,
};
use crate::formatting::format_percent;
use crate::paths::SessionSource;
use crate::preferences::AppPreferences;
use crate::routing_anomaly::RoutingHealthStatus;
use crate::session_details::SessionContextSummary;
use crate::topology::CollaborationMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuotaLevel {
    Safe,
    Moderate,
    Warning,
    High,
    Critical,
}

impl QuotaLevel {
    /// Aligns with `Palette.levelHex(for:overPace:)` in Swift `Theme.swift`.
    pub fn from_fraction(fraction: f64, over_pace: bool) -> Self {
        let safe = if fraction.is_finite() {
            fraction.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if over_pace || safe >= 0.90 {
            Self::Critical
        } else if safe >= 0.75 {
            Self::High
        } else if safe >= 0.55 {
            Self::Warning
        } else if safe >= 0.35 {
            Self::Moderate
        } else {
            Self::Safe
        }
    }

    /// Hex color optimized for dark glass surfaces (exact match with `Theme.swift`).
    pub fn dark_rgb_hex(self) -> u32 {
        match self {
            Self::Safe => 0x5EC27B,
            Self::Moderate => 0x9EC95A,
            Self::Warning => 0xE3A24B,
            Self::High => 0xE57A4B,
            Self::Critical => 0xE5584F,
        }
    }

    /// Higher-contrast hex color for light Windows 11 taskbar surfaces.
    pub fn light_taskbar_rgb_hex(self) -> u32 {
        match self {
            Self::Safe => 0x15803D,
            Self::Moderate => 0x3F7D20,
            Self::Warning => 0xB45309,
            Self::High => 0xC2410C,
            Self::Critical => 0xDC2626,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaBucket {
    pub id: String,
    pub label: String,
    pub short_label: String,
    /// Fraction used in `[0.0, 1.0]`.
    pub used_fraction: f64,
    /// Exact integer percentage matching Swift/TS `QuotaEvaluator` (floor semantics).
    #[serde(default)]
    pub used_percentage_int: Option<u32>,
    /// Expected pace fraction in `[0.0, 1.0]` for the Safe Line tick mark.
    pub safe_line_fraction: Option<f64>,
    pub resets_in_seconds: u64,
    /// Pre-formatted reset status (`"-"` when bucket is unused with no active reset clock).
    #[serde(default)]
    pub reset_label: Option<String>,
    pub is_over_pace_flag: Option<bool>,
}

impl QuotaBucket {
    pub fn is_over_pace(&self) -> bool {
        if let Some(flag) = self.is_over_pace_flag {
            return flag;
        }
        self.safe_line_fraction
            .is_some_and(|safe| self.used_fraction > safe + 0.05)
    }

    pub fn level(&self) -> QuotaLevel {
        QuotaLevel::from_fraction(self.used_fraction, self.is_over_pace())
    }

    pub fn formatted_percent(&self) -> String {
        if let Some(pct) = self.used_percentage_int {
            format!("{pct}%")
        } else {
            format_percent(self.used_fraction)
        }
    }

    pub fn reset_caption(&self) -> String {
        if let Some(ref lbl) = self.reset_label {
            if lbl == "-" || lbl.trim().is_empty() {
                return "暂未触发重置周期".to_string();
            }
            return format!("重置倒计时 {lbl}");
        }
        format!(
            "重置倒计时 {}",
            crate::formatting::format_countdown_seconds(self.resets_in_seconds, true)
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaSummary {
    pub plan_tier: String,
    pub email: Option<String>,
    pub is_syncing: bool,
    pub is_official_bridge_ready: bool,
    pub is_stale: bool,
    pub synced_age_label: String,
    pub setup_hint_command: String,
    pub buckets: Vec<QuotaBucket>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputSpeedStats {
    pub has_data: bool,
    pub tokens_per_sec: f64,
    pub is_exact_streaming: bool,
    pub mean_ttft_ms: Option<u32>,
    pub active_model: String,
    pub is_active: bool,
    pub seconds_since_last_reply: u64,
    pub context_used_fraction: f64,
    pub context_current_tokens: u64,
    pub context_window_tokens: u64,
    pub sparkline_samples: Vec<f64>,
    #[serde(default)]
    pub recent_1h_samples: Vec<OutputSpeedSample>,
    #[serde(default)]
    pub recent_1h_tok_per_sec: Option<f64>,
    #[serde(default)]
    pub recent_1h_reply_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpendPeriod {
    Month,
    Week,
    Day,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyUsagePoint {
    pub day_label: String,
    pub total_tokens: u64,
    pub estimated_cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelSpendItem {
    pub model_name: String,
    pub share_fraction: f64,
    pub estimated_cost_usd: f64,
    pub thinking_fraction: Option<f64>,
    pub source_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpendSummary {
    pub period_range_label: String,
    pub cycle_progress_label: String,
    pub estimated_cost_usd: f64,
    pub projected_cost_usd: Option<f64>,
    pub today_cost_usd: f64,
    pub total_tokens: u64,
    pub request_count: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_hit_rate: f64,
    pub cache_saved_usd: f64,
    pub thinking_fraction: Option<f64>,
    pub has_unpriced_models: bool,
    pub daily_points: Vec<DailyUsagePoint>,
    pub models: Vec<ModelSpendItem>,
    #[serde(default)]
    pub collaboration: Vec<CollaborationModeSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveAgentSummary {
    #[serde(default)]
    pub conversation_id: String,
    pub title: String,
    pub runner: String,
    pub model: String,
    pub memory_mb: Option<u32>,
    pub estimated_cost_usd: f64,
    pub turn_count: u32,
    pub is_running: bool,
    pub collaboration_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionOverviewItem {
    pub conversation_id: String,
    pub title: String,
    pub runner: String,
    pub model: String,
    pub estimated_cost_usd: f64,
    pub total_tokens: u64,
    pub turn_count: u32,
    pub is_running: bool,
    pub last_active_age: String,
    pub collaboration_tag: Option<String>,
    pub child_count: u32,
    pub routing_status: RoutingHealthStatus,
    pub routing_summary: Option<String>,
    pub context_used_fraction: Option<f64>,
    pub context_current_tokens: Option<u64>,
    pub compaction_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutingAlertSummary {
    pub status: RoutingHealthStatus,
    pub hard_count: usize,
    pub suspected_count: usize,
    pub unread_hard_count: usize,
    pub unread_suspected_count: usize,
    pub affected_session_count: usize,
    #[serde(default)]
    pub latest_session_id: Option<String>,
    pub latest_summary: Option<String>,
    pub latest_detail: Option<String>,
    pub unread_event_keys: Vec<String>,
}

impl Default for RoutingAlertSummary {
    fn default() -> Self {
        Self {
            status: RoutingHealthStatus::Ok,
            hard_count: 0,
            suspected_count: 0,
            unread_hard_count: 0,
            unread_suspected_count: 0,
            affected_session_count: 0,
            latest_session_id: None,
            latest_summary: None,
            latest_detail: None,
            unread_event_keys: Vec::new(),
        }
    }
}

/// A single configurable metric column shown in the taskbar dock, floating capsule,
/// and Settings live preview (1:1 parity with Mac `MenuBarColumnItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BarColumnItem {
    pub id: String,
    pub top_label: String,
    pub short_label: String,
    pub value: String,
    pub dark_hex: u32,
    pub light_hex: u32,
}

/// Live sample values for all 6 configurable status bar pills in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarPreviewValues {
    pub running: String,
    pub five_hour: String,
    pub five_hour_hex: u32,
    pub weekly: String,
    pub weekly_hex: u32,
    pub cache: String,
    pub cache_hex: u32,
    pub today: String,
    pub ctx: String,
    pub ctx_hex: u32,
}

/// Cumulative all-time local API-equivalent usage summary shown in Settings › Data.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AllTimeSummary {
    pub estimated_cost_usd: f64,
    pub cache_saved_usd: f64,
    pub total_tokens: u64,
    pub request_count: u64,
    pub session_count: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_hit_rate: f64,
    pub since_label: String,
}

/// Compact metrics consumed by the Windows taskbar dock, standard tray tooltip,
/// and floating desktop widget.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskbarMetrics {
    pub top_label: String,
    pub top_value: String,
    pub top_level: QuotaLevel,
    pub running_agents: u32,
    pub show_running_agents: bool,
    pub bottom_label: String,
    pub bottom_value: String,
    pub bottom_level: QuotaLevel,
    pub spend_value: String,
    pub primary_fraction: f64,
    pub columns: Vec<BarColumnItem>,
    pub tooltip: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonitorSnapshot {
    pub is_demo_data: bool,
    pub revision: u64,
    pub quota: QuotaSummary,
    pub speed: OutputSpeedStats,
    pub spend_month: SpendSummary,
    pub spend_week: SpendSummary,
    pub spend_day: SpendSummary,
    #[serde(default)]
    pub all_time: AllTimeSummary,
    pub active_agents: Vec<ActiveAgentSummary>,
    #[serde(default)]
    pub recent_sessions: Vec<SessionOverviewItem>,
    #[serde(default)]
    pub sessions: Vec<SessionUsageItem>,
    #[serde(default)]
    pub active_session_id: Option<String>,
    #[serde(default)]
    pub active_session_explicit: bool,
    #[serde(default)]
    pub generated_at_ms: i64,
    pub running_agent_count: u32,
    pub routing_alerts: RoutingAlertSummary,
    pub external_source_labels: Vec<String>,
}

impl MonitorSnapshot {
    pub fn spend_for(&self, period: SpendPeriod) -> &SpendSummary {
        match period {
            SpendPeriod::Month => &self.spend_month,
            SpendPeriod::Week => &self.spend_week,
            SpendPeriod::Day => &self.spend_day,
        }
    }

    pub fn taskbar_metrics(&self) -> TaskbarMetrics {
        self.taskbar_metrics_with_prefs(&AppPreferences::default())
    }

    pub fn bar_preview_values(&self, prefs: &AppPreferences) -> BarPreviewValues {
        let primary_5h = self
            .quota
            .buckets
            .iter()
            .find(|b| b.short_label == "5H")
            .filter(|_| self.quota.is_official_bridge_ready);
        let primary_wk = self
            .quota
            .buckets
            .iter()
            .find(|b| b.short_label == "WK")
            .filter(|_| self.quota.is_official_bridge_ready);

        let (five_hour, five_hour_hex) = match primary_5h {
            Some(b) => (b.formatted_percent(), b.level().dark_rgb_hex()),
            None => ("--".to_string(), 0x9A9A9A),
        };
        let (weekly, weekly_hex) = match primary_wk {
            Some(b) => (b.formatted_percent(), b.level().dark_rgb_hex()),
            None => ("--".to_string(), 0x9A9A9A),
        };

        let has_today_input = self.spend_day.input_tokens + self.spend_day.cache_read_tokens > 0;
        let (cache, cache_hex) = if has_today_input {
            (
                format!("{:.0}%", (self.spend_day.cache_hit_rate * 100.0).clamp(0.0, 100.0)),
                0x4F8CFF,
            )
        } else {
            ("--".to_string(), 0x9A9A9A)
        };

        let today = prefs.format_money_compact(self.spend_day.estimated_cost_usd);

        let (ctx, ctx_hex) = if self.speed.context_current_tokens > 0 {
            let frac = self.speed.context_used_fraction.clamp(0.0, 1.0);
            let lvl = QuotaLevel::from_fraction(frac, false);
            (format!("{:.0}%", frac * 100.0), lvl.dark_rgb_hex())
        } else {
            ("--".to_string(), 0x9A9A9A)
        };

        BarPreviewValues {
            running: self.running_agent_count.to_string(),
            five_hour,
            five_hour_hex,
            weekly,
            weekly_hex,
            cache,
            cache_hex,
            today,
            ctx,
            ctx_hex,
        }
    }

    pub fn taskbar_metrics_with_prefs(&self, prefs: &AppPreferences) -> TaskbarMetrics {
        let primary = self
            .quota
            .buckets
            .iter()
            .find(|b| b.short_label == "5H")
            .or_else(|| self.quota.buckets.first());
        let secondary = self
            .quota
            .buckets
            .iter()
            .find(|b| b.short_label == "WK" && primary.is_none_or(|p| p.id != b.id))
            .or_else(|| {
                self.quota
                    .buckets
                    .iter()
                    .find(|b| primary.is_none_or(|p| p.id != b.id))
            });

        let spend_value = prefs.format_money_compact(self.spend_day.estimated_cost_usd);
        let running_agents = self.running_agent_count;
        let show_running_agents = prefs.show_running_agents_in_bar && running_agents > 0;
        let has_official = self.quota.is_official_bridge_ready && !self.quota.buckets.is_empty();

        // Build dynamic configurable bar columns in exact Mac MenuBarRenderer order:
        // 5H -> WEEK -> CACHE -> TODAY -> CTX
        let mut columns = Vec::new();
        if prefs.show_five_hour_in_bar {
            if has_official {
                if let Some(b) = primary {
                    let lvl = b.level();
                    columns.push(BarColumnItem {
                        id: "5h".to_string(),
                        top_label: "5H".to_string(),
                        short_label: "5H".to_string(),
                        value: b.formatted_percent(),
                        dark_hex: lvl.dark_rgb_hex(),
                        light_hex: lvl.light_taskbar_rgb_hex(),
                    });
                } else {
                    columns.push(BarColumnItem {
                        id: "5h".to_string(),
                        top_label: "5H".to_string(),
                        short_label: "5H".to_string(),
                        value: "--".to_string(),
                        dark_hex: 0x9A9A9A,
                        light_hex: 0x555555,
                    });
                }
            } else {
                columns.push(BarColumnItem {
                    id: "5h".to_string(),
                    top_label: "5H".to_string(),
                    short_label: "5H".to_string(),
                    value: "--".to_string(),
                    dark_hex: 0x9A9A9A,
                    light_hex: 0x555555,
                });
            }
        }
        if prefs.show_weekly_in_bar {
            if has_official {
                if let Some(b) = secondary {
                    let lvl = b.level();
                    columns.push(BarColumnItem {
                        id: "week".to_string(),
                        top_label: "WEEK".to_string(),
                        short_label: "WK".to_string(),
                        value: b.formatted_percent(),
                        dark_hex: lvl.dark_rgb_hex(),
                        light_hex: lvl.light_taskbar_rgb_hex(),
                    });
                } else {
                    columns.push(BarColumnItem {
                        id: "week".to_string(),
                        top_label: "WEEK".to_string(),
                        short_label: "WK".to_string(),
                        value: "--".to_string(),
                        dark_hex: 0x9A9A9A,
                        light_hex: 0x555555,
                    });
                }
            } else {
                columns.push(BarColumnItem {
                    id: "week".to_string(),
                    top_label: "WEEK".to_string(),
                    short_label: "WK".to_string(),
                    value: "--".to_string(),
                    dark_hex: 0x9A9A9A,
                    light_hex: 0x555555,
                });
            }
        }
        if prefs.show_cache_rate_in_bar {
            let has_in = self.spend_day.input_tokens + self.spend_day.cache_read_tokens > 0;
            columns.push(BarColumnItem {
                id: "cache".to_string(),
                top_label: "CACHE".to_string(),
                short_label: "缓".to_string(),
                value: if has_in {
                    format!("{:.0}%", (self.spend_day.cache_hit_rate * 100.0).clamp(0.0, 100.0))
                } else {
                    "--".to_string()
                },
                dark_hex: if has_in { 0x4F8CFF } else { 0x9A9A9A },
                light_hex: if has_in { 0x1D4ED8 } else { 0x555555 },
            });
        }
        if prefs.show_today_cost_in_bar {
            columns.push(BarColumnItem {
                id: "today".to_string(),
                top_label: "TODAY".to_string(),
                short_label: String::new(),
                value: spend_value.clone(),
                dark_hex: 0xECECEC,
                light_hex: 0x1A1A1A,
            });
        }
        if prefs.show_context_in_bar {
            if self.speed.context_current_tokens > 0 {
                let frac = self.speed.context_used_fraction.clamp(0.0, 1.0);
                let lvl = QuotaLevel::from_fraction(frac, false);
                columns.push(BarColumnItem {
                    id: "ctx".to_string(),
                    top_label: "CTX".to_string(),
                    short_label: "CTX".to_string(),
                    value: format!("{:.0}%", frac * 100.0),
                    dark_hex: lvl.dark_rgb_hex(),
                    light_hex: lvl.light_taskbar_rgb_hex(),
                });
            } else {
                columns.push(BarColumnItem {
                    id: "ctx".to_string(),
                    top_label: "CTX".to_string(),
                    short_label: "CTX".to_string(),
                    value: "--".to_string(),
                    dark_hex: 0x9A9A9A,
                    light_hex: 0x555555,
                });
            }
        }

        if !has_official {
            let tooltip = format!(
                "Antigravity Usage (本地统计)\n官方配额: 未桥接 · 今日: {} · 活跃: {}",
                spend_value, running_agents
            );
            return TaskbarMetrics {
                top_label: "5H".to_string(),
                top_value: "--".to_string(),
                top_level: QuotaLevel::Safe,
                running_agents,
                show_running_agents,
                bottom_label: "WK".to_string(),
                bottom_value: "--".to_string(),
                bottom_level: QuotaLevel::Safe,
                spend_value,
                primary_fraction: 0.0,
                columns,
                tooltip,
            };
        }

        let top_label = primary
            .map(|b| b.short_label.clone())
            .unwrap_or_else(|| "5H".to_string());
        let top_fraction = primary.map_or(0.0, |b| b.used_fraction);
        let top_level = primary.map_or(QuotaLevel::Safe, QuotaBucket::level);
        let top_value = primary
            .map(QuotaBucket::formatted_percent)
            .unwrap_or_else(|| "0%".to_string());

        let bottom_label = secondary
            .map(|b| b.short_label.clone())
            .unwrap_or_else(|| "WK".to_string());
        let (bottom_value, bottom_level) = if let Some(sec) = secondary {
            (sec.formatted_percent(), sec.level())
        } else {
            ("--".to_string(), QuotaLevel::Safe)
        };

        let tooltip = format!(
            "Antigravity Usage ({})\n{}: {} · {}: {} · Today: {} · Active: {}",
            self.quota.plan_tier,
            top_label,
            top_value,
            bottom_label,
            bottom_value,
            spend_value,
            running_agents
        );

        TaskbarMetrics {
            top_label,
            top_value,
            top_level,
            running_agents,
            show_running_agents,
            bottom_label,
            bottom_value,
            bottom_level,
            spend_value,
            primary_fraction: top_fraction.clamp(0.0, 1.0),
            columns,
            tooltip,
        }
    }

    /// Initial placeholder shown for the brief startup moment while the background
    /// worker completes the first local transcript & SQLite scan.
    pub fn loading_placeholder() -> Self {
        let empty_spend = SpendSummary {
            period_range_label: "正在扫描本地对话日志...".to_string(),
            cycle_progress_label: "纯本地只读统计 · 零对话内容采集".to_string(),
            estimated_cost_usd: 0.0,
            projected_cost_usd: None,
            today_cost_usd: 0.0,
            total_tokens: 0,
            request_count: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_hit_rate: 0.0,
            cache_saved_usd: 0.0,
            thinking_fraction: None,
            has_unpriced_models: false,
            daily_points: Vec::new(),
            models: Vec::new(),
            collaboration: Vec::new(),
        };

        Self {
            is_demo_data: false,
            revision: 0,
            quota: QuotaSummary {
                plan_tier: "LOCAL".to_string(),
                email: None,
                is_syncing: true,
                is_official_bridge_ready: false,
                is_stale: true,
                synced_age_label: "扫描中...".to_string(),
                setup_hint_command: crate::quota::build_setup_hint_command(),
                buckets: Vec::new(),
            },
            speed: OutputSpeedStats {
                has_data: false,
                tokens_per_sec: 0.0,
                is_exact_streaming: false,
                mean_ttft_ms: None,
                active_model: "—".to_string(),
                is_active: false,
                seconds_since_last_reply: 0,
                context_used_fraction: 0.0,
                context_current_tokens: 0,
                context_window_tokens: 1_000_000,
                sparkline_samples: Vec::new(),
                recent_1h_samples: Vec::new(),
                recent_1h_tok_per_sec: None,
                recent_1h_reply_count: 0,
            },
            spend_month: empty_spend.clone(),
            spend_week: empty_spend.clone(),
            spend_day: empty_spend,
            all_time: AllTimeSummary::default(),
            active_agents: Vec::new(),
            recent_sessions: Vec::new(),
            sessions: Vec::new(),
            active_session_id: None,
            active_session_explicit: false,
            generated_at_ms: 0,
            running_agent_count: 0,
            routing_alerts: RoutingAlertSummary::default(),
            external_source_labels: Vec::new(),
        }
    }

    /// Deterministic M1 PoC sample data aligned visually with `docs/images/zh/panel.png`.
    pub fn demo_poc(revision: u64) -> Self {
        let step = (revision % 4) as usize;
        let (f5h, fwk, f3p, tps, today_usd, agents_count) = match step {
            0 => (0.42, 0.31, 0.18, 68.0, 33.40, 2usize),
            1 => (0.61, 0.38, 0.27, 84.0, 41.80, 3usize),
            2 => (0.83, 0.54, 0.44, 52.0, 56.20, 1usize),
            _ => (0.19, 0.14, 0.08, 76.0, 12.60, 0usize),
        };

        let mut active_agents = vec![
            ActiveAgentSummary {
                conversation_id: "demo-1".to_string(),
                title: "重构跨平台 Rust + GPUI 客户端架构".to_string(),
                runner: "agy CLI".to_string(),
                model: "Gemini 3.1 Pro".to_string(),
                memory_mb: Some(342),
                estimated_cost_usd: 14.20,
                turn_count: 18,
                is_running: true,
                collaboration_tag: None,
            },
            ActiveAgentSummary {
                conversation_id: "demo-2".to_string(),
                title: "验证 Win11 任务栏嵌入与悬浮层交互".to_string(),
                runner: "T3 Code".to_string(),
                model: "Claude Sonnet 4.5".to_string(),
                memory_mb: Some(268),
                estimated_cost_usd: 9.80,
                turn_count: 11,
                is_running: true,
                collaboration_tag: Some("Subagent".to_string()),
            },
            ActiveAgentSummary {
                conversation_id: "demo-3".to_string(),
                title: "运行共享价目表与异常检测回归夹具".to_string(),
                runner: "Antigravity".to_string(),
                model: "Gemini 3.1 Pro".to_string(),
                memory_mb: Some(415),
                estimated_cost_usd: 5.40,
                turn_count: 6,
                is_running: true,
                collaboration_tag: None,
            },
        ];
        active_agents.truncate(agents_count);

        let daily_points = vec![
            DailyUsagePoint { day_label: "12-03".into(), total_tokens: 2_800_000, estimated_cost_usd: 9.40 },
            DailyUsagePoint { day_label: "12-04".into(), total_tokens: 5_200_000, estimated_cost_usd: 15.10 },
            DailyUsagePoint { day_label: "12-05".into(), total_tokens: 2_100_000, estimated_cost_usd: 6.80 },
            DailyUsagePoint { day_label: "12-06".into(), total_tokens: 8_400_000, estimated_cost_usd: 22.90 },
            DailyUsagePoint { day_label: "12-07".into(), total_tokens: 7_900_000, estimated_cost_usd: 20.50 },
            DailyUsagePoint { day_label: "12-08".into(), total_tokens: 13_400_000, estimated_cost_usd: 34.10 },
            DailyUsagePoint { day_label: "12-09".into(), total_tokens: 10_600_000, estimated_cost_usd: 26.80 },
            DailyUsagePoint { day_label: "12-10".into(), total_tokens: 6_200_000, estimated_cost_usd: 16.40 },
            DailyUsagePoint { day_label: "12-11".into(), total_tokens: 4_800_000, estimated_cost_usd: 13.00 },
            DailyUsagePoint { day_label: "12-12".into(), total_tokens: 11_900_000, estimated_cost_usd: 29.50 },
            DailyUsagePoint { day_label: "12-13".into(), total_tokens: 15_200_000, estimated_cost_usd: 38.70 },
            DailyUsagePoint { day_label: "12-14".into(), total_tokens: 9_100_000, estimated_cost_usd: 24.30 },
            DailyUsagePoint { day_label: "12-15".into(), total_tokens: 11_400_000, estimated_cost_usd: 28.90 },
            DailyUsagePoint {
                day_label: "12-16".into(),
                total_tokens: (today_usd * 410_000.0) as u64,
                estimated_cost_usd: today_usd,
            },
        ];

        let models_week = vec![
            ModelSpendItem {
                model_name: "Gemini 3.1 Pro".to_string(),
                share_fraction: 0.675,
                estimated_cost_usd: 125.68 + today_usd * 0.6,
                thinking_fraction: Some(0.28),
                source_tag: None,
            },
            ModelSpendItem {
                model_name: "Claude Sonnet 4.5".to_string(),
                share_fraction: 0.325,
                estimated_cost_usd: 60.52 + today_usd * 0.4,
                thinking_fraction: Some(0.14),
                source_tag: Some("含 Subagent".to_string()),
            },
        ];

        let spend_week = SpendSummary {
            period_range_label: "12月10日 00:00 – 12月16日".to_string(),
            cycle_progress_label: "第 4 / 7 天 · 预计还剩 $414".to_string(),
            estimated_cost_usd: 152.80 + today_usd,
            projected_cost_usd: Some(601.0),
            today_cost_usd: today_usd,
            total_tokens: 89_120_000 + revision * 1_250_000,
            request_count: 612 + revision * 14,
            input_tokens: 14_200_000,
            output_tokens: 3_420_000,
            cache_read_tokens: 71_500_000,
            cache_hit_rate: 0.834,
            cache_saved_usd: 152.80,
            thinking_fraction: Some(0.24),
            has_unpriced_models: false,
            daily_points: daily_points.clone(),
            models: models_week.clone(),
            collaboration: Vec::new(),
        };

        let spend_month = SpendSummary {
            period_range_label: "12月1日 – 12月31日".to_string(),
            cycle_progress_label: "第 16 / 31 天 · 月度账单周期".to_string(),
            estimated_cost_usd: 412.60 + today_usd,
            projected_cost_usd: Some(820.0),
            today_cost_usd: today_usd,
            total_tokens: 218_400_000 + revision * 1_250_000,
            request_count: 1_488 + revision * 14,
            input_tokens: 36_800_000,
            output_tokens: 8_940_000,
            cache_read_tokens: 172_660_000,
            cache_hit_rate: 0.824,
            cache_saved_usd: 368.40,
            thinking_fraction: Some(0.22),
            has_unpriced_models: false,
            daily_points: daily_points.clone(),
            models: models_week,
            collaboration: Vec::new(),
        };

        let spend_day = SpendSummary {
            period_range_label: "12月16日 今日".to_string(),
            cycle_progress_label: "本地对话统计 · 含缓存省钱估算".to_string(),
            estimated_cost_usd: today_usd,
            projected_cost_usd: None,
            today_cost_usd: today_usd,
            total_tokens: (today_usd * 410_000.0) as u64,
            request_count: 96 + revision * 7,
            input_tokens: 2_310_000,
            output_tokens: 580_000,
            cache_read_tokens: 10_800_000,
            cache_hit_rate: 0.823,
            cache_saved_usd: today_usd * 0.78,
            thinking_fraction: Some(0.27),
            has_unpriced_models: false,
            daily_points,
            models: vec![
                ModelSpendItem {
                    model_name: "Gemini 3.1 Pro".to_string(),
                    share_fraction: 0.72,
                    estimated_cost_usd: today_usd * 0.72,
                    thinking_fraction: Some(0.31),
                    source_tag: None,
                },
                ModelSpendItem {
                    model_name: "Claude Sonnet 4.5".to_string(),
                    share_fraction: 0.28,
                    estimated_cost_usd: today_usd * 0.28,
                    thinking_fraction: Some(0.11),
                    source_tag: None,
                },
            ],
            collaboration: Vec::new(),
        };

        Self {
            is_demo_data: true,
            revision,
            quota: QuotaSummary {
                plan_tier: "ULTRA".to_string(),
                email: None,
                is_syncing: step == 0,
                is_official_bridge_ready: true,
                is_stale: false,
                synced_age_label: "刚刚同步（演示）".to_string(),
                setup_hint_command: crate::quota::build_setup_hint_command(),
                buckets: vec![
                    QuotaBucket {
                        id: "gemini-5h".to_string(),
                        label: "Gemini 5-hour".to_string(),
                        short_label: "5H".to_string(),
                        used_fraction: f5h,
                        used_percentage_int: None,
                        safe_line_fraction: Some(0.54),
                        resets_in_seconds: 2 * 3600 + 18 * 60,
                        reset_label: None,
                        is_over_pace_flag: None,
                    },
                    QuotaBucket {
                        id: "gemini-weekly".to_string(),
                        label: "Gemini Weekly".to_string(),
                        short_label: "WK".to_string(),
                        used_fraction: fwk,
                        used_percentage_int: None,
                        safe_line_fraction: Some(0.43),
                        resets_in_seconds: 4 * 86400,
                        reset_label: None,
                        is_over_pace_flag: None,
                    },
                    QuotaBucket {
                        id: "3p-5h".to_string(),
                        label: "Third-Party 5-hour".to_string(),
                        short_label: "3P".to_string(),
                        used_fraction: f3p,
                        used_percentage_int: None,
                        safe_line_fraction: Some(0.54),
                        resets_in_seconds: 2 * 3600 + 18 * 60,
                        reset_label: None,
                        is_over_pace_flag: None,
                    },
                ],
            },
            speed: OutputSpeedStats {
                has_data: true,
                tokens_per_sec: tps,
                is_exact_streaming: false,
                mean_ttft_ms: Some(640),
                active_model: "Gemini 3.1 Pro".to_string(),
                is_active: agents_count > 0,
                seconds_since_last_reply: if agents_count > 0 { 18 } else { 142 },
                context_used_fraction: 0.34,
                context_current_tokens: 340_000,
                context_window_tokens: 1_000_000,
                sparkline_samples: vec![
                    42.0, 49.0, 58.0, 51.0, 66.0, 62.0, 74.0, 65.0, 69.0, tps,
                ],
                recent_1h_samples: Vec::new(),
                recent_1h_tok_per_sec: Some(tps),
                recent_1h_reply_count: 10,
            },
            spend_month,
            spend_week,
            spend_day,
            all_time: AllTimeSummary {
                estimated_cost_usd: 412.60,
                cache_saved_usd: 298.40,
                total_tokens: 186_400_000,
                request_count: 1_248,
                session_count: 64,
                input_tokens: 18_200_000,
                output_tokens: 4_100_000,
                cache_read_tokens: 164_100_000,
                cache_hit_rate: 0.90,
                since_label: "全量演示数据".to_string(),
            },
            running_agent_count: active_agents.len() as u32,
            recent_sessions: active_agents
                .iter()
                .map(|a| SessionOverviewItem {
                    conversation_id: a.conversation_id.clone(),
                    title: a.title.clone(),
                    runner: a.runner.clone(),
                    model: a.model.clone(),
                    estimated_cost_usd: a.estimated_cost_usd,
                    total_tokens: 1_850_000,
                    turn_count: a.turn_count,
                    is_running: a.is_running,
                    last_active_age: "刚刚".to_string(),
                    collaboration_tag: a.collaboration_tag.clone(),
                    child_count: 0,
                    routing_status: RoutingHealthStatus::Ok,
                    routing_summary: None,
                    context_used_fraction: Some(0.34),
                    context_current_tokens: Some(340_000),
                    compaction_count: 0,
                })
                .collect(),
            sessions: vec![
                SessionUsageItem {
                    conversation_id: "demo-1".to_string(),
                    short_id: "demo-1".to_string(),
                    title: "重构跨平台 Rust + GPUI 客户端架构".to_string(),
                    source: Some(SessionSource::Desktop),
                    source_label: None,
                    primary_model: "gemini-3.1-pro-high".to_string(),
                    display_model: "Gemini 3.1 Pro".to_string(),
                    estimated_cost_usd: 14.82,
                    uncached_input_cost_usd: 4.10,
                    output_cost_usd: 5.92,
                    cache_read_cost_usd: 4.80,
                    cache_savings_usd: 38.40,
                    uncached_input_tokens: 1_950_000,
                    cache_read_tokens: 19_200_000,
                    output_tokens: 493_000,
                    thinking_tokens: Some(138_000),
                    thinking_share: Some(0.28),
                    total_tokens: 21_643_000,
                    cache_hit_rate: 0.908,
                    turn_count: 14,
                    last_updated_at: chrono::Utc::now().to_rfc3339(),
                    is_running: true,
                    subagent_count: 1,
                    collaboration_mode: CollaborationMode::Subagent,
                    agent_name: None,
                    parent_conversation_id: None,
                    root_conversation_id: "demo-1".to_string(),
                    child_sessions: Some(vec![SessionChildItem {
                        conversation_id: "demo-1-sub".to_string(),
                        short_id: "sub-01".to_string(),
                        title: "跨平台 CI 与截图验证子任务".to_string(),
                        agent_name: "research".to_string(),
                        mode: CollaborationMode::Subagent,
                        primary_model: "gemini-3.1-pro-high".to_string(),
                        display_model: "Gemini 3.1 Pro".to_string(),
                        estimated_cost_usd: 2.35,
                        uncached_input_cost_usd: 0.65,
                        output_cost_usd: 0.90,
                        cache_read_cost_usd: 0.80,
                        cache_savings_usd: 6.40,
                        uncached_input_tokens: 310_000,
                        cache_read_tokens: 3_200_000,
                        output_tokens: 75_000,
                        thinking_tokens: Some(18_000),
                        thinking_share: Some(0.24),
                        cache_hit_rate: 0.912,
                        total_tokens: 3_585_000,
                        turn_count: 4,
                        last_updated_at: chrono::Utc::now().to_rfc3339(),
                        is_running: true,
                        output_speed: None,
                        context_summary: None,
                        peak_request: None,
                        routing_health: None,
                    }]),
                    subtree_estimated_cost_usd: Some(17.17),
                    subtree_total_tokens: Some(25_228_000),
                    subtree_turn_count: Some(18),
                    subtree_last_updated_at: Some(chrono::Utc::now().to_rfc3339()),
                    dominant_child_mode: Some(CollaborationMode::Subagent),
                    child_primary_model: Some("gemini-3.1-pro-high".to_string()),
                    child_primary_display_model: Some("Gemini 3.1 Pro".to_string()),
                    has_model_drift: Some(false),
                    output_speed: None,
                    context_summary: Some(SessionContextSummary {
                        current_tokens: 340_000,
                        context_window_tokens: 1_000_000,
                        peak_context_tokens: 412_000,
                        latest_cache_read_tokens: 286_000,
                        latest_uncached_input_tokens: 42_000,
                        latest_thinking_tokens: 4_800,
                        latest_reply_tokens: 7_200,
                        compaction_count: 1,
                    }),
                    peak_request: None,
                    routing_health: None,
                },
                SessionUsageItem {
                    conversation_id: "demo-2".to_string(),
                    short_id: "demo-2".to_string(),
                    title: "对齐配额与 Token 计费算法测试".to_string(),
                    source: Some(SessionSource::Cli),
                    source_label: Some("agy CLI".to_string()),
                    primary_model: "claude-sonnet-4-5".to_string(),
                    display_model: "Claude Sonnet 4.5".to_string(),
                    estimated_cost_usd: 9.64,
                    uncached_input_cost_usd: 2.80,
                    output_cost_usd: 4.44,
                    cache_read_cost_usd: 2.40,
                    cache_savings_usd: 21.60,
                    uncached_input_tokens: 930_000,
                    cache_read_tokens: 8_000_000,
                    output_tokens: 296_000,
                    thinking_tokens: Some(41_000),
                    thinking_share: Some(0.14),
                    total_tokens: 9_226_000,
                    cache_hit_rate: 0.896,
                    turn_count: 9,
                    last_updated_at: (chrono::Utc::now() - chrono::Duration::minutes(6)).to_rfc3339(),
                    is_running: true,
                    subagent_count: 0,
                    collaboration_mode: CollaborationMode::Solo,
                    agent_name: None,
                    parent_conversation_id: None,
                    root_conversation_id: "demo-2".to_string(),
                    child_sessions: None,
                    subtree_estimated_cost_usd: None,
                    subtree_total_tokens: None,
                    subtree_turn_count: None,
                    subtree_last_updated_at: None,
                    dominant_child_mode: None,
                    child_primary_model: None,
                    child_primary_display_model: None,
                    has_model_drift: Some(false),
                    output_speed: None,
                    context_summary: Some(SessionContextSummary {
                        current_tokens: 86_000,
                        context_window_tokens: 200_000,
                        peak_context_tokens: 112_000,
                        latest_cache_read_tokens: 72_000,
                        latest_uncached_input_tokens: 10_200,
                        latest_thinking_tokens: 1_200,
                        latest_reply_tokens: 2_600,
                        compaction_count: 0,
                    }),
                    peak_request: None,
                    routing_health: None,
                },
                SessionUsageItem {
                    conversation_id: "demo-3".to_string(),
                    short_id: "demo-3".to_string(),
                    title: "Linux Wayland LayerShell 与 SNI 联调".to_string(),
                    source: Some(SessionSource::External),
                    source_label: Some("T3 Code".to_string()),
                    primary_model: "gemini-3.1-pro-high".to_string(),
                    display_model: "Gemini 3.1 Pro".to_string(),
                    estimated_cost_usd: 6.18,
                    uncached_input_cost_usd: 1.90,
                    output_cost_usd: 2.78,
                    cache_read_cost_usd: 1.50,
                    cache_savings_usd: 13.50,
                    uncached_input_tokens: 820_000,
                    cache_read_tokens: 6_000_000,
                    output_tokens: 215_000,
                    thinking_tokens: Some(46_000),
                    thinking_share: Some(0.21),
                    total_tokens: 7_035_000,
                    cache_hit_rate: 0.880,
                    turn_count: 7,
                    last_updated_at: (chrono::Utc::now() - chrono::Duration::minutes(24)).to_rfc3339(),
                    is_running: false,
                    subagent_count: 0,
                    collaboration_mode: CollaborationMode::Solo,
                    agent_name: None,
                    parent_conversation_id: None,
                    root_conversation_id: "demo-3".to_string(),
                    child_sessions: None,
                    subtree_estimated_cost_usd: None,
                    subtree_total_tokens: None,
                    subtree_turn_count: None,
                    subtree_last_updated_at: None,
                    dominant_child_mode: None,
                    child_primary_model: None,
                    child_primary_display_model: None,
                    has_model_drift: Some(false),
                    output_speed: None,
                    context_summary: None,
                    peak_request: None,
                    routing_health: None,
                },
            ],
            active_session_id: Some("demo-1".to_string()),
            active_session_explicit: true,
            generated_at_ms: chrono::Utc::now().timestamp_millis(),
            active_agents,
            routing_alerts: RoutingAlertSummary::default(),
            external_source_labels: vec!["T3 Code".to_string()],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_level_thresholds_match_swift_palette() {
        assert_eq!(QuotaLevel::from_fraction(0.10, false), QuotaLevel::Safe);
        assert_eq!(QuotaLevel::from_fraction(0.42, false), QuotaLevel::Moderate);
        assert_eq!(QuotaLevel::from_fraction(0.60, false), QuotaLevel::Warning);
        assert_eq!(QuotaLevel::from_fraction(0.80, false), QuotaLevel::High);
        assert_eq!(QuotaLevel::from_fraction(0.92, false), QuotaLevel::Critical);
        assert_eq!(QuotaLevel::from_fraction(0.20, true), QuotaLevel::Critical);
    }

    #[test]
    fn demo_snapshot_builds_consistent_taskbar_metrics() {
        let snap = MonitorSnapshot::demo_poc(0);
        let metrics = snap.taskbar_metrics();
        assert_eq!(metrics.top_label, "5H");
        assert_eq!(metrics.top_value, "42%");
        assert_eq!(metrics.bottom_label, "WK");
        assert_eq!(metrics.bottom_value, "31%");
        assert_eq!(metrics.running_agents, 2);
        assert_eq!(metrics.spend_value, "$33.4");
    }

    #[test]
    fn unbridged_snapshot_never_fakes_official_quota_percentages() {
        let snap = MonitorSnapshot::loading_placeholder();
        let metrics = snap.taskbar_metrics();
        assert_eq!(metrics.top_value, "--");
        assert_eq!(metrics.bottom_value, "--");
        assert_eq!(metrics.primary_fraction, 0.0);
    }

    #[test]
    fn taskbar_metrics_prefers_primary_5h_and_wk_over_3p_buckets() {
        let mut snap = MonitorSnapshot::demo_poc(0);
        snap.quota.buckets = vec![
            QuotaBucket {
                id: "gemini-5h".to_string(),
                label: "Gemini 5-hour".to_string(),
                short_label: "5H".to_string(),
                used_fraction: 0.13,
                used_percentage_int: Some(13),
                safe_line_fraction: Some(0.10),
                resets_in_seconds: 16_000,
                reset_label: Some("4小时 26分".to_string()),
                is_over_pace_flag: Some(true),
            },
            QuotaBucket {
                id: "3p-5h".to_string(),
                label: "3P 5-hour".to_string(),
                short_label: "3P".to_string(),
                used_fraction: 0.0,
                used_percentage_int: Some(0),
                safe_line_fraction: None,
                resets_in_seconds: 0,
                reset_label: Some("-".to_string()),
                is_over_pace_flag: Some(false),
            },
            QuotaBucket {
                id: "gemini-weekly".to_string(),
                label: "Gemini Weekly".to_string(),
                short_label: "WK".to_string(),
                used_fraction: 0.18,
                used_percentage_int: Some(18),
                safe_line_fraction: Some(0.10),
                resets_in_seconds: 580_000,
                reset_label: Some("6天 17小时".to_string()),
                is_over_pace_flag: Some(true),
            },
        ];
        let metrics = snap.taskbar_metrics();
        assert_eq!(metrics.top_label, "5H");
        assert_eq!(metrics.top_value, "13%");
        assert_eq!(metrics.bottom_label, "WK");
        assert_eq!(metrics.bottom_value, "18%");
    }

    #[test]
    fn bar_columns_dynamically_follow_all_six_preference_toggles() {
        let snap = MonitorSnapshot::demo_poc(0);
        let mut prefs = AppPreferences::default();
        prefs.show_running_agents_in_bar = false;
        prefs.show_five_hour_in_bar = true;
        prefs.show_weekly_in_bar = false;
        prefs.show_cache_rate_in_bar = true;
        prefs.show_today_cost_in_bar = false;
        prefs.show_context_in_bar = true;

        let metrics = snap.taskbar_metrics_with_prefs(&prefs);
        assert!(!metrics.show_running_agents);
        let ids: Vec<&str> = metrics.columns.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "cache", "ctx"]);
    }
}
