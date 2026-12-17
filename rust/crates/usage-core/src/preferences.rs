use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::fs_safe::{VersionedLoadResult, load_versioned_json, save_private_file_atomic};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FloatingWidgetMode {
    Ball,
    Capsule,
}

impl FloatingWidgetMode {
    pub fn toggled(self) -> Self {
        match self {
            Self::Ball => Self::Capsule,
            Self::Capsule => Self::Ball,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapEdge {
    None,
    Left,
    Right,
    Top,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum CurrencyCode {
    Usd,
    Cny,
}

impl CurrencyCode {
    pub fn toggled(self) -> Self {
        match self {
            Self::Usd => Self::Cny,
            Self::Cny => Self::Usd,
        }
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Self::Usd => "$",
            Self::Cny => "¥",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    System,
    Dark,
    Light,
}

impl ThemePreference {
    pub const ALL: [Self; 3] = [Self::System, Self::Dark, Self::Light];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Dark => "深色",
            Self::Light => "浅色",
        }
    }

    pub fn resolve_is_light(self, system_is_light: bool) -> bool {
        match self {
            Self::System => system_is_light,
            Self::Dark => false,
            Self::Light => true,
        }
    }

    pub fn next_cycle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::System,
            Self::System => Self::Dark,
        }
    }
}

fn default_theme() -> ThemePreference {
    ThemePreference::Dark
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AppLanguage {
    Zh,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SectionDensity {
    Detailed,
    Simple,
    Hidden,
}

impl SectionDensity {
    pub const ALL: [Self; 3] = [Self::Detailed, Self::Simple, Self::Hidden];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Detailed => "详细",
            Self::Simple => "简洁",
            Self::Hidden => "隐藏",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

fn default_density_detailed() -> SectionDensity {
    SectionDensity::Detailed
}

fn default_density_simple() -> SectionDensity {
    SectionDensity::Simple
}

fn default_refresh_interval() -> u32 {
    15
}

fn default_opacity() -> f32 {
    0.94
}

fn default_cny_rate() -> f64 {
    7.2
}

fn default_currency() -> CurrencyCode {
    CurrencyCode::Usd
}

fn default_language() -> AppLanguage {
    AppLanguage::Zh
}

fn default_floating_mode() -> FloatingWidgetMode {
    FloatingWidgetMode::Capsule
}

fn default_snap_edge() -> SnapEdge {
    SnapEdge::Right
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPreferences {
    /// Embed the dual-row widget inside Windows `Shell_TrayWnd` left of `TrayNotifyWnd`.
    #[serde(default = "default_true")]
    pub taskbar_dock_enabled: bool,
    /// Horizontal offset adjustment in logical pixels (negative moves further left).
    #[serde(default)]
    pub taskbar_offset_px: i32,
    /// Show the always-on-top desktop floating ball/capsule.
    #[serde(default = "default_true")]
    pub floating_widget_enabled: bool,
    #[serde(default = "default_floating_mode")]
    pub floating_mode: FloatingWidgetMode,
    /// Automatically tuck the floating widget partially off-edge when snapped.
    #[serde(default = "default_true")]
    pub floating_auto_hide_on_edge: bool,
    /// Persisted floating widget opacity in `[0.55, 1.0]`.
    #[serde(default = "default_opacity")]
    pub floating_opacity: f32,
    /// Last known screen position (physical pixels) for multi-monitor restore.
    #[serde(default)]
    pub floating_origin_px: Option<(i32, i32)>,
    #[serde(default = "default_snap_edge")]
    pub floating_snap_edge: SnapEdge,
    /// Billing cycle start day (`1..=31`), or `0` for rolling 30-day window.
    #[serde(default)]
    pub billing_day: i32,
    #[serde(default = "default_currency")]
    pub currency: CurrencyCode,
    #[serde(default = "default_cny_rate")]
    pub cny_rate: f64,
    #[serde(default = "default_language")]
    pub language: AppLanguage,
    #[serde(default = "default_theme")]
    pub theme: ThemePreference,
    /// Periodically run silent background ConPTY `agy` sync when snapshot is stale/missing.
    #[serde(default = "default_true")]
    pub auto_sync_official_quota: bool,
    #[serde(default = "default_true")]
    pub enable_usage_alerts: bool,
    #[serde(default = "default_true")]
    pub enable_routing_alerts: bool,
    #[serde(default = "default_true")]
    pub enable_billing_reminders: bool,
    #[serde(default)]
    pub launch_at_login: bool,

    // --- Mac-parity status bar & floating capsule metric visibility toggles ---
    #[serde(default = "default_true")]
    pub show_running_agents_in_bar: bool,
    #[serde(default = "default_true")]
    pub show_five_hour_in_bar: bool,
    #[serde(default = "default_true")]
    pub show_weekly_in_bar: bool,
    #[serde(default = "default_false")]
    pub show_cache_rate_in_bar: bool,
    #[serde(default = "default_true")]
    pub show_today_cost_in_bar: bool,
    #[serde(default = "default_false")]
    pub show_context_in_bar: bool,

    // --- Mac-parity main panel per-section density controls ---
    #[serde(default = "default_density_simple")]
    pub processes_density: SectionDensity,
    #[serde(default = "default_density_detailed")]
    pub quota_density: SectionDensity,
    #[serde(default = "default_true")]
    pub show_output_speed: bool,
    #[serde(default = "default_density_detailed")]
    pub speed_density: SectionDensity,
    #[serde(default = "default_density_detailed")]
    pub spend_density: SectionDensity,

    /// Background local refresh interval in seconds (`10..=300`, default `15`).
    #[serde(default = "default_refresh_interval")]
    pub refresh_interval_seconds: u32,
    /// Automatically check GitHub Releases for new versions every 4 hours.
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    /// Version explicitly skipped by the user (a newer release will notify again).
    #[serde(default)]
    pub dismissed_update_version: String,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            taskbar_dock_enabled: true,
            taskbar_offset_px: 0,
            floating_widget_enabled: true,
            floating_mode: FloatingWidgetMode::Capsule,
            floating_auto_hide_on_edge: true,
            floating_opacity: 0.94,
            floating_origin_px: None,
            floating_snap_edge: SnapEdge::Right,
            billing_day: 0,
            currency: CurrencyCode::Usd,
            cny_rate: 7.2,
            language: AppLanguage::Zh,
            theme: ThemePreference::Dark,
            auto_sync_official_quota: true,
            enable_usage_alerts: true,
            enable_routing_alerts: true,
            enable_billing_reminders: true,
            launch_at_login: false,
            show_running_agents_in_bar: true,
            show_five_hour_in_bar: true,
            show_weekly_in_bar: true,
            show_cache_rate_in_bar: false,
            show_today_cost_in_bar: true,
            show_context_in_bar: false,
            processes_density: SectionDensity::Simple,
            quota_density: SectionDensity::Detailed,
            show_output_speed: true,
            speed_density: SectionDensity::Detailed,
            spend_density: SectionDensity::Detailed,
            refresh_interval_seconds: 15,
            auto_check_updates: true,
            dismissed_update_version: String::new(),
        }
    }
}

impl AppPreferences {
    pub fn adjust_taskbar_offset(&mut self, delta: i32) {
        self.taskbar_offset_px = (self.taskbar_offset_px + delta).clamp(-400, 120);
    }

    pub fn set_billing_day(&mut self, day: i32) {
        self.billing_day = if (1..=31).contains(&day) { day } else { 0 };
    }

    pub fn format_money(&self, usd: f64) -> String {
        let safe = if usd.is_finite() { usd.max(0.0) } else { 0.0 };
        match self.currency {
            CurrencyCode::Usd => format!("${safe:.2}"),
            CurrencyCode::Cny => {
                let rate = if self.cny_rate.is_finite() && self.cny_rate > 0.1 {
                    self.cny_rate
                } else {
                    7.2
                };
                format!("¥{:.2}", safe * rate)
            }
        }
    }

    pub fn format_money_compact(&self, usd: f64) -> String {
        let safe = if usd.is_finite() { usd.max(0.0) } else { 0.0 };
        let (sym, val) = match self.currency {
            CurrencyCode::Usd => ("$", safe),
            CurrencyCode::Cny => {
                let rate = if self.cny_rate.is_finite() && self.cny_rate > 0.1 {
                    self.cny_rate
                } else {
                    7.2
                };
                ("¥", safe * rate)
            }
        };
        if val >= 1000.0 {
            format!("{sym}{:.1}k", val / 1000.0)
        } else if val >= 100.0 {
            format!("{sym}{val:.0}")
        } else if val >= 10.0 {
            format!("{sym}{val:.1}")
        } else {
            format!("{sym}{val:.2}")
        }
    }

    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreferencesFile {
    version: u32,
    updated_at: String,
    preferences: AppPreferences,
}

fn validate_preferences_file(raw: &serde_json::Value) -> Option<PreferencesFile> {
    let obj = raw.as_object()?;
    if obj.get("version")?.as_u64()? != 1 {
        return None;
    }
    let prefs_val = obj.get("preferences")?;
    let mut prefs: AppPreferences = serde_json::from_value(prefs_val.clone()).ok()?;
    prefs.taskbar_offset_px = prefs.taskbar_offset_px.clamp(-400, 120);
    prefs.floating_opacity = prefs.floating_opacity.clamp(0.55, 1.0);
    if !prefs.cny_rate.is_finite() || !(1.0..=50.0).contains(&prefs.cny_rate) {
        prefs.cny_rate = 7.2;
    }
    if !(0..=31).contains(&prefs.billing_day) {
        prefs.billing_day = 0;
    }
    prefs.refresh_interval_seconds = prefs.refresh_interval_seconds.clamp(10, 300);
    let updated_at = obj
        .get("updatedAt")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    Some(PreferencesFile {
        version: 1,
        updated_at,
        preferences: prefs,
    })
}

pub struct PreferencesStore {
    pub file_path: PathBuf,
    read_only_future_version: bool,
}

impl PreferencesStore {
    pub fn new(file_path: PathBuf) -> Self {
        Self {
            file_path,
            read_only_future_version: false,
        }
    }

    pub fn load(&mut self) -> AppPreferences {
        let now_ms = Utc::now().timestamp_millis();
        match load_versioned_json(
            &self.file_path,
            1,
            validate_preferences_file,
            now_ms,
            512 * 1024,
            false,
        ) {
            VersionedLoadResult::Loaded(file) => file.preferences,
            VersionedLoadResult::FutureVersion => {
                self.read_only_future_version = true;
                AppPreferences::default()
            }
            VersionedLoadResult::Empty | VersionedLoadResult::Unreadable => {
                AppPreferences::default()
            }
        }
    }

    pub fn save(&self, prefs: &AppPreferences) -> bool {
        if self.read_only_future_version {
            return false;
        }
        let payload = PreferencesFile {
            version: 1,
            updated_at: DateTime::<Utc>::from_timestamp_millis(Utc::now().timestamp_millis())
                .unwrap_or_else(Utc::now)
                .to_rfc3339(),
            preferences: prefs.clone(),
        };
        let Ok(bytes) = serde_json::to_vec_pretty(&payload) else {
            return false;
        };
        save_private_file_atomic(&self.file_path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_and_offset_clamping() {
        let mut prefs = AppPreferences::default();
        prefs.adjust_taskbar_offset(-500);
        assert_eq!(prefs.taskbar_offset_px, -400);
        prefs.adjust_taskbar_offset(999);
        assert_eq!(prefs.taskbar_offset_px, 120);

        let json = prefs.to_json_pretty().expect("serialize prefs");
        let parsed = AppPreferences::from_json(&json).expect("deserialize prefs");
        assert_eq!(parsed, prefs);
    }

    #[test]
    fn preferences_store_persists_and_respects_future_version() {
        let path = std::env::temp_dir().join(format!(
            "aum-prefs-test-{}.json",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let store = PreferencesStore::new(path.clone());
        let mut prefs = AppPreferences::default();
        prefs.currency = CurrencyCode::Cny;
        prefs.billing_day = 15;
        prefs.taskbar_offset_px = -40;
        assert!(store.save(&prefs));

        let mut store2 = PreferencesStore::new(path.clone());
        let loaded = store2.load();
        assert_eq!(loaded.currency, CurrencyCode::Cny);
        assert_eq!(loaded.billing_day, 15);
        assert_eq!(loaded.taskbar_offset_px, -40);

        // Future version must never be overwritten
        let future_json = r#"{"version":99,"updatedAt":"2099-01-01T00:00:00Z","preferences":{}}"#;
        std::fs::write(&path, future_json).unwrap();
        let mut store3 = PreferencesStore::new(path.clone());
        let _ = store3.load();
        assert!(!store3.save(&prefs));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), future_json);

        let _ = std::fs::remove_file(&path);
    }
}
