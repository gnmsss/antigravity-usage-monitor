use std::collections::{HashSet, VecDeque};

use chrono::{DateTime, Local, Utc};

use crate::aggregator::{PeriodKey, PeriodSummary};
use crate::engine::DashboardReport;
use crate::preferences::{AppLanguage, AppPreferences};
use crate::routing_anomaly::RoutingHealthStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationSeverity {
    Info,
    Warning,
    Critical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationEvent {
    pub id: String,
    pub title: String,
    pub body: String,
    pub severity: NotificationSeverity,
}

/// Stateful notification evaluator with bounded FIFO deduplication matching
/// Swift `NotificationManager.evaluateAlerts`.
#[derive(Debug, Default)]
pub struct NotificationEvaluator {
    sent_order: VecDeque<String>,
    sent_set: HashSet<String>,
}

impl NotificationEvaluator {
    pub fn evaluate(
        &mut self,
        report: &DashboardReport,
        prefs: &AppPreferences,
    ) -> Vec<NotificationEvent> {
        let zh = prefs.language == AppLanguage::Zh;
        let mut events = Vec::new();

        // 1. Official quota 95% critical / over-pace alerts (only on real official snapshot).
        if prefs.enable_usage_alerts && report.official_quota.has_snapshot && !report.official_quota.is_stale {
            for bucket in &report.official_quota.buckets {
                if bucket.is_reset_elapsed {
                    continue;
                }
                let reset_stamp = bucket
                    .remaining_seconds_until_reset
                    .map(|s| ((report.generated_at_ms / 1000) + s.round() as i64) / 300)
                    .unwrap_or(0);
                let name = if zh {
                    &bucket.display_name_zh
                } else {
                    &bucket.display_name_en
                };

                if bucket.used_fraction >= 0.95 {
                    let key = format!("95.{}.{reset_stamp}", bucket.bucket_id);
                    if self.mark_if_new(&key) {
                        events.push(NotificationEvent {
                            id: key,
                            title: if zh {
                                "Antigravity 额度即将耗尽".to_string()
                            } else {
                                "Antigravity limit nearly reached".to_string()
                            },
                            body: if zh {
                                format!("{name} 已使用 {}%，请注意控制节奏。", bucket.used_percentage_int)
                            } else {
                                format!("{name} reached {}%.", bucket.used_percentage_int)
                            },
                            severity: NotificationSeverity::Critical,
                        });
                    }
                } else if bucket.is_over_pace {
                    if let Some(safe_pct) = bucket.safe_line_percentage_int {
                        let key = format!("pace.{}.{reset_stamp}", bucket.bucket_id);
                        if self.mark_if_new(&key) {
                            events.push(NotificationEvent {
                                id: key,
                                title: if zh {
                                    "Antigravity 消耗超过安全线".to_string()
                                } else {
                                    "Antigravity usage past safe line".to_string()
                                },
                                body: if zh {
                                    format!(
                                        "{name} 已用 {}%（当前安全线 {safe_pct}%）。",
                                        bucket.used_percentage_int
                                    )
                                } else {
                                    format!(
                                        "{name} is at {}% (safe line {safe_pct}%).",
                                        bucket.used_percentage_int
                                    )
                                },
                                severity: NotificationSeverity::Warning,
                            });
                        }
                    }
                }
            }
        }

        // 2. Billing cycle renewal reminder (3 days or 1 day remaining).
        if prefs.enable_billing_reminders && (1..=31).contains(&prefs.billing_day) {
            if let Some(month) = report.periods.get(&PeriodKey::Month) {
                let remaining = remaining_days(month);
                if remaining == 3 || remaining == 1 {
                    let day_stamp = DateTime::<Utc>::from_timestamp_millis(report.generated_at_ms)
                        .unwrap_or_else(Utc::now)
                        .with_timezone(&Local)
                        .format("%Y-%m-%d")
                        .to_string();
                    let key = format!("billing.{remaining}d.{day_stamp}");
                    if self.mark_if_new(&key) {
                        events.push(NotificationEvent {
                            id: key,
                            title: if zh {
                                "Antigravity 订阅即将续费".to_string()
                            } else {
                                "Antigravity subscription renewal soon".to_string()
                            },
                            body: if zh {
                                format!(
                                    "距离本账单周期结束还剩 {remaining} 天（每月 {} 日）。",
                                    prefs.billing_day
                                )
                            } else {
                                format!(
                                    "{remaining} day(s) left in your current billing cycle (day {}).",
                                    prefs.billing_day
                                )
                            },
                            severity: NotificationSeverity::Info,
                        });
                    }
                }
            }
        }

        // 3. Hard routing anomaly notifications (unread hard alerts only).
        if prefs.enable_routing_alerts
            && report.routing_summary.status == RoutingHealthStatus::Hard
            && report.unread_routing_hard_count > 0
        {
            if let Some(ref latest) = report.routing_summary.latest_anomaly {
                let key = format!(
                    "routing.{}.{}",
                    report.routing_summary.latest_session_id.as_deref().unwrap_or("unknown"),
                    latest.anchor_timestamp_ms
                );
                if self.mark_if_new(&key) {
                    events.push(NotificationEvent {
                        id: key,
                        title: if zh {
                            "检测到模型路由异常".to_string()
                        } else {
                            "Model routing anomaly detected".to_string()
                        },
                        body: if zh {
                            latest.summary_zh.clone()
                        } else {
                            latest.summary_en.clone()
                        },
                        severity: NotificationSeverity::Warning,
                    });
                }
            }
        }

        events
    }

    fn mark_if_new(&mut self, key: &str) -> bool {
        if self.sent_set.contains(key) {
            return false;
        }
        self.sent_set.insert(key.to_string());
        self.sent_order.push_back(key.to_string());
        if self.sent_order.len() > 120 {
            while self.sent_order.len() > 80 {
                if let Some(old) = self.sent_order.pop_front() {
                    self.sent_set.remove(&old);
                }
            }
        }
        true
    }
}

fn remaining_days(month: &PeriodSummary) -> u32 {
    month.total_days.saturating_sub(month.elapsed_days)
}
