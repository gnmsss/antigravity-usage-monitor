use usage_core::{AppPreferences, MonitorSnapshot, QuotaLevel, TaskbarMetrics};

/// Formats compact single-line text used by Linux GNOME `X-Ayatana-Label`, Waybar,
/// Polybar, and status scripts.
pub fn format_compact_bar_label(metrics: &TaskbarMetrics) -> String {
    let mut parts: Vec<String> = Vec::new();
    if metrics.show_running_agents && metrics.running_agents > 0 {
        parts.push(format!("●{}", metrics.running_agents));
    }
    if metrics.columns.is_empty() {
        parts.push(format!("{} {}", metrics.top_label, metrics.top_value));
        parts.push(format!("{} {}", metrics.bottom_label, metrics.bottom_value));
        parts.push(metrics.spend_value.clone());
    } else {
        for col in &metrics.columns {
            if col.short_label.is_empty() {
                parts.push(col.value.clone());
            } else {
                parts.push(format!("{} {}", col.short_label, col.value));
            }
        }
    }
    parts.join(" · ")
}

fn quota_level_css_class(level: QuotaLevel) -> &'static str {
    match level {
        QuotaLevel::Safe => "safe",
        QuotaLevel::Moderate => "moderate",
        QuotaLevel::Warning => "warning",
        QuotaLevel::High => "high",
        QuotaLevel::Critical => "critical",
    }
}

/// Builds a Waybar / Polybar / KDE Plasmoid compatible JSON status object from a live snapshot.
/// Preserves backward-compatible keys (`text`, `tooltip`, `todayUsd`, `runningAgents`,
/// `hasOfficialQuota`) while adding Waybar `alt`, `class`, `percentage`, and structured columns.
pub fn build_bar_json(snapshot: &MonitorSnapshot, prefs: &AppPreferences) -> serde_json::Value {
    let metrics = snapshot.taskbar_metrics_with_prefs(prefs);
    let compact = format_compact_bar_label(&metrics);
    let text = format!("✦ {compact}");

    let level_class = quota_level_css_class(metrics.top_level);
    let mut classes = vec![level_class];
    if metrics.running_agents > 0 {
        classes.push("running");
    }
    if snapshot.quota.is_syncing {
        classes.push("syncing");
    }
    if !snapshot.quota.is_official_bridge_ready {
        classes.push("unbridged");
    }

    let percentage = (metrics.primary_fraction.clamp(0.0, 1.0) * 100.0).floor() as u32;
    let columns_json: Vec<serde_json::Value> = metrics
        .columns
        .iter()
        .map(|col| {
            serde_json::json!({
                "id": col.id,
                "topLabel": col.top_label,
                "shortLabel": col.short_label,
                "value": col.value,
                "darkHex": format!("#{:06X}", col.dark_hex),
                "lightHex": format!("#{:06X}", col.light_hex),
            })
        })
        .collect();

    serde_json::json!({
        "text": text,
        "label": compact,
        "alt": level_class,
        "tooltip": metrics.tooltip,
        "class": classes,
        "percentage": percentage,
        "topLabel": metrics.top_label,
        "topValue": metrics.top_value,
        "bottomLabel": metrics.bottom_label,
        "bottomValue": metrics.bottom_value,
        "spendValue": metrics.spend_value,
        "todayUsd": snapshot.spend_day.estimated_cost_usd,
        "runningAgents": metrics.running_agents,
        "hasOfficialQuota": snapshot.quota.is_official_bridge_ready,
        "planTier": snapshot.quota.plan_tier,
        "columns": columns_json,
    })
}

/// Builds the lightweight runtime status JSON written on every native host update for
/// read-only consumers like the KDE Plasma Plasmoid.
pub fn build_runtime_status_json(
    metrics: &TaskbarMetrics,
    is_syncing: bool,
) -> serde_json::Value {
    let compact = format_compact_bar_label(metrics);
    let level_class = quota_level_css_class(metrics.top_level);
    let percentage = (metrics.primary_fraction.clamp(0.0, 1.0) * 100.0).floor() as u32;
    let columns_json: Vec<serde_json::Value> = metrics
        .columns
        .iter()
        .map(|col| {
            serde_json::json!({
                "id": col.id,
                "topLabel": col.top_label,
                "shortLabel": col.short_label,
                "value": col.value,
                "darkHex": format!("#{:06X}", col.dark_hex),
                "lightHex": format!("#{:06X}", col.light_hex),
            })
        })
        .collect();

    serde_json::json!({
        "version": 1,
        "text": format!("✦ {compact}"),
        "label": compact,
        "tooltip": metrics.tooltip,
        "level": level_class,
        "percentage": percentage,
        "topLabel": metrics.top_label,
        "topValue": metrics.top_value,
        "bottomLabel": metrics.bottom_label,
        "bottomValue": metrics.bottom_value,
        "spendValue": metrics.spend_value,
        "runningAgents": metrics.running_agents,
        "showRunningAgents": metrics.show_running_agents,
        "isSyncing": is_syncing,
        "columns": columns_json,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_json_contains_waybar_and_structured_fields() {
        let snap = MonitorSnapshot::demo_poc(1);
        let prefs = AppPreferences::default();
        let val = build_bar_json(&snap, &prefs);
        assert!(val["text"].as_str().is_some_and(|s| s.starts_with("✦ ")));
        assert!(val["tooltip"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(val["class"].as_array().is_some_and(|a| !a.is_empty()));
        assert!(val["columns"].as_array().is_some_and(|a| !a.is_empty()));
        assert_eq!(val["hasOfficialQuota"], true);
    }
}
