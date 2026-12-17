use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Render,
    SharedString, Subscription, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
    rgba,
};
use platform::{PanelAnchor, PlatformEvent};
use usage_core::{
    AppPreferences, HubConnectionRuntimeState, HubPoolMode, HubRunMode, LiveProcessInfo,
    ProcessKind, QuotaBucket, QuotaSummary, RoutingAlertSummary, RoutingHealthStatus,
    SectionDensity, SpendPeriod, format_compact_tokens, format_relative_age,
};

use crate::state::{
    AppState, dismiss_current_panel_window, handle_platform_event, open_dashboard_window,
};
use crate::theme::{Palette, hex};
use crate::ui::settings::SettingsTab;
use crate::ui::star_icon::{four_point_star, sparkline_canvas, speed_dot_chart_canvas};

pub const PANEL_WIDTH_DIP: f32 = 356.0;
pub const PANEL_HEIGHT_DIP: f32 = 680.0;
pub const PANEL_HUB_HEIGHT_DIP: f32 = 840.0;
pub const PANEL_EXPANDED_HEIGHT_DIP: f32 = 848.0;

pub struct MainPanelView {
    state: Entity<AppState>,
    anchor: PanelAnchor,
    focus_handle: FocusHandle,
    opened_at: Instant,
    was_active: bool,
    show_speed_dot_chart: bool,
    _subscriptions: Vec<Subscription>,
}

impl MainPanelView {
    pub fn new(
        state: Entity<AppState>,
        anchor: PanelAnchor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let initial_h = state.read(cx).preferred_panel_height_dip();
        let _ = position_and_configure_panel_window(window, anchor, initial_h);

        let state_sub = cx.observe(&state, |_, _, cx| {
            cx.notify();
        });

        let state_for_blur = state.clone();
        let activation_sub = cx.observe_window_activation(window, move |this, window, cx| {
            if state_for_blur.read(cx).screenshot_mode {
                return;
            }
            let active = window.is_window_active();
            if active {
                this.was_active = true;
                return;
            }
            if this.was_active || this.opened_at.elapsed() > Duration::from_millis(260) {
                dismiss_current_panel_window(&state_for_blur, window, cx);
            }
        });

        let state_for_close = state.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let handle = window.window_handle();
            state_for_close.update(cx, |s, cx| {
                s.mark_panel_closed(handle, cx);
            });
            true
        });

        Self {
            state,
            anchor,
            focus_handle,
            opened_at: Instant::now(),
            was_active: false,
            show_speed_dot_chart: false,
            _subscriptions: vec![state_sub, activation_sub],
        }
    }

    pub fn apply_post_open_activation(&self, window: &Window, cx: &Context<Self>) -> Option<isize> {
        let h = self.state.read(cx).preferred_panel_height_dip();
        position_and_configure_panel_window(window, self.anchor, h)
    }

    fn dispatch(&self, ev: PlatformEvent, cx: &mut Context<Self>) {
        let state = self.state.clone();
        cx.defer(move |cx| {
            handle_platform_event(&state, ev, cx);
        });
    }
}

pub fn position_and_configure_panel_window(
    window: &Window,
    anchor: PanelAnchor,
    height_dip: f32,
) -> Option<isize> {
    #[cfg(target_os = "windows")]
    {
        use platform::windows::theme::{monitor_dpi_for_point, smart_panel_position};
        use platform::windows::window_ext::{
            configure_frosted_panel, hwnd_from_raw, show_and_activate_panel,
        };
        use raw_window_handle::HasWindowHandle;

        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return None;
        };
        let Some(hwnd) = hwnd_from_raw(handle.as_raw()) else {
            return None;
        };

        configure_frosted_panel(hwnd, true);

        let (probe_x, probe_y) = match anchor {
            PanelAnchor::TaskbarDock(r) | PanelAnchor::FloatingWidget(r) => {
                (r.center_x(), r.center_y())
            }
            PanelAnchor::TrayPoint { x, y } => (x, y),
        };
        let dpi = monitor_dpi_for_point(probe_x, probe_y) as f32;
        let scale = dpi / 96.0;
        let w_px = (PANEL_WIDTH_DIP * scale).round() as i32;
        let h_px = (height_dip * scale).round() as i32;
        let margin_px = (10.0 * scale).round() as i32;

        let (x, y) = smart_panel_position(anchor, w_px, h_px, margin_px);
        show_and_activate_panel(hwnd, x, y, w_px, h_px);
        return Some(hwnd.0 as isize);
    }

    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::HasWindowHandle;
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            platform::macos::panel_ext::configure_and_position_panel(
                handle.as_raw(),
                anchor,
                PANEL_WIDTH_DIP,
                height_dip,
            );
        }
        return None;
    }

    #[cfg(target_os = "linux")]
    {
        use raw_window_handle::HasWindowHandle;
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            platform::linux::window_ext::configure_and_position_x11_panel(
                handle.as_raw(),
                anchor,
                PANEL_WIDTH_DIP.round() as i32,
                height_dip.round() as i32,
            );
        }
        return None;
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (window, anchor, height_dip);
        None
    }
}

impl Render for MainPanelView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app_state = self.state.read(cx);
        let snapshot = app_state.snapshot.clone();
        let live_processes = app_state.live_processes.clone();
        let terminating_pids = app_state.terminating_pids.clone();
        let prefs = app_state.prefs.clone();
        let is_light = match prefs.theme {
            usage_core::ThemePreference::Light => true,
            usage_core::ThemePreference::Dark => false,
            usage_core::ThemePreference::System => platform::is_system_light_app_theme(),
        };
        Palette::set_light_mode(is_light);
        let period = app_state.selected_period;
        let proc_expanded = app_state.is_processes_expanded();
        let is_refreshing = app_state.is_refreshing;
        let sync_in_progress = app_state.sync_in_progress;
        let sync_status_message = app_state.sync_status_message.clone();
        let bridge_installed = app_state.bridge_status.is_installed();
        let has_update_badge = app_state.shows_settings_update_badge();
        let hub_connected = app_state.hub_settings.mode == HubRunMode::Connected;
        let hub_states = app_state.hub_states.clone();
        let spend = snapshot.spend_for(period).clone();

        let state_for_esc = self.state.clone();
        let state_for_proc = self.state.clone();
        let state_for_alerts = self.state.clone();
        let state_for_footer = self.state.clone();

        let has_unread_routing = snapshot.routing_alerts.unread_hard_count > 0
            || snapshot.routing_alerts.unread_suspected_count > 0;

        let mut body = div()
            .id("panel-body-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();

        if has_unread_routing {
            body = body.child(self.render_routing_alert_banner(
                &snapshot.routing_alerts,
                state_for_alerts,
            ));
        }

        let mut need_divider = false;
        if prefs.processes_density != SectionDensity::Hidden {
            body = body.child(self.render_processes_row(
                &snapshot.active_agents,
                &live_processes,
                &terminating_pids,
                snapshot.running_agent_count,
                proc_expanded,
                &prefs,
                state_for_proc,
            ));
            need_divider = true;
        }

        if prefs.quota_density != SectionDensity::Hidden {
            if need_divider {
                body = body.child(hairline());
            }
            body = body.child(self.render_limits_section(
                &snapshot.quota,
                prefs.quota_density,
                is_refreshing || sync_in_progress,
                sync_status_message.as_deref(),
                bridge_installed,
            ));
            need_divider = true;
        }

        if hub_connected {
            let active_groups: Vec<&HubConnectionRuntimeState> = hub_states
                .iter()
                .filter(|st| st.enabled && st.snapshot.is_some())
                .collect();
            if !active_groups.is_empty() {
                if need_divider {
                    body = body.child(hairline());
                }
                body = body.child(self.render_hub_section(&active_groups, &prefs, cx));
                need_divider = true;
            }
        }

        if prefs.show_output_speed && prefs.speed_density != SectionDensity::Hidden {
            if need_divider {
                body = body.child(hairline());
            }
            let now_ms = if snapshot.generated_at_ms > 0 {
                snapshot.generated_at_ms
            } else {
                chrono::Utc::now().timestamp_millis()
            };
            body = body.child(self.render_speed_section(
                &snapshot.speed,
                prefs.speed_density,
                now_ms,
                cx,
            ));
            need_divider = true;
        }

        if prefs.spend_density != SectionDensity::Hidden {
            if need_divider {
                body = body.child(hairline());
            }
            body = body.child(self.render_spend_section(
                &spend,
                period,
                prefs.spend_density,
                &prefs,
                cx,
            ));
        }

        div()
            .id("main-panel-root")
            .track_focus(&self.focus_handle)
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    dismiss_current_panel_window(&state_for_esc, window, cx);
                }
            })
            .size_full()
            .rounded(px(14.0))
            .bg(Palette::panel_backdrop())
            .border_1()
            .border_color(Palette::panel_border())
            .text_color(Palette::text())
            .font_family(platform::ui_font_family())
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.render_header(
                &snapshot.quota.plan_tier,
                snapshot.is_demo_data,
                snapshot.quota.is_official_bridge_ready,
                &snapshot.external_source_labels,
                prefs.floating_widget_enabled,
                cx,
            ))
            .child(body)
            .child(hairline())
            .child(self.render_footer(state_for_footer, is_refreshing, has_update_badge, cx))
    }
}

impl MainPanelView {
    fn render_header(
        &self,
        plan_tier: &str,
        is_demo: bool,
        has_official_quota: bool,
        external_sources: &[String],
        floating_enabled: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let plan_label = compact_plan_tier_label(plan_tier);
        let badge_bg = if has_official_quota {
            linear_gradient(
                135.0,
                linear_color_stop(hex(0x3B82F6, 1.0), 0.0),
                linear_color_stop(hex(0x6366F1, 1.0), 1.0),
            )
        } else {
            linear_gradient(
                135.0,
                linear_color_stop(hex(0x334155, 0.95), 0.0),
                linear_color_stop(hex(0x475569, 0.95), 1.0),
            )
        };

        let ext_badge = external_sources.first().cloned();
        let supports_floating = platform::desktop_capabilities().supports_floating_widget;
        let on_toggle_floating = cx.listener(|this, _, _, cx| {
            this.dispatch(PlatformEvent::ToggleFloatingWidget, cx);
        });

        div()
            .flex_shrink_0()
            .px(px(16.0))
            .pt(px(13.0))
            .pb(px(9.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .child(four_point_star(15.0, Palette::accent()))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Antigravity 用量"),
                    )
                    .when(is_demo, |el| {
                        el.child(
                            div()
                                .px(px(5.5))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(Palette::control_surface())
                                .text_size(px(9.5))
                                .text_color(Palette::secondary())
                                .child("演示"),
                        )
                    })
                    .when(!is_demo, |el| {
                        el.when_some(ext_badge, |el2, lbl| {
                            el2.child(
                                div()
                                    .px(px(5.5))
                                    .py(px(1.5))
                                    .rounded(px(4.0))
                                    .bg(Palette::accent_pill_bg())
                                    .text_size(px(9.5))
                                    .text_color(Palette::accent_pill_text())
                                    .child(format!("+{lbl}")),
                            )
                        })
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(supports_floating, |el| {
                        el.child(
                            div()
                                .id("header-toggle-floating")
                                .px(px(7.0))
                                .h(px(20.0))
                                .rounded_full()
                                .cursor_pointer()
                                .bg(if floating_enabled {
                                    Palette::accent_pill_bg()
                                } else {
                                    Palette::control_surface()
                                })
                                .border_1()
                                .border_color(if floating_enabled {
                                    Palette::accent_pill_border()
                                } else {
                                    Palette::card_border()
                                })
                                .hover(|s| s.bg(Palette::control_selected()))
                                .on_mouse_down(MouseButton::Left, on_toggle_floating)
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(3.5))
                                .text_size(px(9.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if floating_enabled {
                                    Palette::accent_pill_text()
                                } else {
                                    Palette::tertiary()
                                })
                                .child(
                                    div()
                                        .w(px(5.0))
                                        .h(px(5.0))
                                        .rounded_full()
                                        .bg(if floating_enabled {
                                            Palette::accent()
                                        } else {
                                            Palette::tertiary()
                                        }),
                                )
                                .child(if floating_enabled {
                                    "浮层 开"
                                } else {
                                    "浮层 关"
                                }),
                        )
                    })
                    .child(
                        div()
                            .px(px(9.0))
                            .h(px(20.0))
                            .rounded_full()
                            .bg(badge_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgba(0xFFFFFFFF))
                            .child(plan_label),
                    ),
            )
            .into_any_element()
    }

    fn render_routing_alert_banner(
        &self,
        alerts: &RoutingAlertSummary,
        state_entity: Entity<AppState>,
    ) -> AnyElement {
        let is_hard = alerts.unread_hard_count > 0 || alerts.status == RoutingHealthStatus::Hard;
        let accent = if is_hard {
            Palette::critical()
        } else {
            hex(0xE3A24B, 1.0)
        };
        let bg = if is_hard {
            hex(0xE5584F, 0.14)
        } else {
            hex(0xE3A24B, 0.14)
        };
        let border = if is_hard {
            hex(0xE5584F, 0.42)
        } else {
            hex(0xE3A24B, 0.42)
        };

        let title = if alerts.unread_hard_count > 0 {
            format!("路由异常 · {} 条确认异常", alerts.unread_hard_count)
        } else {
            format!("路由漂移 · {} 条疑似降级", alerts.unread_suspected_count)
        };
        let subtitle = alerts
            .latest_summary
            .clone()
            .unwrap_or_else(|| "近 24 小时检测到模型路由或思考异常".to_string());

        div()
            .flex_shrink_0()
            .px(px(16.0))
            .pb(px(6.0))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_start()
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
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(accent))
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(accent)
                                            .child(title),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(Palette::secondary())
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child({
                        let st_inspect = state_entity.clone();
                        let latest_cid = alerts.latest_session_id.clone();
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .id("btn-inspect-routing-session")
                                    .px(px(6.5))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(hex(0x4F8CFF, 0.22))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(hex(0x4F8CFF, 0.34)))
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        let target = latest_cid.clone();
                                        let st = st_inspect.clone();
                                        dismiss_current_panel_window(&st, window, cx);
                                        cx.defer(move |cx| {
                                            open_dashboard_window(&st, target, cx);
                                        });
                                    })
                                    .text_size(px(10.0))
                                    .text_color(Palette::accent_pill_text())
                                    .child("查看"),
                            )
                            .child(
                                div()
                                    .id("btn-mark-routing-read")
                                    .px(px(6.5))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(Palette::control_surface())
                                    .cursor_pointer()
                                    .hover(|s| s.bg(Palette::control_selected()))
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        state_entity
                                            .update(cx, |s, cx| s.mark_routing_alerts_read(cx));
                                    })
                                    .text_size(px(10.0))
                                    .text_color(Palette::text())
                                    .child("已读"),
                            )
                    }),
            )
            .into_any_element()
    }

    fn render_processes_row(
        &self,
        agents: &[usage_core::ActiveAgentSummary],
        live_processes: &[LiveProcessInfo],
        terminating_pids: &std::collections::HashSet<u32>,
        running_count: u32,
        expanded: bool,
        prefs: &AppPreferences,
        state_entity: Entity<AppState>,
    ) -> AnyElement {
        let chevron = if expanded { "▾" } else { "▸" };
        let total_rss_mb: u32 = live_processes.iter().map(|p| p.rss_mb).sum();

        let mut container = div().px(px(16.0)).pb(px(8.0)).flex().flex_col().gap(px(6.0));

        let header = div()
            .id("processes-toggle-row")
            .px(px(6.0))
            .py(px(3.5))
            .mx(px(-6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .hover(|s| s.bg(Palette::hover_surface()))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                let new_h = state_entity.update(cx, |s, cx| {
                    let _ = s.toggle_processes_expanded(cx);
                    s.preferred_panel_height_dip()
                });
                window.resize(gpui::size(px(PANEL_WIDTH_DIP), px(new_h)));
                adjust_panel_height_on_toggle(window, PANEL_WIDTH_DIP, new_h);
            })
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(Palette::secondary())
                    .child("活跃进程")
                    .child(div().text_size(px(10.5)).child(chevron)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .when(total_rss_mb > 0, |el| {
                        el.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(Palette::tertiary())
                                .child(format!("{total_rss_mb} MB")),
                        )
                    })
                    .child(if running_count > 0 {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded_full()
                            .bg(Palette::accent_pill_bg())
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(Palette::accent()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Palette::accent_pill_text())
                                    .child(format!("{running_count} 运行中")),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .text_size(px(11.5))
                            .text_color(Palette::tertiary())
                            .child("0 运行中")
                            .into_any_element()
                    }),
            );

        container = container.child(header);

        if expanded {
            let mut list = div()
                .flex()
                .flex_col()
                .gap(px(6.0))
                .p(px(8.0))
                .rounded(px(8.0))
                .bg(Palette::control_surface());

            if !live_processes.is_empty() {
                list = list.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(Palette::tertiary())
                        .child(format!("本机进程（{} 个 · 共 {total_rss_mb} MB）", live_processes.len())),
                );
                for proc in live_processes.iter().take(4) {
                    let kind_label = match proc.kind {
                        ProcessKind::AntigravityApp => "Antigravity",
                        ProcessKind::AgyCli => "agy CLI",
                        ProcessKind::T3Code => "T3 Code",
                    };
                    let caller = proc
                        .caller_label
                        .as_deref()
                        .map(|c| format!(" · {c}"))
                        .unwrap_or_default();
                    let pid = proc.pid;
                    let is_stopping = terminating_pids.contains(&pid);
                    let st_kill = self.state.clone();
                    list = list.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .text_size(px(10.5))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(Palette::secondary())
                                    .child(format!("{kind_label} (PID {pid}){caller}")),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_color(Palette::tertiary())
                                            .child(format!("{} MB", proc.rss_mb)),
                                    )
                                    .child(if is_stopping {
                                        div()
                                            .text_size(px(9.5))
                                            .text_color(Palette::tertiary())
                                            .child("结束中…")
                                            .into_any_element()
                                    } else {
                                        div()
                                            .id(SharedString::from(format!("proc-stop-{pid}")))
                                            .px(px(5.0))
                                            .py(px(1.0))
                                            .rounded(px(4.0))
                                            .cursor_pointer()
                                            .bg(hex(0xE5584F, 0.14))
                                            .hover(|s| s.bg(hex(0xE5584F, 0.28)))
                                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                st_kill.update(cx, |s, cx| {
                                                    s.terminate_process(pid, cx);
                                                });
                                            })
                                            .text_size(px(9.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(hex(0xFF9E98, 1.0))
                                            .child("结束")
                                            .into_any_element()
                                    }),
                            ),
                    );
                }
            }

            if agents.is_empty() && live_processes.is_empty() {
                list = list.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(Palette::tertiary())
                        .child("暂未检测到运行中的任务或本地会话"),
                );
            } else if !agents.is_empty() {
                list = list.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(Palette::tertiary())
                        .child(if running_count > 0 {
                            "活跃对话会话"
                        } else {
                            "最近会话"
                        }),
                );
                for agent in agents.iter().take(3) {
                    let right_metric = prefs.format_money(agent.estimated_cost_usd);
                    let meta_line = if let Some(ref tag) = agent.collaboration_tag {
                        format!(
                            "{} · {} · {} · {} 轮",
                            agent.runner, agent.model, tag, agent.turn_count
                        )
                    } else {
                        format!(
                            "{} · {} · {} 轮",
                            agent.runner, agent.model, agent.turn_count
                        )
                    };

                    let st_agent_open = self.state.clone();
                    let agent_cid = agent.conversation_id.clone();
                    list = list.child(
                        div()
                            .id(SharedString::from(format!(
                                "active-agent-row-{}",
                                if agent_cid.is_empty() {
                                    agent.title.clone()
                                } else {
                                    agent_cid.clone()
                                }
                            )))
                            .px(px(4.0))
                            .py(px(2.5))
                            .mx(px(-4.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(Palette::hover_surface()))
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                let cid = agent_cid.clone();
                                let st = st_agent_open.clone();
                                dismiss_current_panel_window(&st, window, cx);
                                cx.defer(move |cx| {
                                    let focus = (!cid.is_empty()).then_some(cid);
                                    open_dashboard_window(&st, focus, cx);
                                });
                            })
                            .flex()
                            .flex_col()
                            .gap(px(1.5))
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
                                            .items_center()
                                            .gap(px(5.0))
                                            .when(agent.is_running, |el| {
                                                el.child(
                                                    div()
                                                        .w(px(5.5))
                                                        .h(px(5.5))
                                                        .flex_shrink_0()
                                                        .rounded_full()
                                                        .bg(Palette::live_green()),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .truncate()
                                                    .child(agent.title.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .text_color(Palette::tertiary())
                                            .flex_shrink_0()
                                            .child(right_metric),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(Palette::secondary())
                                    .truncate()
                                    .child(meta_line),
                            ),
                    );
                }
            }

            container = container.child(list);
        }

        container.into_any_element()
    }

    fn render_limits_section(
        &self,
        quota: &QuotaSummary,
        density: SectionDensity,
        is_syncing: bool,
        sync_msg: Option<&str>,
        bridge_installed: bool,
    ) -> AnyElement {
        let status_text = if is_syncing || quota.is_syncing {
            "正在无感同步...".to_string()
        } else if quota.is_official_bridge_ready && quota.is_stale {
            format!("{}（已过期）", quota.synced_age_label)
        } else {
            quota.synced_age_label.clone()
        };

        let status_color = if is_syncing || quota.is_syncing {
            Palette::accent()
        } else if !quota.is_official_bridge_ready || quota.is_stale {
            hex(0xE3A24B, 0.95)
        } else {
            Palette::tertiary()
        };

        let st_sync_hdr = self.state.clone();
        let mut section = div()
            .px(px(16.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Palette::secondary())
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
                                    .text_color(status_color)
                                    .child(status_text),
                            )
                            .when(quota.is_official_bridge_ready && !is_syncing, |el| {
                                el.child(
                                    div()
                                        .id("panel-inline-resync-chip")
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .cursor_pointer()
                                        .bg(Palette::control_surface())
                                        .hover(|s| s.bg(Palette::hover_surface()))
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            st_sync_hdr
                                                .update(cx, |s, cx| s.trigger_official_quota_sync(cx));
                                        })
                                        .text_size(px(9.5))
                                        .text_color(Palette::secondary())
                                        .child("同步"),
                                )
                            }),
                    ),
            );

        if quota.is_official_bridge_ready && !quota.buckets.is_empty() {
            if density == SectionDensity::Simple {
                let mut row = div().flex().items_center().gap(px(6.0)).flex_wrap();
                for bucket in &quota.buckets {
                    let is_idle_3p = (bucket.short_label == "3P" || bucket.short_label == "3W")
                        && bucket.used_fraction <= 0.0001
                        && bucket.reset_label.as_deref() == Some("-");
                    if is_idle_3p {
                        continue;
                    }
                    let col = Palette::quota_level(bucket.level());
                    row = row.child(
                        div()
                            .flex_1()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(6.0))
                            .bg(Palette::control_surface())
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .text_color(Palette::secondary())
                                    .child(bucket.label.clone()),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(col)
                                    .child(bucket.formatted_percent()),
                            ),
                    );
                }
                section = section.child(row);
            } else {
                let mut active_buckets: Vec<&QuotaBucket> = Vec::new();
                let mut idle_3p_buckets: Vec<&QuotaBucket> = Vec::new();
                for bucket in &quota.buckets {
                    let is_idle_3p = (bucket.short_label == "3P" || bucket.short_label == "3W")
                        && bucket.used_fraction <= 0.0001
                        && bucket.reset_label.as_deref() == Some("-");
                    if is_idle_3p {
                        idle_3p_buckets.push(bucket);
                    } else {
                        active_buckets.push(bucket);
                    }
                }
                for bucket in active_buckets {
                    section = section.child(render_quota_bucket(bucket));
                }
                if !idle_3p_buckets.is_empty() {
                    let summary_parts: Vec<String> = idle_3p_buckets
                        .iter()
                        .map(|b| {
                            let short_zh = if b.short_label == "3W" {
                                "本周"
                            } else {
                                "5 小时"
                            };
                            format!("{short_zh} {}", b.formatted_percent())
                        })
                        .collect();
                    section = section.child(
                        div()
                            .px(px(8.0))
                            .py(px(4.5))
                            .rounded(px(6.0))
                            .bg(Palette::control_surface())
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(10.5))
                            .child(
                                div()
                                    .text_color(Palette::secondary())
                                    .child(format!("第三方模型 · {}", summary_parts.join(" / "))),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(Palette::tertiary())
                                    .child("暂未触发周期"),
                            ),
                    );
                }
            }
        } else {
            let st_sync = self.state.clone();
            let st_bridge = self.state.clone();
            let hint_line = sync_msg.unwrap_or(
                "严格区分官方配额与本地统计，绝不伪造百分比。可一键后台同步或安装可逆桥接。",
            );

            section = section.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(Palette::control_surface())
                    .border_1()
                    .border_color(Palette::card_border())
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Palette::text())
                                    .child("尚未获取到 agy CLI 官方配额快照"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(Palette::tertiary())
                                    .child(hint_line.to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("panel-sync-quota-btn")
                                    .px(px(8.0))
                                    .py(px(3.5))
                                    .rounded(px(5.5))
                                    .cursor_pointer()
                                    .bg(Palette::accent_pill_bg())
                                    .border_1()
                                    .border_color(Palette::accent_pill_border())
                                    .hover(|s| s.bg(hex(0x4F8CFF, 0.36)))
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        st_sync.update(cx, |s, cx| s.trigger_official_quota_sync(cx));
                                    })
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Palette::accent_pill_text())
                                    .child(if is_syncing { "同步中..." } else { "立即无感同步" }),
                            )
                            .child(
                                div()
                                    .id("panel-install-bridge-btn")
                                    .px(px(8.0))
                                    .py(px(3.5))
                                    .rounded(px(5.5))
                                    .cursor_pointer()
                                    .bg(Palette::control_surface())
                                    .border_1()
                                    .border_color(Palette::card_border())
                                    .hover(|s| s.bg(Palette::control_selected()))
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        st_bridge.update(cx, |s, cx| s.install_statusline_bridge(cx));
                                    })
                                    .text_size(px(10.5))
                                    .text_color(Palette::secondary())
                                    .child(if bridge_installed {
                                        "桥接已安装"
                                    } else {
                                        "一键配置桥接"
                                    }),
                            ),
                    ),
            );
        }

        section.into_any_element()
    }

    fn render_speed_section(
        &self,
        speed: &usage_core::OutputSpeedStats,
        density: SectionDensity,
        now_ms: i64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let prefix = if speed.is_exact_streaming { "" } else { "~" };
        let speed_val = if speed.has_data && speed.tokens_per_sec > 0.0 {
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

        let ctx_pct = (speed.context_used_fraction.clamp(0.0, 1.0) * 100.0).round() as u32;
        if density == SectionDensity::Simple {
            let ttft_part = speed
                .mean_ttft_ms
                .map(|t| format!(" · 首字 {:.1}s", t as f64 / 1000.0))
                .unwrap_or_default();
            return div()
                .px(px(16.0))
                .py(px(7.0))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_color(Palette::secondary())
                                .child("输出速度"),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(Palette::text())
                                .child(format!("{speed_val} tok/s{ttft_part}")),
                        ),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(Palette::tertiary())
                        .child(if speed.context_current_tokens > 0 {
                            format!("上下文 {ctx_pct}%")
                        } else {
                            status_label
                        }),
                )
                .into_any_element();
        }
        let sub_line = if speed.context_current_tokens > 0 {
            format!(
                "{} · 上下文 {}% ({})",
                speed.active_model,
                ctx_pct,
                format_compact_tokens(speed.context_current_tokens)
            )
        } else {
            speed.active_model.clone()
        };

        div()
            .px(px(16.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(Palette::secondary())
                                    .child("输出速度"),
                            )
                            .when_some(speed.mean_ttft_ms, |el, ttft| {
                                el.child(
                                    div()
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(Palette::control_surface())
                                        .text_size(px(9.5))
                                        .text_color(Palette::tertiary())
                                        .child(format!("首字 {:.1}s", ttft as f64 / 1000.0)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                div()
                                    .w(px(6.0))
                                    .h(px(6.0))
                                    .rounded_full()
                                    .bg(if speed.is_active {
                                        Palette::live_green()
                                    } else {
                                        Palette::tertiary()
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(if speed.is_active {
                                        Palette::live_green()
                                    } else {
                                        Palette::tertiary()
                                    })
                                    .child(status_label),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_end()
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
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(px(22.0))
                                            .font_weight(FontWeight::BOLD)
                                            .line_height(px(24.0))
                                            .child(speed_val),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(Palette::secondary())
                                            .child(if speed.is_exact_streaming {
                                                "tok/s · 精确"
                                            } else {
                                                "tok/s"
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(Palette::tertiary())
                                    .truncate()
                                    .child(sub_line),
                            ),
                    )
                    .child(if self.show_speed_dot_chart {
                        let s1_label = speed
                            .recent_1h_tok_per_sec
                            .map(|v| format!("{prefix}{} tok/s", v.round() as u32))
                            .unwrap_or_else(|| "—".to_string());
                        div()
                            .id("panel-speed-chart-toggle-back")
                            .cursor_pointer()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(Palette::hover_surface()))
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
                                    .text_color(Palette::secondary())
                                    .child(s1_label),
                            )
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(Palette::tertiary())
                                    .child(format!("近 1 小时 · {} 次", speed.recent_1h_reply_count)),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .id("panel-speed-spark-toggle")
                            .cursor_pointer()
                            .rounded(px(5.0))
                            .hover(|s| s.bg(Palette::hover_surface()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.show_speed_dot_chart = true;
                                    cx.notify();
                                }),
                            )
                            .child(sparkline_canvas(
                                speed.sparkline_samples.clone(),
                                104.0,
                                28.0,
                            ))
                            .into_any_element()
                    }),
            )
            .when(self.show_speed_dot_chart && !speed.recent_1h_samples.is_empty(), |el| {
                el.child(
                    div()
                        .id("panel-speed-dot-chart-box")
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
                            324.0,
                            52.0,
                            false,
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(9.5))
                                .text_color(Palette::tertiary())
                                .child("1 小时前")
                                .child("点击切回折线图")
                                .child("现在"),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_spend_section(
        &self,
        spend: &usage_core::SpendSummary,
        active_period: SpendPeriod,
        density: SectionDensity,
        prefs: &AppPreferences,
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

        let mut mini_bars = div().flex().items_end().gap(px(3.0)).h(px(30.0));
        let last_idx = spend.daily_points.len().saturating_sub(1);
        for (idx, pt) in spend.daily_points.iter().enumerate() {
            let ratio = (pt.total_tokens as f32 / max_daily as f32).clamp(0.0, 1.0);
            let h = if pt.total_tokens > 0 {
                (ratio * 28.0).max(3.0)
            } else {
                2.0
            };
            let color = if idx == last_idx {
                Palette::accent()
            } else {
                Palette::bar_muted()
            };
            mini_bars = mini_bars.child(
                div()
                    .w(px(5.0))
                    .h(px(h))
                    .rounded(px(1.5))
                    .bg(color),
            );
        }

        let cache_bar_w = (324.0 * spend.cache_hit_rate.clamp(0.0, 1.0) as f32).max(4.0);
        let month_tab_label = if prefs.billing_day > 0 {
            "本月周期"
        } else {
            "本月周期"
        };

        let mut section = div()
            .px(px(16.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Palette::secondary())
                            .flex_shrink_0()
                            .child("本期消耗"),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(Palette::tertiary())
                            .truncate()
                            .child(spend.period_range_label.clone()),
                    ),
            )
            .child(
                div()
                    .p(px(2.5))
                    .rounded(px(8.0))
                    .bg(Palette::control_surface())
                    .flex()
                    .gap(px(2.0))
                    .child(self.period_tab(month_tab_label, SpendPeriod::Month, active_period, cx))
                    .child(self.period_tab("本周期", SpendPeriod::Week, active_period, cx))
                    .child(self.period_tab("每日", SpendPeriod::Day, active_period, cx)),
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
                                            .id("panel-spend-currency-toggle")
                                            .cursor_pointer()
                                            .rounded(px(5.0))
                                            .hover(|s| s.bg(Palette::hover_surface()))
                                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                st_currency.update(cx, |s, cx| {
                                                    s.prefs.currency = s.prefs.currency.toggled();
                                                    s.persist_preferences();
                                                    s.sync_native_host();
                                                    cx.notify();
                                                });
                                            })
                                            .text_size(px(22.0))
                                            .font_weight(FontWeight::BOLD)
                                            .line_height(px(24.0))
                                            .child(prefs.format_money(spend.estimated_cost_usd)),
                                    )
                                    .when_some(spend.projected_cost_usd, |el, proj| {
                                        el.child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(Palette::tertiary())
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
                                    .text_color(Palette::tertiary())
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
                    .child(metric_pair(
                        "总 Tokens ",
                        &format_compact_tokens(spend.total_tokens),
                    ))
                    .child(metric_pair("请求 ", &spend.request_count.to_string()))
                    .child(metric_pair("今日 ", &prefs.format_money(spend.today_cost_usd))),
            );

        if density == SectionDensity::Simple {
            return section.into_any_element();
        }

        section = section
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(token_col(
                        "新增输入",
                        &format_compact_tokens(spend.input_tokens),
                        Palette::input_dot(),
                    ))
                    .child(token_col(
                        "输出",
                        &format_compact_tokens(spend.output_tokens),
                        Palette::output_dot(),
                    ))
                    .child(token_col(
                        "缓存命中",
                        &format_compact_tokens(spend.cache_read_tokens),
                        Palette::accent(),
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
                            .child(div().text_color(Palette::secondary()).child("缓存命中率"))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_color(Palette::tertiary())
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
                            .w(px(324.0))
                            .h(px(3.5))
                            .rounded_full()
                            .bg(Palette::track())
                            .child(
                                div()
                                    .w(px(cache_bar_w))
                                    .h_full()
                                    .rounded_full()
                                    .bg(Palette::cache_bar()),
                            ),
                    ),
            );

        if !spend.models.is_empty() {
            let mut models_box = div().flex().flex_col().gap(px(3.5));
            for item in &spend.models {
                models_box = models_box.child(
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
                                .flex()
                                .items_center()
                                .gap(px(4.5))
                                .child(
                                    div()
                                        .text_color(Palette::secondary())
                                        .truncate()
                                        .child(item.model_name.clone()),
                                )
                                .when_some(item.thinking_fraction, |el, tf| {
                                    el.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(4.0))
                                            .py(px(0.5))
                                            .rounded(px(3.5))
                                            .bg(hex(0xA855F7, 0.16))
                                            .text_size(px(9.0))
                                            .text_color(Palette::thinking_tag_text())
                                            .child(format!("思 {}%", (tf * 100.0).round() as u32)),
                                    )
                                })
                                .when_some(item.source_tag.clone(), |el, tag| {
                                    el.child(
                                        div()
                                            .flex_shrink_0()
                                            .px(px(4.0))
                                            .py(px(0.5))
                                            .rounded(px(3.5))
                                            .bg(Palette::accent_pill_bg())
                                            .text_size(px(9.0))
                                            .text_color(Palette::accent_pill_text())
                                            .child(tag),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_color(Palette::tertiary())
                                        .child(format!("{:.1}%", item.share_fraction * 100.0)),
                                )
                                .child(
                                    div()
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(prefs.format_money(item.estimated_cost_usd)),
                                ),
                        ),
                );
            }
            section = section.child(models_box);
        }

        section.into_any_element()
    }

    fn period_tab(
        &self,
        label: &'static str,
        period: SpendPeriod,
        active: SpendPeriod,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_selected = period == active;
        let state = self.state.clone();
        div()
            .id(SharedString::from(format!("period-tab-{label}")))
            .flex_1()
            .py(px(4.5))
            .rounded(px(6.0))
            .cursor_pointer()
            .bg(if is_selected {
                Palette::control_selected()
            } else {
                rgba(0x00000000).into()
            })
            .hover(|s| {
                if is_selected {
                    s
                } else {
                    s.bg(Palette::hover_surface())
                }
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                state.update(cx, |s, cx| s.set_period(period, cx));
            })
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.5))
            .font_weight(if is_selected {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if is_selected {
                Palette::text()
            } else {
                Palette::secondary()
            })
            .child(label)
            .into_any_element()
    }

    fn render_hub_section(
        &self,
        active_groups: &[&HubConnectionRuntimeState],
        prefs: &AppPreferences,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on_open_hub_settings = cx.listener(|this, _, window, cx| {
            let st = this.state.clone();
            st.update(cx, |s, cx| {
                s.set_settings_tab(SettingsTab::GroupHub, cx);
            });
            dismiss_current_panel_window(&st, window, cx);
            cx.defer(move |cx| {
                handle_platform_event(&st, PlatformEvent::OpenSettings, cx);
            });
        });

        let mut container = div()
            .px(px(16.0))
            .py(px(11.0))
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
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Palette::secondary())
                            .child("群组云同步"),
                    )
                    .child(
                        div()
                            .id("panel-open-hub-settings")
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .cursor_pointer()
                            .hover(|s| s.bg(Palette::hover_surface()))
                            .on_mouse_down(MouseButton::Left, on_open_hub_settings)
                            .text_size(px(10.0))
                            .text_color(Palette::accent())
                            .child("管理 ›"),
                    ),
            );

        for st in active_groups.iter().take(2) {
            let Some(ref snap) = st.snapshot else {
                continue;
            };
            let mode_tag = match snap.group.mode {
                HubPoolMode::SharedPool => "共享池",
                HubPoolMode::IndependentPool => "独立池",
            };
            let self_locked = snap.self_member.as_ref().is_some_and(|m| m.locked);
            let self_over = snap
                .self_member
                .as_ref()
                .is_some_and(|m| m.gemini_over_quota || m.third_party_over_quota);
            let mut title_row = div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(Palette::text())
                        .child(snap.group.name.clone()),
                )
                .child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(Palette::accent_pill_bg())
                        .text_size(px(9.0))
                        .text_color(Palette::accent_pill_text())
                        .child(mode_tag),
                );
            if self_locked {
                title_row = title_row.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(hex(0xE5584F, 0.22))
                        .text_size(px(9.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(Palette::critical())
                        .child("已锁定"),
                );
            } else if self_over {
                title_row = title_row.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(hex(0xE5584F, 0.22))
                        .text_size(px(9.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(Palette::critical())
                        .child("超额"),
                );
            }
            let mut card = div()
                .p(px(9.0))
                .rounded(px(8.0))
                .bg(Palette::sub_surface())
                .border_1()
                .border_color(Palette::card_border())
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(title_row)
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(Palette::secondary())
                                .child(format!(
                                    "7日 {}",
                                    prefs.format_money(snap.totals.week_cost_usd)
                                )),
                        ),
                );

            match snap.group.mode {
                HubPoolMode::SharedPool => {
                    if let Some(ref me) = snap.self_member {
                        let g_color = if me.gemini_over_quota {
                            Palette::critical()
                        } else if me.gemini_quota_usage_pct >= 80.0 {
                            Palette::warning()
                        } else {
                            Palette::live_green()
                        };
                        let t_color = if me.third_party_over_quota {
                            Palette::critical()
                        } else {
                            Palette::accent()
                        };
                        card = card.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(10.5))
                                .child(
                                    div().text_color(g_color).child(format!(
                                        "我的 Gemini {:.1}%/{:.0}%",
                                        me.gemini_share_of_pool_pct, me.quota_gemini_pct
                                    )),
                                )
                                .child(
                                    div().text_color(t_color).child(format!(
                                        "3P {:.1}%/{:.0}%",
                                        me.third_party_share_of_pool_pct, me.quota_third_party_pct
                                    )),
                                ),
                        );
                    }
                    let top_line: String = snap
                        .members
                        .iter()
                        .take(3)
                        .map(|m| format!("{} {:.0}%", m.name, m.gemini_share_of_pool_pct))
                        .collect::<Vec<_>>()
                        .join(" · ");
                    if !top_line.is_empty() {
                        card = card.child(
                            div()
                                .text_size(px(10.0))
                                .text_color(Palette::tertiary())
                                .truncate()
                                .child(top_line),
                        );
                    }
                }
                HubPoolMode::IndependentPool => {
                    for m in snap.members.iter().take(3) {
                        let quota_txt = m
                            .independent_quota
                            .as_ref()
                            .filter(|q| q.has_snapshot)
                            .map(|q| {
                                format!(
                                    "5h {:.0}% · 周 {:.0}%",
                                    q.gemini_5h_used_pct.unwrap_or(0.0),
                                    q.gemini_weekly_used_pct.unwrap_or(0.0)
                                )
                            })
                            .unwrap_or_else(|| format!("{} 设备", m.device_count));
                        card = card.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(10.0))
                                .child(
                                    div()
                                        .text_color(Palette::secondary())
                                        .truncate()
                                        .child(m.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_color(Palette::tertiary())
                                        .child(format!(
                                            "{quota_txt} · {}",
                                            prefs.format_money(m.week_cost_usd)
                                        )),
                                ),
                        );
                    }
                }
            }

            container = container.child(card);
        }

        container.into_any_element()
    }

    fn render_footer(
        &self,
        state_for_actions: Entity<AppState>,
        is_refreshing: bool,
        has_update_badge: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let st_settings = state_for_actions.clone();
        let st_dashboard = state_for_actions.clone();
        let on_refresh = cx.listener(|this, _, _, cx| {
            this.dispatch(PlatformEvent::RefreshNow, cx);
        });
        let on_quit = cx.listener(|this, _, _, cx| {
            this.dispatch(PlatformEvent::QuitApp, cx);
        });

        div()
            .flex_shrink_0()
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .id("footer-settings")
                    .px(px(7.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(Palette::hover_surface()))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        let st = st_settings.clone();
                        if has_update_badge {
                            st.update(cx, |s, cx| {
                                s.settings_tab = SettingsTab::General;
                                s.update_notes_visible = true;
                                cx.notify();
                            });
                        }
                        dismiss_current_panel_window(&st, window, cx);
                        cx.defer(move |cx| {
                            handle_platform_event(&st, PlatformEvent::OpenSettings, cx);
                        });
                    })
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(11.5))
                    .text_color(if has_update_badge {
                        Palette::accent()
                    } else {
                        Palette::secondary()
                    })
                    .child("⚙ 设置…")
                    .when(has_update_badge, |el| {
                        el.child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(Palette::accent()))
                    }),
            )
            .child(
                div()
                    .id("footer-dashboard")
                    .px(px(7.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(Palette::hover_surface()).text_color(Palette::text()))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        let st = st_dashboard.clone();
                        dismiss_current_panel_window(&st, window, cx);
                        cx.defer(move |cx| {
                            open_dashboard_window(&st, None, cx);
                        });
                    })
                    .text_size(px(11.5))
                    .text_color(Palette::secondary())
                    .child("◫ 详情"),
            )
            .child(
                div()
                    .id("footer-refresh")
                    .px(px(7.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(Palette::hover_surface()))
                    .on_mouse_down(MouseButton::Left, on_refresh)
                    .text_size(px(11.5))
                    .text_color(if is_refreshing {
                        Palette::accent()
                    } else {
                        Palette::secondary()
                    })
                    .child(if is_refreshing { "↻ 刷新中" } else { "↻ 立即刷新" }),
            )
            .child(
                div()
                    .id("footer-quit")
                    .px(px(7.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(Palette::hover_surface()).text_color(Palette::critical()))
                    .on_mouse_down(MouseButton::Left, on_quit)
                    .text_size(px(11.5))
                    .text_color(Palette::secondary())
                    .child("⏻ 退出"),
            )
            .into_any_element()
    }
}

pub fn compact_plan_tier_label(raw: &str) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("ultra") {
        "Ultra".to_string()
    } else if lower.contains("max") {
        "Max".to_string()
    } else if lower.contains("pro") {
        "Pro".to_string()
    } else if trimmed.is_empty() {
        "Local".to_string()
    } else {
        trimmed.to_string()
    }
}

fn render_quota_bucket(bucket: &QuotaBucket) -> AnyElement {
    let track_width = 324.0f32;
    let clamped = bucket.used_fraction.clamp(0.0, 1.0) as f32;
    let fill_w = if clamped > 0.0 {
        (track_width * clamped).max(4.0)
    } else {
        0.0
    };
    let bar_color = Palette::quota_level(bucket.level());
    let pct_str = bucket.formatted_percent();
    let reset_str = bucket.reset_caption();

    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(12.5))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(bucket.label.clone()),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bar_color)
                        .child(pct_str),
                ),
        )
        .child(
            div()
                .relative()
                .w(px(track_width))
                .h(px(10.0))
                .flex()
                .items_center()
                .child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded_full()
                        .bg(Palette::track())
                        .child(
                            div()
                                .w(px(fill_w))
                                .h_full()
                                .rounded_full()
                                .bg(bar_color),
                        ),
                )
                .when_some(bucket.safe_line_fraction, |el, safe_frac| {
                    let safe_x = (track_width * safe_frac.clamp(0.0, 1.0) as f32)
                        .clamp(1.0, track_width - 2.0);
                    el.child(
                        div()
                            .absolute()
                            .left(px(safe_x))
                            .top(px(0.5))
                            .w(px(1.5))
                            .h(px(9.0))
                            .rounded_full()
                            .bg(Palette::text()),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(Palette::tertiary())
                .child(reset_str),
        )
        .into_any_element()
}

fn hairline() -> AnyElement {
    div()
        .w_full()
        .h(px(1.0))
        .bg(Palette::divider())
        .into_any_element()
}

fn metric_pair(label: &'static str, value: &str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .child(div().text_color(Palette::tertiary()).child(label))
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Palette::text())
                .child(value.to_string()),
        )
        .into_any_element()
}

fn token_col(label: &'static str, value: &str, dot_color: gpui::Hsla) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(div().w(px(5.5)).h(px(5.5)).rounded_full().bg(dot_color))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(Palette::tertiary())
                        .child(label),
                ),
        )
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .child(value.to_string()),
        )
        .into_any_element()
}

fn adjust_panel_height_on_toggle(window: &Window, w_dip: f32, new_h_dip: f32) {
    #[cfg(target_os = "windows")]
    {
        use platform::windows::theme::monitor_work_area_for_point;
        use platform::windows::window_ext::{
            get_window_dpi, get_window_rect, hwnd_from_raw, set_window_rect_no_activate,
        };
        use raw_window_handle::HasWindowHandle;

        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let Some(hwnd) = hwnd_from_raw(handle.as_raw()) else {
            return;
        };
        let Some(old) = get_window_rect(hwnd) else {
            return;
        };

        let scale = get_window_dpi(hwnd) as f32 / 96.0;
        let w_px = (w_dip * scale).round() as i32;
        let h_px = (new_h_dip * scale).round() as i32;
        let work = monitor_work_area_for_point(old.center_x(), old.center_y());
        let new_top =
            (old.bottom - h_px).clamp(work.top + 8, (work.bottom - h_px - 8).max(work.top));
        set_window_rect_no_activate(hwnd, old.left, new_top, w_px, h_px);
    }

    #[cfg(target_os = "macos")]
    {
        use raw_window_handle::HasWindowHandle;
        if let Ok(handle) = HasWindowHandle::window_handle(window) {
            platform::macos::panel_ext::adjust_panel_height_keep_top(
                handle.as_raw(),
                w_dip,
                new_h_dip,
            );
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = (window, w_dip, new_h_dip);
}
