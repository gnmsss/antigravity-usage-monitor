use std::collections::HashSet;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, MouseButton,
    Render, SharedString, Subscription, Window, div, linear_color_stop, linear_gradient, prelude::*,
    px, relative, rgba,
};
use platform::PlatformEvent;
use usage_core::{
    AppPreferences, CollaborationMode, CollaborationModeSummary, CurrencyCode, MonitorSnapshot,
    QuotaBucket, QuotaSummary, RoutingHealthStatus, RoutingSeverity, SessionChildItem,
    SessionContextSummary, SessionDetailsBuildResult, SessionRequestItem, SessionSource,
    SessionUsageItem, SpendPeriod, SpendSummary, ThemePreference, format_compact_tokens,
    format_relative_age, parse_iso8601_ms,
};

use crate::state::{AppState, handle_platform_event};
use crate::theme::{DashColors, hex};
use crate::ui::panel::compact_plan_tier_label;
use crate::ui::star_icon::{four_point_star, sparkline_canvas_themed, speed_dot_chart_canvas};

pub const DASHBOARD_WIDTH_DIP: f32 = 1180.0;
pub const DASHBOARD_HEIGHT_DIP: f32 = 760.0;

const RAIL_WIDTH_DIP: f32 = 346.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionSortKey {
    Tokens,
    Cache,
    Cost,
    Updated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestSortKey {
    Turn,
    Context,
    Output,
    Cache,
    Cost,
    Ttft,
    Duration,
    Speed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortDir {
    Desc,
    Asc,
}

impl SortDir {
    fn toggled(self) -> Self {
        match self {
            Self::Desc => Self::Asc,
            Self::Asc => Self::Desc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestFilter {
    All,
    Top5,
    Compactions,
    Anomalies,
}

pub struct DashboardWindowView {
    state: Entity<AppState>,
    focus_handle: FocusHandle,
    search_query: String,
    search_focused: bool,
    only_running: bool,
    grouped_by_root: bool,
    expanded_trees: HashSet<String>,
    sort_by: SessionSortKey,
    sort_dir: SortDir,
    requests_expanded: bool,
    request_filter: RequestFilter,
    request_sort_by: RequestSortKey,
    request_sort_dir: SortDir,
    show_speed_dot_chart: bool,
    show_all_models: bool,
    unused_3p_expanded: bool,
    copied_session: Option<(String, Instant)>,
    last_titlebar_dark: Option<bool>,
    _subscriptions: Vec<Subscription>,
}

impl DashboardWindowView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let initial_dark = !state
            .read(cx)
            .prefs
            .theme
            .resolve_is_light(platform::is_system_light_app_theme());
        configure_platform_dashboard_chrome(window, initial_dark);

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let state_sub = cx.observe(&state, |_, _, cx| {
            cx.notify();
        });

        let state_for_close = state.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let handle = window.window_handle();
            state_for_close.update(cx, |s, cx| {
                s.mark_dashboard_closed(handle, cx);
            });
            true
        });

        Self {
            state,
            focus_handle,
            search_query: String::new(),
            search_focused: false,
            only_running: false,
            grouped_by_root: true,
            expanded_trees: HashSet::new(),
            sort_by: SessionSortKey::Updated,
            sort_dir: SortDir::Desc,
            requests_expanded: false,
            request_filter: RequestFilter::All,
            request_sort_by: RequestSortKey::Turn,
            request_sort_dir: SortDir::Desc,
            show_speed_dot_chart: false,
            show_all_models: false,
            unused_3p_expanded: false,
            copied_session: None,
            last_titlebar_dark: Some(initial_dark),
            _subscriptions: vec![state_sub],
        }
    }

    fn dispatch(&self, ev: PlatformEvent, cx: &mut Context<Self>) {
        let state = self.state.clone();
        cx.defer(move |cx| {
            handle_platform_event(&state, ev, cx);
        });
    }

    fn copy_session_id(&mut self, cid: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(cid.clone()));
        self.copied_session = Some((cid, Instant::now()));
        cx.notify();
    }

    fn is_copied_recently(&self, cid: &str) -> bool {
        self.copied_session
            .as_ref()
            .is_some_and(|(id, at)| id == cid && at.elapsed() < Duration::from_secs(2))
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        if !self.search_focused {
            return;
        }
        let key = ev.keystroke.key.as_str();
        if key == "escape" {
            if !self.search_query.is_empty() {
                self.search_query.clear();
            } else {
                self.search_focused = false;
            }
            cx.notify();
            return;
        }
        if key == "backspace" {
            self.search_query.pop();
            cx.notify();
            return;
        }
        if ev.keystroke.modifiers.control && key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                let clean = text.trim();
                if !clean.is_empty() {
                    self.search_query.push_str(clean);
                    cx.notify();
                }
            }
            return;
        }
        if !ev.keystroke.modifiers.control && !ev.keystroke.modifiers.alt {
            if let Some(ref ch) = ev.keystroke.key_char {
                if !ch.chars().any(|c| c.is_control()) {
                    self.search_query.push_str(ch);
                    cx.notify();
                }
            }
        }
    }
}

fn configure_platform_dashboard_chrome(window: &Window, dark_mode: bool) {
    #[cfg(target_os = "windows")]
    {
        use platform::windows::window_ext::{
            hwnd_from_raw, set_immersive_dark_titlebar, set_window_app_icon,
        };
        use raw_window_handle::HasWindowHandle;

        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            if let Some(hwnd) = hwnd_from_raw(handle.as_raw()) {
                set_immersive_dark_titlebar(hwnd, dark_mode);
                set_window_app_icon(hwnd);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::HasWindowHandle;
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            platform::macos::panel_ext::set_window_dark_appearance(handle.as_raw(), dark_mode);
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (window, dark_mode);
}

fn sync_platform_titlebar_dark(window: &Window, dark_mode: bool) {
    #[cfg(target_os = "windows")]
    {
        use platform::windows::window_ext::{hwnd_from_raw, set_immersive_dark_titlebar};
        use raw_window_handle::HasWindowHandle;

        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            if let Some(hwnd) = hwnd_from_raw(handle.as_raw()) {
                set_immersive_dark_titlebar(hwnd, dark_mode);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::HasWindowHandle;
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            platform::macos::panel_ext::set_window_dark_appearance(handle.as_raw(), dark_mode);
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (window, dark_mode);
}

fn child_to_flat_session(parent: &SessionUsageItem, ch: &SessionChildItem) -> SessionUsageItem {
    SessionUsageItem {
        conversation_id: ch.conversation_id.clone(),
        short_id: ch.short_id.clone(),
        title: ch.title.clone(),
        source: parent.source,
        source_label: parent.source_label.clone(),
        primary_model: ch.primary_model.clone(),
        display_model: ch.display_model.clone(),
        estimated_cost_usd: ch.estimated_cost_usd,
        uncached_input_cost_usd: ch.uncached_input_cost_usd,
        output_cost_usd: ch.output_cost_usd,
        cache_read_cost_usd: ch.cache_read_cost_usd,
        cache_savings_usd: ch.cache_savings_usd,
        uncached_input_tokens: ch.uncached_input_tokens,
        cache_read_tokens: ch.cache_read_tokens,
        output_tokens: ch.output_tokens,
        thinking_tokens: ch.thinking_tokens,
        thinking_share: ch.thinking_share,
        total_tokens: ch.total_tokens,
        cache_hit_rate: ch.cache_hit_rate,
        turn_count: ch.turn_count,
        last_updated_at: ch.last_updated_at.clone(),
        is_running: ch.is_running,
        subagent_count: 0,
        collaboration_mode: ch.mode,
        agent_name: if ch.agent_name.is_empty() {
            None
        } else {
            Some(ch.agent_name.clone())
        },
        parent_conversation_id: Some(parent.conversation_id.clone()),
        root_conversation_id: parent.conversation_id.clone(),
        child_sessions: None,
        subtree_estimated_cost_usd: None,
        subtree_total_tokens: None,
        subtree_turn_count: None,
        subtree_last_updated_at: None,
        dominant_child_mode: None,
        child_primary_model: None,
        child_primary_display_model: None,
        has_model_drift: None,
        output_speed: ch.output_speed.clone(),
        context_summary: ch.context_summary.clone(),
        peak_request: ch.peak_request.clone(),
        routing_health: ch.routing_health.clone(),
    }
}

fn resolve_focused_session(
    snapshot: &MonitorSnapshot,
    selected_id: Option<&str>,
) -> (Option<SessionUsageItem>, bool, Option<String>) {
    let default_sess = snapshot
        .active_session_id
        .as_deref()
        .and_then(|aid| snapshot.sessions.iter().find(|s| s.conversation_id == aid))
        .or_else(|| snapshot.sessions.first());
    let default_id = default_sess.map(|s| s.conversation_id.clone());

    if let Some(sel) = selected_id {
        if let Some(root) = snapshot.sessions.iter().find(|s| s.conversation_id == sel) {
            let locked = default_id.as_deref() != Some(root.conversation_id.as_str());
            return (Some(root.clone()), locked, default_id);
        }
        for parent in &snapshot.sessions {
            if let Some(ch) = parent
                .child_sessions
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .find(|c| c.conversation_id == sel)
            {
                let locked = default_id.as_deref() != Some(ch.conversation_id.as_str());
                return (Some(child_to_flat_session(parent, ch)), locked, default_id);
            }
        }
    }

    (default_sess.cloned(), false, default_id)
}

impl Render for DashboardWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app_state = self.state.read(cx);
        let hub_connected = app_state.hub_settings.mode == usage_core::HubRunMode::Connected;
        let hub_states = app_state.hub_states.clone();
        let snapshot = app_state.snapshot.clone();
        let prefs = app_state.prefs.clone();
        let period = app_state.selected_period;
        let is_refreshing = app_state.is_refreshing;
        let sync_in_progress = app_state.sync_in_progress;
        let selected_session_id = app_state.dashboard_selected_session_id.clone();
        let loaded_details = app_state.loaded_session_details.clone();
        let loading_session_id = app_state.loading_session_id.clone();
        let spend = snapshot.spend_for(period).clone();

        let is_light = prefs
            .theme
            .resolve_is_light(platform::is_system_light_app_theme());
        let want_dark_titlebar = !is_light;
        if self.last_titlebar_dark != Some(want_dark_titlebar) {
            self.last_titlebar_dark = Some(want_dark_titlebar);
            sync_platform_titlebar_dark(window, want_dark_titlebar);
        }
        let c = DashColors::new(is_light);

        let (focused_session, is_manual_lock, default_session_id) =
            resolve_focused_session(&snapshot, selected_session_id.as_deref());

        let focused_details = focused_session.as_ref().and_then(|sel| {
            loaded_details
                .as_ref()
                .and_then(|(cid, res)| (cid == &sel.conversation_id).then_some(res))
        });
        let focused_loading = focused_session.as_ref().is_some_and(|sel| {
            loading_session_id.as_deref() == Some(sel.conversation_id.as_str())
        });

        let now_ms = if snapshot.generated_at_ms > 0 {
            snapshot.generated_at_ms
        } else {
            Utc::now().timestamp_millis()
        };

        div()
            .id("dashboard-window-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                this.handle_key_down(ev, cx);
            }))
            .size_full()
            .bg(c.window_bg)
            .text_color(c.text)
            .font_family(platform::ui_font_family())
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_top_bar(&snapshot, &prefs, is_refreshing, c, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(self.render_left_rail(
                        &snapshot,
                        &spend,
                        period,
                        &prefs,
                        sync_in_progress,
                        now_ms,
                        c,
                        cx,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .bg(c.pane_bg)
                            .child(self.render_focus_session(
                                focused_session.as_ref(),
                                is_manual_lock,
                                focused_details,
                                focused_loading,
                                &prefs,
                                now_ms,
                                c,
                                cx,
                            ))
                            .when(
                                hub_connected
                                    && hub_states.iter().any(|s| s.enabled && s.snapshot.is_some()),
                                |el| {
                                    el.child(self.render_hub_overview_card(
                                        &hub_states,
                                        &prefs,
                                        c,
                                        cx,
                                    ))
                                },
                            )
                            .child(self.render_sessions_section(
                                &snapshot,
                                focused_session
                                    .as_ref()
                                    .map(|s| s.conversation_id.as_str()),
                                default_session_id.as_deref(),
                                &prefs,
                                now_ms,
                                c,
                                cx,
                            )),
                    ),
            )
    }
}

impl DashboardWindowView {
    fn render_top_bar(
        &self,
        snapshot: &MonitorSnapshot,
        prefs: &AppPreferences,
        is_refreshing: bool,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plan_label = compact_plan_tier_label(&snapshot.quota.plan_tier);
        let badge_bg = if snapshot.quota.is_official_bridge_ready {
            linear_gradient(
                135.0,
                linear_color_stop(hex(0x3B82F6, 1.0), 0.0),
                linear_color_stop(hex(0x6366F1, 1.0), 1.0),
            )
        } else {
            linear_gradient(
                135.0,
                linear_color_stop(hex(0x475569, 0.95), 0.0),
                linear_color_stop(hex(0x64748B, 0.95), 1.0),
            )
        };

        let unread_total = snapshot.routing_alerts.unread_hard_count
            + snapshot.routing_alerts.unread_suspected_count;
        let has_hard = snapshot.routing_alerts.unread_hard_count > 0;
        let latest_anomaly_cid = snapshot.routing_alerts.latest_session_id.clone();

        let st_theme = self.state.clone();
        let st_currency = self.state.clone();
        let on_settings = cx.listener(|this, _, _, cx| {
            this.dispatch(PlatformEvent::OpenSettings, cx);
        });
        let on_refresh = cx.listener(|this, _, _, cx| {
            this.dispatch(PlatformEvent::RefreshNow, cx);
        });

        let theme_pill_label = match prefs.theme {
            ThemePreference::Light => "☀ 浅色",
            ThemePreference::Dark => "☾ 深色",
            ThemePreference::System => "◐ 跟随系统",
        };

        div()
            .flex_shrink_0()
            .h(px(46.0))
            .px(px(18.0))
            .bg(c.top_bar_bg)
            .border_b_1()
            .border_color(c.divider)
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .child(four_point_star(16.0, c.accent))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Antigravity 用量"),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .h(px(19.0))
                            .rounded_full()
                            .bg(badge_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgba(0xFFFFFFFF))
                            .child(plan_label),
                    )
                    .when(snapshot.running_agent_count > 0, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(11.5))
                                .text_color(c.secondary)
                                .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(c.accent))
                                .child(format!("{} 运行中", snapshot.running_agent_count)),
                        )
                    })
                    .when_some(snapshot.quota.email.clone(), |el, email| {
                        el.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(c.tertiary)
                                .child(email),
                        )
                    })
                    .when(unread_total > 0, |el| {
                        let (bg, fg, border) = if has_hard {
                            (c.badge_hard_bg, c.badge_hard_fg, hex(0xE5584F, 0.42))
                        } else {
                            (c.badge_suspect_bg, c.badge_suspect_fg, hex(0xE3A24B, 0.42))
                        };
                        let label = if has_hard {
                            format!("模型异常 {unread_total}")
                        } else {
                            format!("疑似降级 {unread_total}")
                        };
                        el.child(
                            div()
                                .id("dash-top-routing-pill")
                                .px(px(8.0))
                                .py(px(2.5))
                                .rounded_full()
                                .bg(bg)
                                .border_1()
                                .border_color(border)
                                .cursor_pointer()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.requests_expanded = true;
                                        this.request_filter = RequestFilter::Anomalies;
                                        if let Some(ref cid) = latest_anomaly_cid {
                                            let cid_cl = cid.clone();
                                            this.state.update(cx, |s, cx| {
                                                s.select_dashboard_session(Some(cid_cl), true, cx);
                                            });
                                        }
                                        cx.notify();
                                    }),
                                )
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(fg)
                                .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(fg))
                                .child(label),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(
                        div()
                            .id("dash-theme-toggle-pill")
                            .px(px(8.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .bg(c.control_bg)
                            .border_1()
                            .border_color(c.control_border)
                            .cursor_pointer()
                            .hover(|s| s.bg(c.row_hover_bg))
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                st_theme.update(cx, |s, cx| {
                                    s.prefs.theme = s.prefs.theme.next_cycle();
                                    s.persist_preferences();
                                    cx.notify();
                                });
                            })
                            .text_size(px(11.0))
                            .text_color(c.secondary)
                            .child(theme_pill_label),
                    )
                    .child(
                        div()
                            .id("dash-currency-pill")
                            .px(px(8.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .bg(c.control_bg)
                            .border_1()
                            .border_color(c.control_border)
                            .cursor_pointer()
                            .hover(|s| s.bg(c.row_hover_bg))
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                st_currency.update(cx, |s, cx| {
                                    s.prefs.currency = s.prefs.currency.toggled();
                                    s.persist_preferences();
                                    s.sync_native_host();
                                    cx.notify();
                                });
                            })
                            .text_size(px(11.0))
                            .text_color(c.secondary)
                            .child(match prefs.currency {
                                CurrencyCode::Usd => "$ USD",
                                CurrencyCode::Cny => "¥ CNY",
                            }),
                    )
                    .child(
                        div()
                            .id("dash-open-settings-btn")
                            .px(px(8.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .bg(c.control_bg)
                            .border_1()
                            .border_color(c.control_border)
                            .cursor_pointer()
                            .hover(|s| s.bg(c.row_hover_bg))
                            .on_mouse_down(MouseButton::Left, on_settings)
                            .text_size(px(11.0))
                            .text_color(c.secondary)
                            .child("⚙ 设置"),
                    )
                    .child(
                        div()
                            .id("dash-refresh-btn")
                            .px(px(8.0))
                            .py(px(3.5))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(c.row_hover_bg))
                            .on_mouse_down(MouseButton::Left, on_refresh)
                            .text_size(px(11.5))
                            .text_color(if is_refreshing { c.accent } else { c.secondary })
                            .child(if is_refreshing { "刷新中…" } else { "刚刚  ↻" }),
                    ),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_left_rail(
        &self,
        snapshot: &MonitorSnapshot,
        spend: &SpendSummary,
        active_period: SpendPeriod,
        prefs: &AppPreferences,
        sync_in_progress: bool,
        now_ms: i64,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on_open_settings = cx.listener(|this, _, _, cx| {
            this.state.update(cx, |s, cx| {
                s.set_settings_tab(crate::ui::settings::SettingsTab::General, cx);
            });
            this.dispatch(PlatformEvent::OpenSettings, cx);
        });

        let billing_label = if prefs.billing_day > 0 {
            format!("账单日 · 每月 {} 日", prefs.billing_day)
        } else {
            "账单日 · 近 30 天滚动".to_string()
        };

        div()
            .flex_shrink_0()
            .w(px(RAIL_WIDTH_DIP))
            .min_h_0()
            .bg(c.rail_bg)
            .border_r_1()
            .border_color(c.divider)
            .flex()
            .flex_col()
            .child(
                div()
                    .id("dash-rail-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(self.render_rail_speed(&snapshot.speed, now_ms, c, cx))
                    .child(rail_hairline(c))
                    .child(self.render_rail_quota(&snapshot.quota, sync_in_progress, c, cx))
                    .child(rail_hairline(c))
                    .child(self.render_rail_spend(spend, active_period, prefs, c, cx)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .h(px(36.0))
                    .px(px(14.0))
                    .border_t_1()
                    .border_color(c.divider)
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.0))
                    .child(
                        div()
                            .id("dash-rail-billing-btn")
                            .px(px(6.0))
                            .py(px(2.5))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(c.row_hover_bg))
                            .on_mouse_down(MouseButton::Left, on_open_settings)
                            .text_color(c.secondary)
                            .child(format!("⚙ {billing_label}")),
                    )
                    .child(
                        div()
                            .text_color(c.tertiary)
                            .child(format!("v{}", usage_core::CURRENT_APP_VERSION)),
                    ),
            )
            .into_any_element()
    }

    fn render_hub_overview_card(
        &self,
        hub_states: &[usage_core::HubConnectionRuntimeState],
        prefs: &AppPreferences,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut wrapper = div().flex().flex_col().gap(px(10.0));
        for st in hub_states.iter().filter(|s| s.enabled && s.snapshot.is_some()) {
            let Some(ref snap) = st.snapshot else {
                continue;
            };
            let is_shared = snap.group.mode == usage_core::HubPoolMode::SharedPool;
            let url_open = st.server_url.clone();
            let on_manage = cx.listener(|this, _, _, cx| {
                this.state.update(cx, |s, cx| {
                    s.set_settings_tab(crate::ui::settings::SettingsTab::GroupHub, cx);
                });
                this.dispatch(PlatformEvent::OpenSettings, cx);
            });

            let mut card = div()
                .p(px(14.0))
                .rounded(px(10.0))
                .bg(c.drawer_bg)
                .border_1()
                .border_color(c.divider)
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c.text)
                                        .child(format!("群组看板 · {}", snap.group.name)),
                                )
                                .child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(c.control_bg)
                                        .text_size(px(10.0))
                                        .text_color(c.accent)
                                        .child(snap.group.mode.label_zh()),
                                )
                                .child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(c.control_bg)
                                        .text_size(px(10.0))
                                        .text_color(c.secondary)
                                        .child(st.deploy_hint.label_zh()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(c.secondary)
                                        .child(format!(
                                            "{} 成员 · {} 设备 · 7日 {}",
                                            snap.totals.member_count,
                                            snap.totals.active_devices,
                                            prefs.format_money(snap.totals.week_cost_usd)
                                        )),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("dash-hub-web-{}", st.connection_id)))
                                        .px(px(7.0))
                                        .py(px(2.5))
                                        .rounded(px(5.0))
                                        .bg(c.control_bg)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c.row_hover_bg))
                                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                            let _ = platform::hub_sync::open_hub_dashboard_url(
                                                &url_open,
                                            );
                                        })
                                        .text_size(px(10.5))
                                        .text_color(c.accent)
                                        .child("Web 看板 ↗"),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("dash-hub-cfg-{}", st.connection_id)))
                                        .px(px(7.0))
                                        .py(px(2.5))
                                        .rounded(px(5.0))
                                        .bg(c.control_bg)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c.row_hover_bg))
                                        .on_mouse_down(MouseButton::Left, on_manage)
                                        .text_size(px(10.5))
                                        .text_color(c.secondary)
                                        .child("配置"),
                                ),
                        ),
                );

            for m in snap.members.iter().take(8) {
                let right_detail = if is_shared {
                    format!(
                        "Gemini {:.1}%/{:.0}% · 3P {:.1}%/{:.0}% · 7日 {}",
                        m.gemini_share_of_pool_pct,
                        m.quota_gemini_pct,
                        m.third_party_share_of_pool_pct,
                        m.quota_third_party_pct,
                        prefs.format_money(m.week_cost_usd)
                    )
                } else if let Some(ref iq) = m.independent_quota {
                    if iq.has_snapshot {
                        format!(
                            "Gemini 5h {:.0}% / 周 {:.0}% · 3P 周 {:.0}% · 7日 {}",
                            iq.gemini_5h_used_pct.unwrap_or(0.0),
                            iq.gemini_weekly_used_pct.unwrap_or(0.0),
                            iq.third_party_weekly_used_pct.unwrap_or(0.0),
                            prefs.format_money(m.week_cost_usd)
                        )
                    } else {
                        format!(
                            "{} 台设备 · 7日 {}",
                            m.device_count,
                            prefs.format_money(m.week_cost_usd)
                        )
                    }
                } else {
                    format!(
                        "{} 台设备 · 7日 {}",
                        m.device_count,
                        prefs.format_money(m.week_cost_usd)
                    )
                };

                let status_color = if m.locked || m.gemini_over_quota || m.third_party_over_quota {
                    c.badge_hard_fg
                } else {
                    c.secondary
                };

                let mut left_info = div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.text)
                            .child(m.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(c.tertiary)
                            .child(format!("{} 台设备", m.device_count)),
                    );
                if is_shared && m.is_admin {
                    left_info = left_info.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(c.drawer_bg)
                            .text_size(px(9.0))
                            .text_color(c.accent)
                            .child("管理员"),
                    );
                }
                if m.locked {
                    left_info = left_info.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(c.badge_hard_bg)
                            .text_size(px(9.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.badge_hard_fg)
                            .child("已锁定"),
                    );
                } else if m.gemini_over_quota || m.third_party_over_quota {
                    left_info = left_info.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(c.badge_hard_bg)
                            .text_size(px(9.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.badge_hard_fg)
                            .child("超额"),
                    );
                }

                card = card.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(c.control_bg)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.0))
                        .child(left_info)
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(status_color)
                                .child(right_detail),
                        ),
                );
            }

            wrapper = wrapper.child(card);
        }

        wrapper.into_any_element()
    }

    fn render_rail_speed(
        &self,
        speed: &usage_core::OutputSpeedStats,
        now_ms: i64,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefix = if speed.is_exact_streaming { "" } else { "~" };
        let val_str = if speed.has_data && speed.tokens_per_sec > 0.0 {
            format!("{prefix}{}", speed.tokens_per_sec.round() as u32)
        } else {
            "—".to_string()
        };
        let age_str = format_relative_age(speed.seconds_since_last_reply as f64, true);
        let status_label = if !speed.has_data {
            "暂无采样".to_string()
        } else if speed.is_active {
            format!("生成活跃 · {age_str}")
        } else {
            format!("空闲 · {age_str}")
        };

        let ttft_str = speed.mean_ttft_ms.map(|ms| {
            if ms >= 1000 {
                format!("TTFT {:.1}s", ms as f64 / 1000.0)
            } else {
                format!("TTFT {ms}ms")
            }
        });

        div()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(5.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.secondary)
                            .child("输出速度"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(10.5))
                            .text_color(if speed.is_active {
                                c.live_green
                            } else {
                                c.tertiary
                            })
                            .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(
                                if speed.is_active {
                                    c.live_green
                                } else {
                                    c.tertiary
                                },
                            ))
                            .child(status_label),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(5.0))
                                    .child(
                                        div()
                                            .text_size(px(23.0))
                                            .font_weight(FontWeight::BOLD)
                                            .line_height(px(25.0))
                                            .child(val_str),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(c.secondary)
                                            .child("tok/s"),
                                    )
                                    .when_some(ttft_str, |el, s| {
                                        el.child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(c.tertiary)
                                                .child(format!("· {s}")),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(c.tertiary)
                                    .truncate()
                                    .child(format!("近 5 分钟 · {}", speed.active_model)),
                            ),
                    )
                    .child(if self.show_speed_dot_chart {
                        let s1_label = speed
                            .recent_1h_tok_per_sec
                            .map(|v| format!("{prefix}{} tok/s", v.round() as u32))
                            .unwrap_or_else(|| "—".to_string());
                        div()
                            .id("dash-speed-back-spark")
                            .cursor_pointer()
                            .px(px(5.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(c.row_hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.show_speed_dot_chart = false;
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .flex_col()
                            .items_end()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c.secondary)
                                    .child(s1_label),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(c.tertiary)
                                    .child(format!("近 1 小时 · {} 次", speed.recent_1h_reply_count)),
                            )
                            .into_any_element()
                    } else if speed.sparkline_samples.len() >= 2 {
                        div()
                            .id("dash-speed-open-dots")
                            .cursor_pointer()
                            .rounded(px(5.0))
                            .hover(|s| s.bg(c.row_hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.show_speed_dot_chart = true;
                                    cx.notify();
                                }),
                            )
                            .child(sparkline_canvas_themed(
                                speed.sparkline_samples.clone(),
                                92.0,
                                28.0,
                                c.is_light,
                            ))
                            .into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            )
            .when(
                self.show_speed_dot_chart && !speed.recent_1h_samples.is_empty(),
                |el| {
                    el.child(
                        div()
                            .id("dash-speed-dot-chart")
                            .pt(px(4.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.show_speed_dot_chart = false;
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(speed_dot_chart_canvas(
                                speed.recent_1h_samples.clone(),
                                now_ms,
                                314.0,
                                54.0,
                                c.is_light,
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .text_size(px(9.5))
                                    .text_color(c.tertiary)
                                    .child("1 小时前")
                                    .child("点击切回折线图")
                                    .child("现在"),
                            ),
                    )
                },
            )
            .into_any_element()
    }

    fn render_rail_quota(
        &self,
        quota: &QuotaSummary,
        sync_in_progress: bool,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let st_sync = self.state.clone();
        let status_str = if sync_in_progress || quota.is_syncing {
            "正在同步…".to_string()
        } else if quota.is_official_bridge_ready {
            quota.synced_age_label.clone()
        } else {
            "未配置官方同步".to_string()
        };

        let mut sec = div()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.secondary)
                            .child("用量限额"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(if sync_in_progress {
                                        c.accent
                                    } else {
                                        c.tertiary
                                    })
                                    .child(status_str),
                            )
                            .when(!sync_in_progress, |el| {
                                el.child(
                                    div()
                                        .id("dash-quota-sync-chip")
                                        .px(px(5.5))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .bg(c.control_bg)
                                        .border_1()
                                        .border_color(c.control_border)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(c.row_hover_bg))
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            st_sync.update(cx, |s, cx| {
                                                s.trigger_official_quota_sync(cx)
                                            });
                                        })
                                        .text_size(px(9.5))
                                        .text_color(c.secondary)
                                        .child("同步"),
                                )
                            }),
                    ),
            );

        if quota.is_official_bridge_ready && !quota.buckets.is_empty() {
            let mut gemini_buckets: Vec<&QuotaBucket> = Vec::new();
            let mut tp_buckets: Vec<&QuotaBucket> = Vec::new();
            for b in &quota.buckets {
                if b.short_label == "3P" || b.short_label == "3W" {
                    tp_buckets.push(b);
                } else {
                    gemini_buckets.push(b);
                }
            }

            if !gemini_buckets.is_empty() {
                sec = sec.child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c.accent)
                        .child("Gemini"),
                );
                for b in gemini_buckets {
                    sec = sec.child(render_rail_quota_bucket(b, c));
                }
            }

            if !tp_buckets.is_empty() {
                let all_unused = tp_buckets.iter().all(|b| {
                    b.used_fraction <= 0.0001 && b.reset_label.as_deref() == Some("-")
                });
                if all_unused && !self.unused_3p_expanded {
                    sec = sec.child(
                        div()
                            .id("dash-3p-unused-toggle")
                            .pt(px(2.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.unused_3p_expanded = !this.unused_3p_expanded;
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(c.third_party_title)
                                            .child("第三方模型"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(c.tertiary)
                                            .child("本周期未使用"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(c.tertiary)
                                    .child("0% ▾"),
                            ),
                    );
                } else {
                    sec = sec.child(
                        div()
                            .id("dash-3p-head-toggle")
                            .pt(px(2.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.unused_3p_expanded = !this.unused_3p_expanded;
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c.third_party_title)
                                    .child("第三方模型"),
                            )
                            .when(all_unused, |el| {
                                el.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(c.tertiary)
                                        .child("收起 ▴"),
                                )
                            }),
                    );
                    for b in tp_buckets {
                        sec = sec.child(render_rail_quota_bucket(b, c));
                    }
                }
            }
        } else {
            sec = sec.child(
                div()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(c.control_bg)
                    .text_size(px(11.0))
                    .text_color(c.tertiary)
                    .child("尚未获取官方配额快照，可点击右上角「同步」后台读取 agy CLI 配额。"),
            );
        }

        sec.into_any_element()
    }

    fn render_rail_spend(
        &self,
        spend: &SpendSummary,
        active_period: SpendPeriod,
        prefs: &AppPreferences,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let st_currency = self.state.clone();
        let max_daily = spend
            .daily_points
            .iter()
            .map(|p| p.total_tokens)
            .max()
            .unwrap_or(1)
            .max(1);
        let last_idx = spend.daily_points.len().saturating_sub(1);

        let mut mini_bars = div().flex().items_end().gap(px(3.0)).h(px(30.0));
        for (idx, pt) in spend.daily_points.iter().enumerate() {
            let ratio = (pt.total_tokens as f32 / max_daily as f32).clamp(0.0, 1.0);
            let h = if pt.total_tokens > 0 {
                (ratio * 28.0).max(3.0)
            } else {
                2.0
            };
            let color = if idx == last_idx {
                c.accent
            } else {
                c.bar_muted
            };
            mini_bars = mini_bars.child(div().w(px(5.0)).h(px(h)).rounded(px(1.5)).bg(color));
        }

        let cache_w = (314.0 * spend.cache_hit_rate.clamp(0.0, 1.0) as f32).max(4.0);

        let mut sec = div()
            .px(px(16.0))
            .py(px(12.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.secondary)
                            .child("本期消耗"),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(c.tertiary)
                            .truncate()
                            .child(spend.period_range_label.clone()),
                    ),
            )
            .child(
                div()
                    .p(px(2.5))
                    .rounded(px(8.0))
                    .bg(c.control_bg)
                    .flex()
                    .gap(px(2.0))
                    .child(self.rail_period_tab("本月周期", SpendPeriod::Month, active_period, c))
                    .child(self.rail_period_tab("本周期", SpendPeriod::Week, active_period, c))
                    .child(self.rail_period_tab("每日", SpendPeriod::Day, active_period, c)),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("dash-spend-currency-toggle")
                                            .cursor_pointer()
                                            .rounded(px(5.0))
                                            .hover(|s| s.bg(c.row_hover_bg))
                                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                st_currency.update(cx, |s, cx| {
                                                    s.prefs.currency = s.prefs.currency.toggled();
                                                    s.persist_preferences();
                                                    s.sync_native_host();
                                                    cx.notify();
                                                });
                                            })
                                            .text_size(px(23.0))
                                            .font_weight(FontWeight::BOLD)
                                            .line_height(px(25.0))
                                            .child(prefs.format_money(spend.estimated_cost_usd)),
                                    )
                                    .when_some(spend.projected_cost_usd, |el, proj| {
                                        el.child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(c.tertiary)
                                                .child(format!(
                                                    "预计 {}",
                                                    prefs.format_money_compact(proj)
                                                )),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(c.tertiary)
                                    .truncate()
                                    .child(spend.cycle_progress_label.clone()),
                            ),
                    )
                    .child(mini_bars),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.0))
                    .child(rail_metric("总 Tokens ", &format_compact_tokens(spend.total_tokens), c))
                    .child(rail_metric("请求 ", &spend.request_count.to_string(), c))
                    .child(rail_metric("今日 ", &prefs.format_money(spend.today_cost_usd), c)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(rail_tok_col(
                        "新增输入",
                        &format_compact_tokens(spend.input_tokens),
                        c.input_dot,
                        c,
                    ))
                    .child(rail_tok_col(
                        "输出",
                        &format_compact_tokens(spend.output_tokens),
                        c.output_dot,
                        c,
                    ))
                    .child(rail_tok_col(
                        "缓存命中",
                        &format_compact_tokens(spend.cache_read_tokens),
                        c.accent,
                        c,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.0))
                            .child(div().text_color(c.secondary).child("缓存命中率"))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_color(c.tertiary)
                                            .child(format!(
                                                "省 {}",
                                                prefs.format_money(spend.cache_saved_usd)
                                            )),
                                    )
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(format!("{:.1}%", spend.cache_hit_rate * 100.0)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w(px(314.0))
                            .h(px(3.5))
                            .rounded_full()
                            .bg(c.track)
                            .child(div().w(px(cache_w)).h_full().rounded_full().bg(c.cache_bar)),
                    ),
            );

        if !spend.models.is_empty() {
            let show_count = if self.show_all_models || spend.models.len() <= 3 {
                spend.models.len()
            } else {
                2
            };
            let hidden_models = &spend.models[show_count..];

            let mut model_sec = div()
                .pt(px(4.0))
                .border_t_1()
                .border_color(c.divider)
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.0))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.secondary)
                                .child("按模型拆解"),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(c.tertiary)
                                .child(spend.models.len().to_string()),
                        ),
                );

            for m in &spend.models[..show_count] {
                model_sec = model_sec.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .text_size(px(11.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(c.secondary)
                                .child(m.model_name.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_color(c.tertiary)
                                        .child(format!("{:.1}%", m.share_fraction * 100.0)),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(prefs.format_money(m.estimated_cost_usd)),
                                ),
                        ),
                );
            }

            if !hidden_models.is_empty() {
                let other_share: f64 = hidden_models.iter().map(|m| m.share_fraction).sum();
                let other_cost: f64 = hidden_models.iter().map(|m| m.estimated_cost_usd).sum();
                model_sec = model_sec.child(
                    div()
                        .id("dash-models-expand-other")
                        .cursor_pointer()
                        .rounded(px(4.0))
                        .hover(|s| s.bg(c.row_hover_bg))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.show_all_models = !this.show_all_models;
                                cx.notify();
                            }),
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.0))
                        .child(
                            div()
                                .text_color(c.tertiary)
                                .child(format!("其他 ({} 个)", hidden_models.len())),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_color(c.tertiary)
                                        .child(format!("{:.1}%", other_share * 100.0)),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(prefs.format_money(other_cost)),
                                ),
                        ),
                );
            } else if self.show_all_models && spend.models.len() > 3 {
                model_sec = model_sec.child(
                    div()
                        .id("dash-models-collapse-other")
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.show_all_models = false;
                                cx.notify();
                            }),
                        )
                        .text_size(px(10.0))
                        .text_color(c.accent)
                        .child("收起其他模型"),
                );
            }

            sec = sec.child(model_sec);
        }

        if spend
            .collaboration
            .iter()
            .any(|x| x.mode != CollaborationMode::Solo)
        {
            sec = sec.child(render_collaboration_strip(&spend.collaboration, prefs, c));
        }

        sec.into_any_element()
    }

    fn rail_period_tab(
        &self,
        label: &'static str,
        period: SpendPeriod,
        active: SpendPeriod,
        c: DashColors,
    ) -> AnyElement {
        let is_selected = period == active;
        let state = self.state.clone();
        div()
            .id(SharedString::from(format!("dash-period-{label}")))
            .flex_1()
            .py(px(4.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .bg(if is_selected {
                c.control_selected_bg
            } else {
                rgba(0x00000000).into()
            })
            .when(is_selected && c.is_light, |el| {
                el.border_1().border_color(c.control_border)
            })
            .hover(|s| {
                if is_selected {
                    s
                } else {
                    s.bg(c.row_hover_bg)
                }
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                state.update(cx, |s, cx| s.set_period(period, cx));
            })
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.0))
            .font_weight(if is_selected {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if is_selected { c.text } else { c.secondary })
            .child(label)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_focus_session(
        &self,
        session: Option<&SessionUsageItem>,
        is_manual_lock: bool,
        loaded_details: Option<&SessionDetailsBuildResult>,
        is_loading_details: bool,
        prefs: &AppPreferences,
        now_ms: i64,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(sel) = session else {
            return div()
                .flex_shrink_0()
                .px(px(22.0))
                .py(px(24.0))
                .border_b_1()
                .border_color(c.divider)
                .text_size(px(12.5))
                .text_color(c.tertiary)
                .child("暂无本地会话记录。发起 Antigravity / agy CLI / T3 Code 对话后将自动出现。")
                .into_any_element();
        };

        let title = if sel.title.trim().is_empty() {
            sel.short_id.clone()
        } else {
            sel.title.clone()
        };
        let age_str = format_iso_age(&sel.last_updated_at, now_ms);
        let no_cache_original = sel.estimated_cost_usd + sel.cache_savings_usd.max(0.0);

        let total_tok_parts = (sel.uncached_input_tokens
            + sel.output_tokens
            + sel.cache_read_tokens)
            .max(1) as f64;
        let in_frac = (sel.uncached_input_tokens as f64 / total_tok_parts) as f32;
        let out_frac = if sel.output_tokens > 0 {
            ((sel.output_tokens as f64 / total_tok_parts) as f32).max(0.012)
        } else {
            0.0
        };
        let cache_frac = (sel.cache_read_tokens as f64 / total_tok_parts) as f32;

        let total_input = sel.uncached_input_tokens + sel.cache_read_tokens;
        let cache_rate_str = if total_input > 0 {
            format!("{:.1}%", (sel.cache_hit_rate * 100.0).clamp(0.0, 100.0))
        } else {
            "0.0%".to_string()
        };

        let copied = self.is_copied_recently(&sel.conversation_id);
        let cid_copy = sel.conversation_id.clone();
        let cid_req_toggle = sel.conversation_id.clone();
        let cid_peak_open = sel.conversation_id.clone();
        let cid_comp_open = sel.conversation_id.clone();
        let st_currency = self.state.clone();
        let st_follow = self.state.clone();

        let routing_status = sel
            .routing_health
            .as_ref()
            .map(|r| r.status)
            .unwrap_or(RoutingHealthStatus::Ok);

        let mut zone = div()
            .flex_shrink_0()
            .px(px(22.0))
            .pt(px(16.0))
            .pb(px(12.0))
            .border_b_1()
            .border_color(c.divider)
            .flex()
            .flex_col()
            .gap(px(11.0))
            // Row 1: Focus Title & Meta
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .when(sel.is_running, |el| {
                                el.child(
                                    div()
                                        .w(px(6.5))
                                        .h(px(6.5))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(c.live_green),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(15.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(title),
                            )
                            .when(routing_status != RoutingHealthStatus::Ok, |el| {
                                let is_hard = routing_status == RoutingHealthStatus::Hard;
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(4.5))
                                        .bg(if is_hard {
                                            c.badge_hard_bg
                                        } else {
                                            c.badge_suspect_bg
                                        })
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if is_hard {
                                            c.badge_hard_fg
                                        } else {
                                            c.badge_suspect_fg
                                        })
                                        .child(if is_hard { "模型异常" } else { "疑似降级" }),
                                )
                            })
                            .when(is_manual_lock, |el| {
                                el.child(
                                    div()
                                        .id("dash-follow-latest-btn")
                                        .flex_shrink_0()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(4.5))
                                        .bg(c.badge_current_bg)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(hex(0x4F8CFF, 0.24)))
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            st_follow.update(cx, |s, cx| {
                                                s.select_dashboard_session(None, false, cx);
                                            });
                                        })
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c.badge_current_fg)
                                        .child("跟随最新"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .text_size(px(11.0))
                            .text_color(c.tertiary)
                            .child(render_source_badge(
                                sel.source,
                                sel.source_label.as_deref(),
                                c,
                            ))
                            .child(
                                div()
                                    .id("dash-copy-focus-id")
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(c.row_hover_bg).text_color(c.text))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.copy_session_id(cid_copy.clone(), cx);
                                        }),
                                    )
                                    .text_color(if copied { c.live_green } else { c.secondary })
                                    .child(if copied {
                                        "✓ 已复制".to_string()
                                    } else {
                                        format!("{} ⧉", sel.short_id)
                                    }),
                            )
                            .child("·")
                            .child(age_str)
                            .when(sel.subagent_count > 0, |el| {
                                el.child("·").child(format!("{} 个子任务", sel.subagent_count))
                            }),
                    ),
            )
            // Row 2: Big Cost + 3 KPIs
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap(px(16.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .id("dash-focus-cost-toggle")
                                    .cursor_pointer()
                                    .rounded(px(5.0))
                                    .hover(|s| s.bg(c.row_hover_bg))
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        st_currency.update(cx, |s, cx| {
                                            s.prefs.currency = s.prefs.currency.toggled();
                                            s.persist_preferences();
                                            s.sync_native_host();
                                            cx.notify();
                                        });
                                    })
                                    .text_size(px(28.0))
                                    .font_weight(FontWeight::BOLD)
                                    .line_height(px(30.0))
                                    .child(prefs.format_money(sel.estimated_cost_usd)),
                            )
                            .when(sel.cache_savings_usd > 0.005, |el| {
                                el.child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(c.tertiary)
                                        .child(format!(
                                            "省 {}（无缓存原价 {}）",
                                            prefs.format_money(sel.cache_savings_usd),
                                            prefs.format_money(no_cache_original)
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(22.0))
                            .child(focus_kpi(
                                "总 Tokens",
                                &format_compact_tokens(sel.total_tokens),
                                c,
                            ))
                            .child(focus_kpi("轮次", &sel.turn_count.to_string(), c))
                            .child(focus_kpi(
                                "主模型",
                                if sel.display_model.is_empty() {
                                    &sel.primary_model
                                } else {
                                    &sel.display_model
                                },
                                c,
                            )),
                    ),
            )
            // Row 3: 3-Segment Stacked Token/Cost Bar & Strip
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .w_full()
                            .h(px(4.5))
                            .rounded_full()
                            .bg(c.track)
                            .overflow_hidden()
                            .flex()
                            .flex_row()
                            .when(in_frac > 0.0, |el| {
                                el.child(div().w(relative(in_frac)).h_full().bg(c.input_dot))
                            })
                            .when(out_frac > 0.0, |el| {
                                el.child(div().w(relative(out_frac)).h_full().bg(c.output_dot))
                            })
                            .when(cache_frac > 0.0, |el| {
                                el.child(div().w(relative(cache_frac)).h_full().bg(c.accent))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(14.0))
                                    .flex_wrap()
                                    .child(focus_tok_item(
                                        c.input_dot,
                                        "新增输入",
                                        &format_compact_tokens(sel.uncached_input_tokens),
                                        None,
                                        &prefs.format_money(sel.uncached_input_cost_usd),
                                        c,
                                    ))
                                    .child(focus_tok_item(
                                        c.output_dot,
                                        "输出",
                                        &format_compact_tokens(sel.output_tokens),
                                        sel.thinking_tokens.filter(|&t| t > 0).map(|t| {
                                            let pct = (sel
                                                .thinking_share
                                                .unwrap_or_else(|| {
                                                    if sel.output_tokens > 0 {
                                                        t as f64 / sel.output_tokens as f64
                                                    } else {
                                                        0.0
                                                    }
                                                })
                                                * 100.0)
                                                .round()
                                                as u32;
                                            format!(
                                                "含思考 {} ({pct}%)",
                                                format_compact_tokens(t)
                                            )
                                        }),
                                        &prefs.format_money(sel.output_cost_usd),
                                        c,
                                    ))
                                    .child(focus_tok_item(
                                        c.accent,
                                        "缓存命中",
                                        &format_compact_tokens(sel.cache_read_tokens),
                                        None,
                                        &prefs.format_money(sel.cache_read_cost_usd),
                                        c,
                                    )),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(div().text_color(c.tertiary).child("缓存命中率"))
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(c.text)
                                            .child(cache_rate_str),
                                    ),
                            ),
                    ),
            );

        // Row 4: Current Context 4-Segment Bar + Peak Marker
        if let Some(ref ctx_sum) = sel.context_summary {
            if ctx_sum.current_tokens > 0 {
                let on_open_comp = cx.listener(move |this, _, _, cx| {
                    this.requests_expanded = true;
                    this.request_filter = RequestFilter::Compactions;
                    let cid = cid_comp_open.clone();
                    this.state.update(cx, |s, cx| s.request_session_details(cid, cx));
                    cx.notify();
                });
                zone = zone.child(render_context_block(ctx_sum, c, on_open_comp));
            }
        }

        // Row 5: Expandable "单次请求明细 > 428" + right-aligned "最贵 $1.48 (#312)"
        let req_count = loaded_details
            .map(|d| d.items.len())
            .unwrap_or(sel.turn_count);
        let chevron = if self.requests_expanded { "▾" } else { "▸" };

        let req_header = div()
            .pt(px(2.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("dash-toggle-requests-drawer")
                    .cursor_pointer()
                    .px(px(4.0))
                    .py(px(2.0))
                    .mx(px(-4.0))
                    .rounded(px(5.0))
                    .hover(|s| s.bg(c.row_hover_bg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.requests_expanded = !this.requests_expanded;
                            if this.requests_expanded {
                                let cid = cid_req_toggle.clone();
                                this.state
                                    .update(cx, |s, cx| s.request_session_details(cid, cx));
                            }
                            cx.notify();
                        }),
                    )
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(c.text)
                            .child("单次请求明细"),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(c.tertiary)
                            .child(format!("{chevron}  {req_count}")),
                    ),
            )
            .when_some(
                sel.peak_request
                    .as_ref()
                    .filter(|p| p.estimated_cost_usd > 0.0005),
                |el, peak| {
                    let peak_label = format!(
                        "最贵 {} (#{})",
                        prefs.format_money(peak.estimated_cost_usd),
                        peak.turn_index
                    );
                    el.child(
                        div()
                            .id("dash-open-peak-request")
                            .cursor_pointer()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(c.req_peak_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.requests_expanded = true;
                                    this.request_filter = RequestFilter::Top5;
                                    let cid = cid_peak_open.clone();
                                    this.state
                                        .update(cx, |s, cx| s.request_session_details(cid, cx));
                                    cx.notify();
                                }),
                            )
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.warning)
                            .child(peak_label),
                    )
                },
            );

        zone = zone.child(req_header);

        if self.requests_expanded {
            zone = zone.child(self.render_requests_drawer(
                sel,
                loaded_details,
                is_loading_details,
                prefs,
                c,
                cx,
            ));
        }

        zone.into_any_element()
    }

    fn render_requests_drawer(
        &self,
        focused_session: &SessionUsageItem,
        details: Option<&SessionDetailsBuildResult>,
        is_loading: bool,
        prefs: &AppPreferences,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(res) = details else {
            return div()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(c.drawer_bg)
                .text_size(px(11.0))
                .text_color(c.tertiary)
                .child(if is_loading {
                    "正在按需加载该会话的单次请求明细…"
                } else {
                    "暂无请求记录"
                })
                .into_any_element();
        };

        if res.items.is_empty() {
            return div()
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(c.drawer_bg)
                .text_size(px(11.0))
                .text_color(c.tertiary)
                .child("该会话暂无单次请求记录")
                .into_any_element();
        }

        let agent_label: String = match focused_session.source {
            Some(SessionSource::External) => focused_session
                .source_label
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("T3 Code")
                .to_string(),
            Some(SessionSource::Cli) => "Antigravity CLI".to_string(),
            Some(SessionSource::Desktop) | None => "Antigravity".to_string(),
        };

        let comp_count = res
            .items
            .iter()
            .filter(|i| i.compaction_from_tokens.is_some())
            .count();
        let anom_count = res
            .items
            .iter()
            .filter(|i| i.routing_event.is_some())
            .count();

        let eff_filter = match self.request_filter {
            RequestFilter::Compactions if comp_count == 0 => RequestFilter::All,
            RequestFilter::Anomalies if anom_count == 0 => RequestFilter::All,
            other => other,
        };

        let mut rows: Vec<&SessionRequestItem> = match eff_filter {
            RequestFilter::All => res.items.iter().collect(),
            RequestFilter::Top5 => {
                let mut sorted: Vec<&SessionRequestItem> = res.items.iter().collect();
                sorted.sort_by(|a, b| {
                    b.estimated_cost_usd
                        .partial_cmp(&a.estimated_cost_usd)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                sorted.truncate(5);
                sorted
            }
            RequestFilter::Compactions => res
                .items
                .iter()
                .filter(|i| i.compaction_from_tokens.is_some())
                .collect(),
            RequestFilter::Anomalies => res
                .items
                .iter()
                .filter(|i| i.routing_event.is_some())
                .collect(),
        };

        if eff_filter != RequestFilter::Top5 {
            let rsort = self.request_sort_by;
            let rdir = self.request_sort_dir;
            rows.sort_by(|a, b| {
                let ord = match rsort {
                    RequestSortKey::Turn => a.turn_index.cmp(&b.turn_index),
                    RequestSortKey::Context => a.context_tokens.cmp(&b.context_tokens),
                    RequestSortKey::Output => a.output_tokens.cmp(&b.output_tokens),
                    RequestSortKey::Cache => a
                        .cache_hit_rate
                        .partial_cmp(&b.cache_hit_rate)
                        .unwrap_or(std::cmp::Ordering::Equal),
                    RequestSortKey::Cost => a
                        .estimated_cost_usd
                        .partial_cmp(&b.estimated_cost_usd)
                        .unwrap_or(std::cmp::Ordering::Equal),
                    RequestSortKey::Ttft => a.ttft_ms.unwrap_or(0).cmp(&b.ttft_ms.unwrap_or(0)),
                    RequestSortKey::Duration => {
                        total_request_duration_ms(a).unwrap_or(0).cmp(&total_request_duration_ms(b).unwrap_or(0))
                    }
                    RequestSortKey::Speed => a
                        .tokens_per_sec
                        .unwrap_or(0.0)
                        .partial_cmp(&b.tokens_per_sec.unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal),
                };
                match rdir {
                    SortDir::Desc => ord.reverse(),
                    SortDir::Asc => ord,
                }
            });
            rows.truncate(100);
        }

        let filter_pill = |id: &'static str,
                           label: String,
                           target: RequestFilter,
                           active: RequestFilter,
                           cx: &mut Context<Self>| {
            let sel = target == active;
            div()
                .id(SharedString::from(id))
                .px(px(7.0))
                .py(px(2.5))
                .rounded(px(5.0))
                .cursor_pointer()
                .bg(if sel {
                    c.badge_current_bg
                } else {
                    c.control_bg
                })
                .border_1()
                .border_color(if sel {
                    hex(0x4F8CFF, 0.55)
                } else {
                    c.control_border
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.request_filter = target;
                        cx.notify();
                    }),
                )
                .text_size(px(10.0))
                .text_color(if sel {
                    c.badge_current_fg
                } else {
                    c.secondary
                })
                .child(label)
        };

        let mut filter_bar = div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(filter_pill(
                "req-filter-all",
                format!("全部 ({})", res.items.len()),
                RequestFilter::All,
                eff_filter,
                cx,
            ))
            .child(filter_pill(
                "req-filter-top5",
                "最贵 Top 5".to_string(),
                RequestFilter::Top5,
                eff_filter,
                cx,
            ));

        if comp_count > 0 {
            filter_bar = filter_bar.child(filter_pill(
                "req-filter-comp",
                format!("压缩 ({comp_count})"),
                RequestFilter::Compactions,
                eff_filter,
                cx,
            ));
        }
        if anom_count > 0 {
            filter_bar = filter_bar.child(filter_pill(
                "req-filter-anom",
                format!("模型事件 ({anom_count})"),
                RequestFilter::Anomalies,
                eff_filter,
                cx,
            ));
        }

        let req_sort_btn = |label: &'static str,
                            key: RequestSortKey,
                            width: f32,
                            align_right: bool,
                            cx: &mut Context<Self>| {
            let active = eff_filter != RequestFilter::Top5 && self.request_sort_by == key;
            let arrow = if active {
                match self.request_sort_dir {
                    SortDir::Desc => " ▾",
                    SortDir::Asc => " ▴",
                }
            } else {
                ""
            };
            div()
                .id(SharedString::from(format!("req-sort-{label}")))
                .w(px(width))
                .flex_shrink_0()
                .cursor_pointer()
                .hover(|s| s.text_color(c.text))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if this.request_filter == RequestFilter::Top5 {
                            this.request_filter = RequestFilter::All;
                        }
                        if this.request_sort_by == key {
                            this.request_sort_dir = this.request_sort_dir.toggled();
                        } else {
                            this.request_sort_by = key;
                            this.request_sort_dir = SortDir::Desc;
                        }
                        cx.notify();
                    }),
                )
                .flex()
                .when(align_right, |el| el.justify_end())
                .text_color(if active { c.text } else { c.tertiary })
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(format!("{label}{arrow}"))
        };

        // Balanced 10-column layout (omitting 请求模型 & 供应商·账号 per user design):
        // 时间 | AGENT | 实际模型 | 输入(含缓存) | 输出 | 缓存命中率 | 费用 | 首字耗时 | 耗时 | 速度
        // Column widths sum to 706px + 36px min gaps = 742px (fits inside default 1180px right pane
        // with zero clipping, and spreads evenly via justify_between on wider/maximized displays).
        let req_col_header = div()
            .px(px(8.0))
            .py(px(5.0))
            .border_b_1()
            .border_color(c.divider)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .text_size(px(10.5))
            .text_color(c.tertiary)
            .child(req_sort_btn("时间", RequestSortKey::Turn, 78.0, false, cx))
            .child(div().w(px(96.0)).flex_shrink_0().child("AGENT"))
            .child(div().w(px(118.0)).flex_shrink_0().child("实际模型"))
            .child(req_sort_btn("输入(含缓存)", RequestSortKey::Context, 78.0, true, cx))
            .child(req_sort_btn("输出", RequestSortKey::Output, 42.0, true, cx))
            .child(req_sort_btn("缓存命中率", RequestSortKey::Cache, 66.0, true, cx))
            .child(req_sort_btn("费用", RequestSortKey::Cost, 50.0, true, cx))
            .child(req_sort_btn("首字耗时", RequestSortKey::Ttft, 56.0, true, cx))
            .child(req_sort_btn("耗时", RequestSortKey::Duration, 48.0, true, cx))
            .child(req_sort_btn("速度", RequestSortKey::Speed, 74.0, true, cx));

        let mut list = div()
            .id("dash-requests-scroll")
            .max_h(px(268.0))
            .overflow_y_scroll()
            .flex()
            .flex_col();

        for item in rows {
            let time_str = DateTime::<Utc>::from_timestamp_millis(item.timestamp_ms)
                .map(|dt| dt.with_timezone(&Local).format("%H:%M:%S").to_string())
                .unwrap_or_else(|| "—".to_string());
            let cache_pct_str = format!("{:.2}%", (item.cache_hit_rate * 100.0).clamp(0.0, 100.0));
            let cost_str = format_request_money(item.estimated_cost_usd, prefs);
            let ttft_str = item
                .ttft_ms
                .map(|ms| format!("≈{}", format_duration_zh(ms)))
                .unwrap_or_else(|| "—".to_string());
            let total_dur_ms = total_request_duration_ms(item);
            let dur_str = total_dur_ms
                .map(|ms| format!("≈{}", format_duration_zh(ms)))
                .unwrap_or_else(|| "—".to_string());
            let dur_color = match total_dur_ms {
                Some(ms) if ms >= 30_000 => {
                    if c.is_light {
                        hex(0xD63E35, 1.0)
                    } else {
                        hex(0xEE685F, 1.0)
                    }
                }
                Some(ms) if ms >= 10_000 => c.warning,
                Some(_) => c.live_green,
                None => c.tertiary,
            };
            let speed_str = item
                .tokens_per_sec
                .filter(|&v| v.is_finite() && v > 0.0 && v <= 2500.0)
                .map(|v| format!("{} token/秒", v.round() as u32))
                .unwrap_or_else(|| "—".to_string());

            let is_hard = item
                .routing_event
                .as_ref()
                .is_some_and(|e| e.severity == RoutingSeverity::Hard);

            let mut card = div()
                .px(px(8.0))
                .py(px(6.5))
                .border_b_1()
                .border_color(c.divider_subtle)
                .bg(if item.is_peak_cost {
                    c.req_peak_bg
                } else if is_hard {
                    c.badge_hard_bg
                } else {
                    rgba(0x00000000).into()
                })
                .hover(|st| {
                    if item.is_peak_cost || is_hard {
                        st
                    } else {
                        st.bg(c.row_hover_bg)
                    }
                })
                .flex()
                .flex_col()
                .gap(px(3.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(4.0))
                        .text_size(px(11.0))
                        // 1. 时间 (+ subtle #轮次)
                        .child(
                            div()
                                .w(px(78.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(div().text_color(c.secondary).child(time_str))
                                .child(
                                    div()
                                        .text_size(px(9.5))
                                        .font_weight(if item.is_peak_cost {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if item.is_peak_cost {
                                            c.req_peak_text
                                        } else {
                                            c.tertiary
                                        })
                                        .child(format!("#{}", item.turn_index)),
                                ),
                        )
                        // 2. AGENT
                        .child(
                            div()
                                .w(px(96.0))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .min_w_0()
                                .child(four_point_star(11.0, c.accent))
                                .child(
                                    div()
                                        .truncate()
                                        .text_color(c.text)
                                        .child(agent_label.clone()),
                                ),
                        )
                        // 3. 实际模型
                        .child(
                            div()
                                .w(px(118.0))
                                .flex_shrink_0()
                                .truncate()
                                .text_color(c.secondary)
                                .child(item.display_model.clone()),
                        )
                        // 4. 输入（含缓存）
                        .child(
                            div()
                                .w(px(78.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_color(c.text)
                                .child(format_compact_tokens(item.context_tokens)),
                        )
                        // 5. 输出
                        .child(
                            div()
                                .w(px(42.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_color(c.text)
                                .child(format_compact_tokens(item.output_tokens)),
                        )
                        // 6. 缓存命中率
                        .child(
                            div()
                                .w(px(66.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_color(c.text)
                                .child(cache_pct_str),
                        )
                        // 7. 费用
                        .child(
                            div()
                                .w(px(50.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if item.is_peak_cost {
                                    c.req_peak_text
                                } else {
                                    c.live_green
                                })
                                .child(cost_str),
                        )
                        // 8. 首字耗时
                        .child(
                            div()
                                .w(px(56.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_color(c.secondary)
                                .child(ttft_str),
                        )
                        // 9. 耗时 (color-coded green / amber / red)
                        .child(
                            div()
                                .w(px(48.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(dur_color)
                                .child(dur_str),
                        )
                        // 10. 速度
                        .child(
                            div()
                                .w(px(74.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_color(c.text)
                                .child(speed_str),
                        ),
                );

            // Show #27 routing anomaly / suspected target model evidence or compaction badge
            if let Some(ref ev) = item.routing_event {
                let (bg, fg) = if ev.severity == RoutingSeverity::Hard {
                    (c.badge_hard_bg, c.badge_hard_fg)
                } else {
                    (c.badge_suspect_bg, c.badge_suspect_fg)
                };
                let full_note = match ev.detail_zh.as_deref() {
                    Some(detail) if !detail.trim().is_empty() => {
                        format!("{} — {}", ev.summary_zh, detail)
                    }
                    _ => ev.summary_zh.clone(),
                };
                card = card.child(
                    div()
                        .ml(px(94.0))
                        .px(px(7.0))
                        .py(px(2.5))
                        .rounded(px(4.0))
                        .bg(bg)
                        .text_size(px(10.0))
                        .text_color(fg)
                        .child(full_note),
                );
            } else if let (Some(from_t), Some(to_t)) =
                (item.compaction_from_tokens, item.compaction_to_tokens)
            {
                card = card.child(
                    div()
                        .ml(px(94.0))
                        .text_size(px(10.0))
                        .text_color(c.warning)
                        .child(format!(
                            "上下文压缩：{} → {}",
                            format_compact_tokens(from_t),
                            format_compact_tokens(to_t)
                        )),
                );
            }

            list = list.child(card);
        }

        div()
            .p(px(8.0))
            .rounded(px(8.0))
            .bg(c.drawer_bg)
            .border_1()
            .border_color(c.divider)
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(filter_bar)
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(c.tertiary)
                            .child("只读数值元数据 · 零对话正文"),
                    ),
            )
            .child(req_col_header)
            .child(list)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_sessions_section(
        &self,
        snapshot: &MonitorSnapshot,
        focused_id: Option<&str>,
        default_session_id: Option<&str>,
        prefs: &AppPreferences,
        now_ms: i64,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_any_children = snapshot
            .sessions
            .iter()
            .any(|s| s.child_sessions.as_ref().is_some_and(|ch| !ch.is_empty()));

        let pool: Vec<SessionUsageItem> = if self.grouped_by_root {
            snapshot.sessions.clone()
        } else {
            let mut flat = Vec::new();
            let mut seen = HashSet::new();
            for s in &snapshot.sessions {
                if seen.insert(s.conversation_id.clone()) {
                    flat.push(s.clone());
                }
                for ch in s.child_sessions.as_deref().unwrap_or(&[]) {
                    if seen.insert(ch.conversation_id.clone()) {
                        flat.push(child_to_flat_session(s, ch));
                    }
                }
            }
            flat
        };

        let all_count = pool.len();
        let q = self.search_query.trim().to_ascii_lowercase();
        let mut filtered: Vec<SessionUsageItem> = pool
            .into_iter()
            .filter(|s| {
                let running = s.is_running
                    || (self.grouped_by_root
                        && s.child_sessions
                            .as_deref()
                            .unwrap_or(&[])
                            .iter()
                            .any(|ch| ch.is_running));
                if self.only_running && !running {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let src_kw = match s.source {
                    Some(SessionSource::Cli) => "cli agy",
                    Some(SessionSource::Desktop) => "desktop 桌面",
                    Some(SessionSource::External) => s.source_label.as_deref().unwrap_or("external"),
                    None => "",
                };
                let matches_self = s.title.to_ascii_lowercase().contains(&q)
                    || s.display_model.to_ascii_lowercase().contains(&q)
                    || s.primary_model.to_ascii_lowercase().contains(&q)
                    || s.short_id.to_ascii_lowercase().contains(&q)
                    || s.conversation_id.to_ascii_lowercase().contains(&q)
                    || src_kw.to_ascii_lowercase().contains(&q)
                    || s.agent_name
                        .as_deref()
                        .is_some_and(|a| a.to_ascii_lowercase().contains(&q));
                if matches_self {
                    return true;
                }
                if self.grouped_by_root {
                    return s.child_sessions.as_deref().unwrap_or(&[]).iter().any(|ch| {
                        ch.title.to_ascii_lowercase().contains(&q)
                            || ch.agent_name.to_ascii_lowercase().contains(&q)
                            || ch.display_model.to_ascii_lowercase().contains(&q)
                            || ch.short_id.to_ascii_lowercase().contains(&q)
                    });
                }
                false
            })
            .collect();

        let grouped = self.grouped_by_root;
        let sort_by = self.sort_by;
        let sort_dir = self.sort_dir;
        filtered.sort_by(|a, b| {
            let ord = match sort_by {
                SessionSortKey::Tokens => {
                    let ta = if grouped {
                        a.subtree_total_tokens.unwrap_or(a.total_tokens)
                    } else {
                        a.total_tokens
                    };
                    let tb = if grouped {
                        b.subtree_total_tokens.unwrap_or(b.total_tokens)
                    } else {
                        b.total_tokens
                    };
                    ta.cmp(&tb)
                }
                SessionSortKey::Cache => a
                    .cache_hit_rate
                    .partial_cmp(&b.cache_hit_rate)
                    .unwrap_or(std::cmp::Ordering::Equal),
                SessionSortKey::Cost => {
                    let ca = if grouped {
                        a.subtree_estimated_cost_usd.unwrap_or(a.estimated_cost_usd)
                    } else {
                        a.estimated_cost_usd
                    };
                    let cb = if grouped {
                        b.subtree_estimated_cost_usd.unwrap_or(b.estimated_cost_usd)
                    } else {
                        b.estimated_cost_usd
                    };
                    ca.partial_cmp(&cb).unwrap_or(std::cmp::Ordering::Equal)
                }
                SessionSortKey::Updated => {
                    let ua = parse_iso8601_ms(
                        if grouped {
                            a.subtree_last_updated_at
                                .as_deref()
                                .unwrap_or(&a.last_updated_at)
                        } else {
                            &a.last_updated_at
                        },
                    )
                    .unwrap_or(0);
                    let ub = parse_iso8601_ms(
                        if grouped {
                            b.subtree_last_updated_at
                                .as_deref()
                                .unwrap_or(&b.last_updated_at)
                        } else {
                            &b.last_updated_at
                        },
                    )
                    .unwrap_or(0);
                    ua.cmp(&ub)
                }
            };
            match sort_dir {
                SortDir::Desc => ord.reverse(),
                SortDir::Asc => ord,
            }
        });

        let is_filtered = !q.is_empty() || self.only_running;
        let count_text = if is_filtered {
            format!("{} / {}", filtered.len(), all_count)
        } else {
            all_count.to_string()
        };

        let toolbar = div()
            .flex_shrink_0()
            .px(px(22.0))
            .py(px(10.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.text)
                            .child("会话明细"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(c.tertiary)
                            .child(count_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("dash-session-search-box")
                            .w(px(240.0))
                            .h(px(28.0))
                            .px(px(9.0))
                            .rounded(px(6.5))
                            .bg(c.input_bg)
                            .border_1()
                            .border_color(if self.search_focused {
                                hex(0x4F8CFF, 0.72)
                            } else {
                                c.control_border
                            })
                            .cursor_text()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.search_focused = true;
                                    this.focus_handle.focus(window, cx);
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.0))
                                    .text_color(if self.search_query.is_empty() {
                                        c.tertiary
                                    } else {
                                        c.text
                                    })
                                    .child(if self.search_query.is_empty() {
                                        if self.search_focused {
                                            "输入关键词或 Ctrl+V 粘贴会话 ID…".to_string()
                                        } else {
                                            "⌕ 搜索标题、模型或粘贴会话 ID…".to_string()
                                        }
                                    } else if self.search_focused {
                                        format!("{}│", self.search_query)
                                    } else {
                                        self.search_query.clone()
                                    }),
                            )
                            .when(!self.search_query.is_empty(), |el| {
                                el.child(
                                    div()
                                        .id("dash-search-clear")
                                        .cursor_pointer()
                                        .px(px(3.0))
                                        .text_size(px(11.0))
                                        .text_color(c.tertiary)
                                        .hover(|s| s.text_color(c.text))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.search_query.clear();
                                                cx.notify();
                                            }),
                                        )
                                        .child("×"),
                                )
                            }),
                    )
                    .when(has_any_children, |el| {
                        el.child(
                            div()
                                .id("dash-group-root-toggle")
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(6.5))
                                .cursor_pointer()
                                .bg(if self.grouped_by_root {
                                    c.control_selected_bg
                                } else {
                                    c.control_bg
                                })
                                .border_1()
                                .border_color(c.control_border)
                                .hover(|s| s.bg(c.row_hover_bg))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.grouped_by_root = !this.grouped_by_root;
                                        cx.notify();
                                    }),
                                )
                                .flex()
                                .items_center()
                                .text_size(px(11.0))
                                .font_weight(if self.grouped_by_root {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if self.grouped_by_root {
                                    c.text
                                } else {
                                    c.secondary
                                })
                                .child(if self.grouped_by_root {
                                    "按根归并"
                                } else {
                                    "平铺全部"
                                }),
                        )
                    })
                    .child(
                        div()
                            .id("dash-only-running-toggle")
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(6.5))
                            .cursor_pointer()
                            .bg(if self.only_running {
                                hex(0x5EC27B, 0.16)
                            } else {
                                c.control_bg
                            })
                            .border_1()
                            .border_color(if self.only_running {
                                hex(0x5EC27B, 0.48)
                            } else {
                                c.control_border
                            })
                            .hover(|s| s.bg(c.row_hover_bg))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.only_running = !this.only_running;
                                    cx.notify();
                                }),
                            )
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.0))
                            .text_color(if self.only_running {
                                c.live_green
                            } else {
                                c.secondary
                            })
                            .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(c.live_green))
                            .child("仅看运行中"),
                    ),
            );

        let table_header = div()
            .flex_shrink_0()
            .px(px(22.0))
            .h(px(30.0))
            .border_b_1()
            .border_color(c.divider)
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(px(10.5))
            .text_color(c.tertiary)
            .child(div().flex_1().min_w_0().child("会话"))
            .child(div().w(px(154.0)).flex_shrink_0().child("主模型"))
            .child(self.sort_col_header("Tokens", SessionSortKey::Tokens, 78.0, c, cx))
            .child(self.sort_col_header("缓存", SessionSortKey::Cache, 54.0, c, cx))
            .child(self.sort_col_header("估算费用", SessionSortKey::Cost, 84.0, c, cx))
            .child(self.sort_col_header("更新", SessionSortKey::Updated, 72.0, c, cx));

        let mut tbody = div()
            .id("dash-sessions-table-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();

        if filtered.is_empty() {
            tbody = tbody.child(
                div()
                    .py(px(32.0))
                    .flex()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(c.tertiary)
                    .child(if all_count == 0 {
                        "暂无本地会话记录"
                    } else {
                        "没有匹配的会话"
                    }),
            );
        } else {
            for s in filtered.into_iter().take(60) {
                let is_selected = focused_id == Some(s.conversation_id.as_str());
                let is_default = default_session_id == Some(s.conversation_id.as_str());
                let children = if self.grouped_by_root {
                    s.child_sessions.as_deref().unwrap_or(&[])
                } else {
                    &[]
                };
                let has_children = !children.is_empty();
                let is_expanded = has_children && self.expanded_trees.contains(&s.conversation_id);

                tbody = tbody.child(self.render_session_root_row(
                    &s,
                    is_selected,
                    is_default,
                    snapshot.active_session_explicit,
                    has_children,
                    is_expanded,
                    prefs,
                    now_ms,
                    c,
                    cx,
                ));

                if is_expanded {
                    for ch in children {
                        let ch_selected = focused_id == Some(ch.conversation_id.as_str());
                        tbody = tbody.child(self.render_session_child_row(
                            ch,
                            ch_selected,
                            prefs,
                            now_ms,
                            c,
                            cx,
                        ));
                    }
                }
            }
        }

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(table_header)
            .child(tbody)
            .into_any_element()
    }

    fn sort_col_header(
        &self,
        label: &'static str,
        key: SessionSortKey,
        width: f32,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.sort_by == key;
        let arrow = if active {
            match self.sort_dir {
                SortDir::Desc => " ▾",
                SortDir::Asc => " ▴",
            }
        } else {
            ""
        };
        div()
            .id(SharedString::from(format!("dash-sort-{label}")))
            .w(px(width))
            .flex_shrink_0()
            .cursor_pointer()
            .hover(|s| s.text_color(c.text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if this.sort_by == key {
                        this.sort_dir = this.sort_dir.toggled();
                    } else {
                        this.sort_by = key;
                        this.sort_dir = SortDir::Desc;
                    }
                    cx.notify();
                }),
            )
            .flex()
            .justify_end()
            .text_color(if active { c.text } else { c.tertiary })
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .child(format!("{label}{arrow}"))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_session_root_row(
        &self,
        s: &SessionUsageItem,
        is_selected: bool,
        is_default: bool,
        active_explicit: bool,
        has_children: bool,
        is_expanded: bool,
        prefs: &AppPreferences,
        now_ms: i64,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = if s.title.trim().is_empty() {
            s.short_id.clone()
        } else {
            s.title.clone()
        };
        let display_cost = if has_children {
            s.subtree_estimated_cost_usd.unwrap_or(s.estimated_cost_usd)
        } else {
            s.estimated_cost_usd
        };
        let display_tokens = if has_children {
            s.subtree_total_tokens.unwrap_or(s.total_tokens)
        } else {
            s.total_tokens
        };
        let display_updated = if has_children {
            s.subtree_last_updated_at
                .as_deref()
                .unwrap_or(&s.last_updated_at)
        } else {
            &s.last_updated_at
        };
        let child_len = s.child_sessions.as_ref().map_or(0, Vec::len);
        let sub_suffix = if has_children {
            format!("· 主 {} 轮 + {} 子会话", s.turn_count, child_len)
        } else if s.subagent_count > 0 {
            format!("· {} 轮 · {} 个子任务", s.turn_count, s.subagent_count)
        } else {
            format!("· {} 轮", s.turn_count)
        };

        let mode_badge = if has_children {
            let m = s.dominant_child_mode.unwrap_or(CollaborationMode::Subagent);
            Some((m, format!("{} · {}", collab_label_zh(m), child_len)))
        } else if s.collaboration_mode != CollaborationMode::Solo {
            Some((
                s.collaboration_mode,
                collab_label_zh(s.collaboration_mode).to_string(),
            ))
        } else {
            None
        };

        let has_drift = has_children && s.has_model_drift == Some(true);
        let routing_status = s
            .routing_health
            .as_ref()
            .map(|r| r.status)
            .unwrap_or(RoutingHealthStatus::Ok);
        let row_running = s.is_running
            || (has_children
                && s.child_sessions
                    .as_deref()
                    .unwrap_or(&[])
                    .iter()
                    .any(|ch| ch.is_running));

        let cid_select = s.conversation_id.clone();
        let cid_tree = s.conversation_id.clone();
        let cid_copy = s.conversation_id.clone();
        let row_copied = self.is_copied_recently(&s.conversation_id);
        let reqs_open = self.requests_expanded;

        div()
            .id(SharedString::from(format!("dash-sess-row-{}", s.conversation_id)))
            .px(px(22.0))
            .py(px(8.5))
            .border_b_1()
            .border_color(c.divider_subtle)
            .when(is_selected, |el| el.border_l_2().border_color(c.accent))
            .bg(if is_selected {
                c.row_selected_bg
            } else {
                rgba(0x00000000).into()
            })
            .hover(|st| {
                if is_selected {
                    st
                } else {
                    st.bg(c.row_hover_bg)
                }
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.search_focused = false;
                    let cid = cid_select.clone();
                    this.state.update(cx, |st, cx| {
                        st.select_dashboard_session(Some(cid), reqs_open, cx);
                    });
                    cx.notify();
                }),
            )
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .min_w_0()
                            .when(has_children, |el| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "dash-tree-toggle-{}",
                                            s.conversation_id
                                        )))
                                        .w(px(14.0))
                                        .flex_shrink_0()
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(c.secondary)
                                        .hover(|st| st.text_color(c.text))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                if this.expanded_trees.contains(&cid_tree) {
                                                    this.expanded_trees.remove(&cid_tree);
                                                } else {
                                                    this.expanded_trees.insert(cid_tree.clone());
                                                }
                                                cx.notify();
                                            }),
                                        )
                                        .child(if is_expanded { "▾" } else { "▸" }),
                                )
                            })
                            .when(row_running, |el| {
                                el.child(
                                    div()
                                        .w(px(5.5))
                                        .h(px(5.5))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(c.live_green),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(title),
                            )
                            .when(is_default, |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(c.badge_current_bg)
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c.badge_current_fg)
                                        .child(if active_explicit { "当前" } else { "最新" }),
                                )
                            })
                            .when_some(mode_badge, |el, (mode, label)| {
                                let (bg, fg) = collab_badge_colors(mode, c.is_light);
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.5))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(bg)
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(fg)
                                        .child(label),
                                )
                            })
                            .when(has_drift, |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.5))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(c.badge_drift_bg)
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(c.badge_drift_fg)
                                        .child("模型不一致"),
                                )
                            })
                            .when(routing_status != RoutingHealthStatus::Ok, |el| {
                                let is_hard = routing_status == RoutingHealthStatus::Hard;
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(if is_hard {
                                            c.badge_hard_bg
                                        } else {
                                            c.badge_suspect_bg
                                        })
                                        .text_size(px(9.5))
                                        .text_color(if is_hard {
                                            c.badge_hard_fg
                                        } else {
                                            c.badge_suspect_fg
                                        })
                                        .child(if is_hard { "异常" } else { "疑似" }),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(10.5))
                            .text_color(c.tertiary)
                            .child(render_source_badge(
                                s.source,
                                s.source_label.as_deref(),
                                c,
                            ))
                            .child(
                                div()
                                    .id(SharedString::from(format!(
                                        "dash-copy-row-id-{}",
                                        s.conversation_id
                                    )))
                                    .px(px(3.0))
                                    .rounded(px(3.5))
                                    .cursor_pointer()
                                    .hover(|st| st.bg(c.control_bg).text_color(c.text))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            this.copy_session_id(cid_copy.clone(), cx);
                                        }),
                                    )
                                    .text_color(if row_copied {
                                        c.live_green
                                    } else {
                                        c.tertiary
                                    })
                                    .child(if row_copied {
                                        "✓ 已复制".to_string()
                                    } else {
                                        format!("{} ⧉", s.short_id)
                                    }),
                            )
                            .when_some(s.agent_name.clone(), |el, ag| {
                                el.child(
                                    div()
                                        .px(px(4.5))
                                        .py(px(0.5))
                                        .rounded(px(3.5))
                                        .bg(c.control_bg)
                                        .text_size(px(9.5))
                                        .text_color(c.secondary)
                                        .child(ag),
                                )
                            })
                            .child(div().truncate().child(sub_suffix)),
                    ),
            )
            .child(
                div()
                    .w(px(154.0))
                    .flex_shrink_0()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(c.secondary)
                    .child(if s.display_model.is_empty() {
                        s.primary_model.clone()
                    } else {
                        s.display_model.clone()
                    }),
            )
            .child(
                div()
                    .w(px(78.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(11.5))
                    .text_color(c.secondary)
                    .child(format_compact_tokens(display_tokens)),
            )
            .child(
                div()
                    .w(px(54.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(11.5))
                    .text_color(c.tertiary)
                    .child(format!("{:.0}%", (s.cache_hit_rate * 100.0).clamp(0.0, 100.0))),
            )
            .child(
                div()
                    .w(px(84.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .child(prefs.format_money(display_cost)),
            )
            .child(
                div()
                    .w(px(72.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(11.0))
                    .text_color(c.tertiary)
                    .child(format_iso_age(display_updated, now_ms)),
            )
            .into_any_element()
    }

    fn render_session_child_row(
        &self,
        ch: &SessionChildItem,
        is_selected: bool,
        prefs: &AppPreferences,
        now_ms: i64,
        c: DashColors,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = if ch.title.trim().is_empty() {
            ch.short_id.clone()
        } else {
            ch.title.clone()
        };
        let cid = ch.conversation_id.clone();
        let reqs_open = self.requests_expanded;

        div()
            .id(SharedString::from(format!("dash-child-row-{}", ch.conversation_id)))
            .pl(px(40.0))
            .pr(px(22.0))
            .py(px(7.0))
            .border_b_1()
            .border_color(c.divider_subtle)
            .bg(if is_selected {
                c.row_selected_bg
            } else {
                c.child_row_bg
            })
            .hover(|st| {
                if is_selected {
                    st
                } else {
                    st.bg(c.row_hover_bg)
                }
            })
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.search_focused = false;
                    let target = cid.clone();
                    this.state.update(cx, |st, cx| {
                        st.select_dashboard_session(Some(target), reqs_open, cx);
                    });
                    cx.notify();
                }),
            )
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .min_w_0()
                            .when(!ch.agent_name.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(c.control_bg)
                                        .text_size(px(10.0))
                                        .text_color(c.secondary)
                                        .child(ch.agent_name.clone()),
                                )
                            })
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(c.text)
                                    .truncate()
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(c.tertiary)
                            .child(format!("{} · {} 轮", ch.short_id, ch.turn_count)),
                    ),
            )
            .child(
                div()
                    .w(px(154.0))
                    .flex_shrink_0()
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(c.secondary)
                    .child(if ch.display_model.is_empty() {
                        ch.primary_model.clone()
                    } else {
                        ch.display_model.clone()
                    }),
            )
            .child(
                div()
                    .w(px(78.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(11.0))
                    .text_color(c.secondary)
                    .child(format_compact_tokens(ch.total_tokens)),
            )
            .child(
                div()
                    .w(px(54.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(11.0))
                    .text_color(c.tertiary)
                    .child(format!("{:.0}%", (ch.cache_hit_rate * 100.0).clamp(0.0, 100.0))),
            )
            .child(
                div()
                    .w(px(84.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c.text)
                    .child(prefs.format_money(ch.estimated_cost_usd)),
            )
            .child(
                div()
                    .w(px(72.0))
                    .flex_shrink_0()
                    .flex()
                    .justify_end()
                    .text_size(px(10.5))
                    .text_color(c.tertiary)
                    .child(format_iso_age(&ch.last_updated_at, now_ms)),
            )
            .into_any_element()
    }
}

fn render_rail_quota_bucket(bucket: &QuotaBucket, c: DashColors) -> AnyElement {
    let track_w = 314.0f32;
    let clamped = bucket.used_fraction.clamp(0.0, 1.0) as f32;
    let fill_w = if clamped > 0.0 {
        (track_w * clamped).max(4.0)
    } else {
        0.0
    };
    let bar_color = hex(bucket.level().dark_rgb_hex(), 1.0);
    let pct_color = c.quota_level(bucket.level());
    let row_title = if bucket.short_label == "5H" || bucket.short_label == "3P" {
        "5 小时".to_string()
    } else if bucket.short_label == "WK" || bucket.short_label == "3W" {
        "本周".to_string()
    } else {
        bucket.label.clone()
    };
    let safe_caption = bucket
        .safe_line_fraction
        .map(|f| format!("安全线 {:.0}%", (f * 100.0).clamp(0.0, 100.0)));

    div()
        .flex()
        .flex_col()
        .gap(px(2.5))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(12.0))
                .child(div().font_weight(FontWeight::MEDIUM).child(row_title))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pct_color)
                        .child(bucket.formatted_percent()),
                ),
        )
        .child(
            div()
                .relative()
                .w(px(track_w))
                .h(px(10.0))
                .flex()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(c.track)
                        .child(div().w(px(fill_w)).h_full().rounded_full().bg(bar_color)),
                )
                .when_some(bucket.safe_line_fraction, |el, safe_frac| {
                    let safe_x =
                        (track_w * safe_frac.clamp(0.0, 1.0) as f32).clamp(1.0, track_w - 2.0);
                    el.child(
                        div()
                            .absolute()
                            .left(px(safe_x))
                            .top(px(0.5))
                            .w(px(1.5))
                            .h(px(9.0))
                            .rounded_full()
                            .bg(c.peak_tick),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(10.0))
                .text_color(c.tertiary)
                .child(safe_caption.unwrap_or_default())
                .child(bucket.reset_caption()),
        )
        .into_any_element()
}

fn render_collaboration_strip(
    items: &[CollaborationModeSummary],
    prefs: &AppPreferences,
    c: DashColors,
) -> AnyElement {
    let mut bar = div()
        .w_full()
        .h(px(4.5))
        .rounded_full()
        .bg(c.track)
        .overflow_hidden()
        .flex()
        .flex_row();

    let mut legend = div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap_x(px(10.0))
        .gap_y(px(3.0))
        .text_size(px(10.0));

    for item in items {
        let share = item.share.clamp(0.0, 1.0) as f32;
        let col = collab_dot_color(item.mode);
        if share > 0.002 {
            bar = bar.child(div().w(relative(share)).h_full().bg(col));
        }
        let val = if item.cost_usd > 0.005 {
            prefs.format_money(item.cost_usd)
        } else {
            format_compact_tokens(item.total_tokens)
        };
        legend = legend.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(div().w(px(5.0)).h(px(5.0)).rounded_full().bg(col))
                .child(
                    div()
                        .text_color(c.secondary)
                        .child(collab_label_zh(item.mode)),
                )
                .child(
                    div()
                        .text_color(c.tertiary)
                        .child(format!("{:.1}% · {val}", item.share * 100.0)),
                ),
        );
    }

    div()
        .pt(px(6.0))
        .border_t_1()
        .border_color(c.divider)
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(c.secondary)
                .child("协作来源"),
        )
        .child(bar)
        .child(legend)
        .into_any_element()
}

fn render_context_block(
    ctx: &SessionContextSummary,
    c: DashColors,
    on_open_compactions: impl Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let win = ctx.context_window_tokens.max(1);
    let used_frac = (ctx.current_tokens as f64 / win as f64).clamp(0.0, 1.0);
    let fill_frac = (used_frac as f32).clamp(0.02, 1.0);
    let peak_frac = (ctx.peak_context_tokens as f64 / win as f64).clamp(0.0, 0.995) as f32;
    let free_tokens = win.saturating_sub(ctx.current_tokens);

    let part_sum = (ctx.latest_cache_read_tokens
        + ctx.latest_uncached_input_tokens
        + ctx.latest_thinking_tokens
        + ctx.latest_reply_tokens)
        .max(1) as f64;
    let p_cache = ctx.latest_cache_read_tokens as f64 / part_sum;
    let p_input = ctx.latest_uncached_input_tokens as f64 / part_sum;
    let p_think = ctx.latest_thinking_tokens as f64 / part_sum;
    let p_reply = ctx.latest_reply_tokens as f64 / part_sum;

    let col_cache = c.accent;
    let col_input = c.ctx_input_bar;
    let col_think = hex(0xE3A24B, 1.0);
    let col_reply = hex(0x219653, 1.0);

    let win_str = if win >= 1_000_000 && win % 1_000_000 == 0 {
        format!("{}M", win / 1_000_000)
    } else {
        format_compact_tokens(win)
    };

    div()
        .pt(px(2.0))
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(c.secondary)
                                .child("当前上下文"),
                        )
                        .child(if ctx.compaction_count > 0 {
                            div()
                                .id("dash-ctx-compact-btn")
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(4.5))
                                .bg(c.control_bg)
                                .border_1()
                                .border_color(c.control_border)
                                .cursor_pointer()
                                .hover(|s| s.bg(c.row_hover_bg))
                                .on_mouse_down(MouseButton::Left, on_open_compactions)
                                .text_size(px(10.0))
                                .text_color(c.secondary)
                                .child(format!("已压缩 {} 次", ctx.compaction_count))
                                .into_any_element()
                        } else {
                            div()
                                .text_size(px(10.0))
                                .text_color(c.tertiary)
                                .child("未压缩")
                                .into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.0))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(c.text)
                                .child(format_compact_tokens(ctx.current_tokens)),
                        )
                        .child(
                            div()
                                .text_color(c.tertiary)
                                .child(format!(
                                    "/ {win_str} ({:.1}%) · 峰值 {}",
                                    used_frac * 100.0,
                                    format_compact_tokens(ctx.peak_context_tokens)
                                )),
                        ),
                ),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h(px(10.0))
                .flex()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .h(px(5.0))
                        .rounded_full()
                        .bg(c.track)
                        .overflow_hidden()
                        .child(
                            div()
                                .w(relative(fill_frac))
                                .h_full()
                                .flex()
                                .flex_row()
                                .when(ctx.latest_cache_read_tokens > 0, |el| {
                                    el.child(div().w(relative(p_cache as f32)).h_full().bg(col_cache))
                                })
                                .when(ctx.latest_uncached_input_tokens > 0, |el| {
                                    el.child(
                                        div()
                                            .w(relative((p_input as f32).max(0.015)))
                                            .h_full()
                                            .bg(col_input),
                                    )
                                })
                                .when(ctx.latest_thinking_tokens > 0, |el| {
                                    el.child(
                                        div()
                                            .w(relative((p_think as f32).max(0.015)))
                                            .h_full()
                                            .bg(col_think),
                                    )
                                })
                                .when(ctx.latest_reply_tokens > 0, |el| {
                                    el.child(
                                        div()
                                            .w(relative((p_reply as f32).max(0.015)))
                                            .h_full()
                                            .bg(col_reply),
                                    )
                                }),
                        ),
                )
                .when(ctx.peak_context_tokens > 0, |el| {
                    el.child(
                        div()
                            .absolute()
                            .left(relative(peak_frac))
                            .top(px(0.5))
                            .w(px(1.5))
                            .h(px(9.0))
                            .rounded_full()
                            .bg(c.peak_tick),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .text_size(px(10.5))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.0))
                        .flex_wrap()
                        .child(ctx_legend_item(
                            col_cache,
                            "历史缓存",
                            ctx.latest_cache_read_tokens,
                            p_cache,
                            c,
                        ))
                        .child(ctx_legend_item(
                            col_input,
                            "新增输入",
                            ctx.latest_uncached_input_tokens,
                            p_input,
                            c,
                        ))
                        .child(ctx_legend_item(
                            col_think,
                            "思考过程",
                            ctx.latest_thinking_tokens,
                            p_think,
                            c,
                        ))
                        .child(ctx_legend_item(
                            col_reply,
                            "模型回复",
                            ctx.latest_reply_tokens,
                            p_reply,
                            c,
                        )),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(c.tertiary)
                        .child(format!("剩余 {}", format_compact_tokens(free_tokens))),
                ),
        )
        .into_any_element()
}

fn ctx_legend_item(
    color: gpui::Hsla,
    label: &'static str,
    tokens: u64,
    share: f64,
    c: DashColors,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.5))
        .child(div().w(px(6.0)).h(px(6.0)).rounded(px(1.5)).bg(color))
        .child(div().text_color(c.tertiary).child(label))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text)
                .child(format_compact_tokens(tokens)),
        )
        .child(
            div()
                .text_color(c.tertiary)
                .child(format!("{:.1}%", share * 100.0)),
        )
        .into_any_element()
}

fn focus_kpi(label: &'static str, value: &str, c: DashColors) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_end()
        .gap(px(2.0))
        .child(div().text_size(px(10.5)).text_color(c.tertiary).child(label))
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text)
                .child(value.to_string()),
        )
        .into_any_element()
}

fn focus_tok_item(
    dot: gpui::Hsla,
    label: &'static str,
    tokens: &str,
    extra: Option<String>,
    cost: &str,
    c: DashColors,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.5))
        .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(dot))
        .child(div().text_color(c.secondary).child(label))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text)
                .child(tokens.to_string()),
        )
        .when_some(extra, |el, s| {
            el.child(div().text_color(c.tertiary).child(s))
        })
        .child(div().text_color(c.tertiary).child(format!("({cost})")))
        .into_any_element()
}

fn render_source_badge(
    source: Option<SessionSource>,
    source_label: Option<&str>,
    c: DashColors,
) -> AnyElement {
    let (text, bg, fg) = match source {
        Some(SessionSource::External) => (
            source_label
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("外部")
                .to_string(),
            c.source_ext_bg,
            c.source_ext_fg,
        ),
        Some(SessionSource::Cli) => ("CLI".to_string(), c.source_cli_bg, c.source_cli_fg),
        Some(SessionSource::Desktop) | None => {
            ("桌面".to_string(), c.source_desktop_bg, c.source_desktop_fg)
        }
    };
    div()
        .flex_shrink_0()
        .px(px(5.0))
        .py(px(1.0))
        .rounded(px(3.5))
        .bg(bg)
        .text_size(px(9.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(text)
        .into_any_element()
}

fn collab_label_zh(mode: CollaborationMode) -> &'static str {
    match mode {
        CollaborationMode::Solo => "单会话",
        CollaborationMode::Teamwork => "Teamwork",
        CollaborationMode::Swarm => "蜂群",
        CollaborationMode::Subagent => "子代理",
    }
}

fn collab_dot_color(mode: CollaborationMode) -> gpui::Hsla {
    match mode {
        CollaborationMode::Solo => hex(0x5EC27B, 1.0),
        CollaborationMode::Teamwork => hex(0xE3A24B, 1.0),
        CollaborationMode::Swarm => hex(0x4F8CFF, 1.0),
        CollaborationMode::Subagent => hex(0xA78BFA, 1.0),
    }
}

fn collab_badge_colors(mode: CollaborationMode, is_light: bool) -> (gpui::Hsla, gpui::Hsla) {
    if is_light {
        match mode {
            CollaborationMode::Solo => (hex(0x218C44, 0.13), hex(0x1E7B3C, 1.0)),
            CollaborationMode::Teamwork => (hex(0xE3A24B, 0.18), hex(0xA6620B, 1.0)),
            CollaborationMode::Swarm => (hex(0x4F8CFF, 0.13), hex(0x2C6BE8, 1.0)),
            CollaborationMode::Subagent => (hex(0x7C4DFF, 0.12), hex(0x6D3DF2, 1.0)),
        }
    } else {
        match mode {
            CollaborationMode::Solo => (hex(0x5EC27B, 0.16), hex(0x8BE0A2, 1.0)),
            CollaborationMode::Teamwork => (hex(0xE3A24B, 0.18), hex(0xF6CF8C, 1.0)),
            CollaborationMode::Swarm => (hex(0x4F8CFF, 0.18), hex(0x9BC6FF, 1.0)),
            CollaborationMode::Subagent => (hex(0xA78BFA, 0.18), hex(0xD8B4FE, 1.0)),
        }
    }
}

fn format_iso_age(iso: &str, now_ms: i64) -> String {
    parse_iso8601_ms(iso)
        .map(|ms| format_relative_age(((now_ms - ms).max(0) as f64) / 1000.0, true))
        .unwrap_or_else(|| "—".to_string())
}

fn rail_hairline(c: DashColors) -> AnyElement {
    div().w_full().h(px(1.0)).bg(c.divider).into_any_element()
}

fn rail_metric(label: &'static str, value: &str, c: DashColors) -> AnyElement {
    div()
        .flex()
        .items_center()
        .child(div().text_color(c.tertiary).child(label))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text)
                .child(value.to_string()),
        )
        .into_any_element()
}

fn rail_tok_col(label: &'static str, value: &str, dot: gpui::Hsla, c: DashColors) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(dot))
                .child(div().text_size(px(10.5)).text_color(c.tertiary).child(label)),
        )
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text)
                .child(value.to_string()),
        )
        .into_any_element()
}

fn total_request_duration_ms(item: &SessionRequestItem) -> Option<u64> {
    match (item.ttft_ms, item.streaming_ms) {
        (Some(ttft), Some(stream)) => Some(ttft.saturating_add(stream)),
        (None, Some(stream)) => Some(stream),
        (Some(ttft), None) => Some(ttft),
        (None, None) => None,
    }
}

fn format_duration_zh(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms} ms")
    } else if ms < 10_000 {
        format!("{:.1} 秒", ms as f64 / 1000.0)
    } else {
        format!("{:.0} 秒", (ms as f64 / 1000.0).round())
    }
}

fn format_request_money(usd: f64, prefs: &AppPreferences) -> String {
    let safe = if usd.is_finite() { usd.max(0.0) } else { 0.0 };
    let (sym, val) = match prefs.currency {
        CurrencyCode::Usd => ("$", safe),
        CurrencyCode::Cny => {
            let rate = if prefs.cny_rate.is_finite() && prefs.cny_rate > 0.1 {
                prefs.cny_rate
            } else {
                7.2
            };
            ("¥", safe * rate)
        }
    };
    if val < 1.0 {
        format!("{sym}{val:.3}")
    } else {
        format!("{sym}{val:.2}")
    }
}
