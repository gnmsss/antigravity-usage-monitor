use gpui::{
    AnyElement, Context, Entity, FontWeight, MouseButton, Render, SharedString, Subscription,
    Window, div, prelude::*, px, rgba,
};
use usage_core::{
    AppPreferences, AppUpdateInfo, BridgeStatus, CURRENT_APP_VERSION, CurrencyCode,
    ExternalSourceStatus, FloatingWidgetMode, SectionDensity, ThemePreference, UpdatePhase,
    extract_localized_release_notes, format_compact_tokens,
};

use crate::state::{
    AppState, check_for_updates, dismiss_update_and_close_prompt, install_available_update,
    reconcile_floating_window_mode, sync_floating_window,
};
use crate::theme::{Palette, hex};
use crate::ui::star_icon::four_point_star;

pub const SETTINGS_WIDTH_DIP: f32 = 548.0;
pub const SETTINGS_HEIGHT_DIP: f32 = 636.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    MenuBar,
    Panel,
    Data,
    General,
}

pub struct SettingsWindowView {
    state: Entity<AppState>,
    last_titlebar_dark: Option<bool>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindowView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dark_mode = !matches!(state.read(cx).prefs.theme, ThemePreference::Light);
        apply_titlebar_theme(window, dark_mode);

        let sub = cx.observe(&state, |_, _, cx| {
            cx.notify();
        });

        let state_for_close = state.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let handle = window.window_handle();
            state_for_close.update(cx, |s, cx| {
                s.mark_settings_closed(handle, cx);
            });
            true
        });

        Self {
            state,
            last_titlebar_dark: Some(dark_mode),
            _subscriptions: vec![sub],
        }
    }
}

fn apply_titlebar_theme(window: &Window, dark_mode: bool) {
    #[cfg(target_os = "windows")]
    {
        use platform::windows::window_ext::{
            hwnd_from_raw, set_immersive_dark_titlebar, set_window_app_icon,
        };
        use raw_window_handle::HasWindowHandle;

        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        let Some(hwnd) = hwnd_from_raw(handle.as_raw()) else {
            return;
        };
        set_immersive_dark_titlebar(hwnd, dark_mode);
        set_window_app_icon(hwnd);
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

impl Render for SettingsWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.state.read(cx);
        let tab = app.settings_tab;
        let prefs = app.prefs.clone();
        let is_light = match prefs.theme {
            ThemePreference::Light => true,
            ThemePreference::Dark => false,
            ThemePreference::System => platform::is_system_light_app_theme(),
        };
        let dark_mode = !is_light;
        if self.last_titlebar_dark != Some(dark_mode) {
            self.last_titlebar_dark = Some(dark_mode);
            apply_titlebar_theme(window, dark_mode);
        }
        Palette::set_light_mode(is_light);
        let snapshot = app.snapshot.clone();
        let bridge_status = app.bridge_status.clone();
        let agy_path = app.agy_binary_path.clone();
        let sync_in_progress = app.sync_in_progress;
        let sync_msg = app.sync_status_message.clone();
        let source_msg = app.source_status_message.clone();
        let ext_sources = app.external_sources.clone();
        let live_procs_count = app.live_processes.len();
        let update_phase = app.update_phase.clone();
        let available_update = app.available_update.clone();
        let update_status_text = app.update_status_text.clone();
        let update_notes_visible = app.update_notes_visible;
        let is_update_dismissed = app.is_update_dismissed();

        let content: AnyElement = match tab {
            SettingsTab::MenuBar => self.render_menubar_tab(&prefs, &snapshot, cx),
            SettingsTab::Panel => self.render_panel_tab(&prefs),
            SettingsTab::Data => self.render_data_tab(
                &prefs,
                &snapshot,
                &bridge_status,
                agy_path.as_deref(),
                sync_in_progress,
                sync_msg.as_deref(),
                &ext_sources,
                source_msg.as_deref(),
                live_procs_count,
            ),
            SettingsTab::General => self.render_general_tab(
                &prefs,
                &snapshot.routing_alerts,
                &update_phase,
                available_update.as_ref(),
                update_status_text.as_deref(),
                update_notes_visible,
                is_update_dismissed,
            ),
        };

        div()
            .id("settings-window-root")
            .size_full()
            .bg(Palette::settings_bg())
            .text_color(Palette::text())
            .font_family(platform::ui_font_family())
            .flex()
            .flex_col()
            .overflow_hidden()
            // Top header + Mac-aligned 4-tab switcher
            .child(
                div()
                    .px(px(20.0))
                    .pt(px(16.0))
                    .pb(px(12.0))
                    .border_b_1()
                    .border_color(Palette::divider())
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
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
                                    .child(four_point_star(16.0, Palette::accent()))
                                    .child(
                                        div()
                                            .text_size(px(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("Antigravity Usage Monitor 设置中心"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(Palette::tertiary())
                                    .child(format!("v{CURRENT_APP_VERSION} · Rust + GPUI")),
                            ),
                    )
                    .child(
                        div()
                            .p(px(3.0))
                            .rounded(px(8.0))
                            .bg(Palette::control_surface())
                            .flex()
                            .items_center()
                            .gap(px(3.0))
                            .child(self.tab_button(
                                if cfg!(target_os = "macos") {
                                    "菜单栏"
                                } else {
                                    "状态栏与悬浮"
                                },
                                SettingsTab::MenuBar,
                                tab,
                            ))
                            .child(self.tab_button("面板布局", SettingsTab::Panel, tab))
                            .child(self.tab_button("数据与同步", SettingsTab::Data, tab))
                            .child(self.tab_button("通用与告警", SettingsTab::General, tab)),
                    ),
            )
            // Scrollable tab content
            .child(
                div()
                    .id("settings-body-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(20.0))
                    .py(px(16.0))
                    .child(content),
            )
    }
}

impl SettingsWindowView {
    fn tab_button(
        &self,
        label: &'static str,
        target: SettingsTab,
        active: SettingsTab,
    ) -> AnyElement {
        let selected = target == active;
        let state = self.state.clone();
        div()
            .id(SharedString::from(format!("settings-tab-{label}")))
            .flex_1()
            .py(px(6.0))
            .rounded(px(6.0))
            .cursor_pointer()
            .bg(if selected {
                Palette::control_selected()
            } else {
                rgba(0x00000000).into()
            })
            .hover(|s| {
                if selected {
                    s
                } else {
                    s.bg(Palette::hover_surface())
                }
            })
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                state.update(cx, |s, cx| s.set_settings_tab(target, cx));
            })
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.5))
            .font_weight(if selected {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .text_color(if selected {
                Palette::text()
            } else {
                Palette::secondary()
            })
            .child(label)
            .into_any_element()
    }

    // MARK: - Tab 1: Status Bar & Floating Widget (1:1 parity with Mac Menu Bar tab)

    fn render_menubar_tab(
        &self,
        prefs: &AppPreferences,
        snapshot: &usage_core::MonitorSnapshot,
        _cx: &mut Context<Self>,
    ) -> AnyElement {
        let metrics = snapshot.taskbar_metrics_with_prefs(prefs);
        let preview = snapshot.bar_preview_values(prefs);

        // Live preview strip showing exact selected columns + running agent dot
        let preview_agent_count = if snapshot.running_agent_count > 0 {
            snapshot.running_agent_count
        } else {
            2
        };

        let mut live_cluster = div()
            .flex()
            .items_center()
            .gap(px(if metrics.columns.len() <= 1 { 6.0 } else { 10.0 }))
            .child(four_point_star(15.0, Palette::accent()));

        if prefs.show_running_agents_in_bar {
            if metrics.columns.len() == 1 {
                live_cluster = live_cluster.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.0))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(hex(0x7AB8FF, 1.0)))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(hex(0x8EC0FF, 1.0))
                                .child(preview_agent_count.to_string()),
                        ),
                );
            } else {
                live_cluster = live_cluster.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(1.5))
                        .child(div().w(px(6.0)).h(px(6.0)).rounded_full().bg(hex(0x7AB8FF, 1.0)))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::BOLD)
                                .line_height(px(11.0))
                                .text_color(hex(0x8EC0FF, 1.0))
                                .child(preview_agent_count.to_string()),
                        ),
                );
            }
        }

        if metrics.columns.len() == 1 {
            let only = &metrics.columns[0];
            let val_hex = if Palette::is_light() {
                only.light_hex
            } else {
                only.dark_hex
            };
            live_cluster = live_cluster.child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(hex(val_hex, 1.0))
                    .child(only.value.clone()),
            );
        } else {
            for col in &metrics.columns {
                let val_hex = if Palette::is_light() {
                    col.light_hex
                } else {
                    col.dark_hex
                };
                live_cluster = live_cluster.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(0.5))
                        .child(
                            div()
                                .text_size(px(7.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_height(px(9.0))
                                .text_color(Palette::secondary())
                                .child(col.top_label.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_height(px(13.0))
                                .text_color(hex(val_hex, 1.0))
                                .child(col.value.clone()),
                        ),
                );
            }
        }

        let preview_bar = div()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(10.0))
            .bg(Palette::sub_surface())
            .border_1()
            .border_color(Palette::card_border())
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(Palette::tertiary())
                    .child(if cfg!(target_os = "macos") {
                        "菜单栏实时预览"
                    } else if cfg!(target_os = "linux") {
                        "顶栏 / 悬浮胶囊实时预览"
                    } else {
                        "任务栏 / 悬浮胶囊实时预览"
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(div().w(px(14.0)).h(px(3.0)).rounded_full().bg(rgba(0xFFFFFF2E)))
                    .child(live_cluster)
                    .child(div().w(px(14.0)).h(px(3.0)).rounded_full().bg(rgba(0xFFFFFF2E)))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Palette::secondary())
                            .child("21:15"),
                    ),
            );

        // 6 interactive toggle pills (1:1 parity with Mac SettingsView)
        let st_run = self.state.clone();
        let st_5h = self.state.clone();
        let st_wk = self.state.clone();
        let st_cache = self.state.clone();
        let st_today = self.state.clone();
        let st_ctx = self.state.clone();

        let pills_strip = div()
            .py(px(6.0))
            .rounded(px(9.0))
            .bg(Palette::sub_surface())
            .border_1()
            .border_color(Palette::card_border())
            .flex()
            .items_center()
            .child(metric_toggle_pill(
                "pill-bar-running",
                "运行",
                &preview.running,
                prefs.show_running_agents_in_bar,
                0x7AB8FF,
                move |cx| {
                    st_run.update(cx, |s, cx| {
                        s.prefs.show_running_agents_in_bar = !s.prefs.show_running_agents_in_bar;
                        s.persist_preferences();
                        s.sync_native_host();
                        cx.notify();
                    });
                },
            ))
            .child(pill_sep())
            .child(metric_toggle_pill(
                "pill-bar-5h",
                "5H",
                &preview.five_hour,
                prefs.show_five_hour_in_bar,
                preview.five_hour_hex,
                move |cx| {
                    st_5h.update(cx, |s, cx| {
                        s.prefs.show_five_hour_in_bar = !s.prefs.show_five_hour_in_bar;
                        s.persist_preferences();
                        s.sync_native_host();
                        cx.notify();
                    });
                },
            ))
            .child(pill_sep())
            .child(metric_toggle_pill(
                "pill-bar-week",
                "WEEK",
                &preview.weekly,
                prefs.show_weekly_in_bar,
                preview.weekly_hex,
                move |cx| {
                    st_wk.update(cx, |s, cx| {
                        s.prefs.show_weekly_in_bar = !s.prefs.show_weekly_in_bar;
                        s.persist_preferences();
                        s.sync_native_host();
                        cx.notify();
                    });
                },
            ))
            .child(pill_sep())
            .child(metric_toggle_pill(
                "pill-bar-cache",
                "CACHE",
                &preview.cache,
                prefs.show_cache_rate_in_bar,
                preview.cache_hex,
                move |cx| {
                    st_cache.update(cx, |s, cx| {
                        s.prefs.show_cache_rate_in_bar = !s.prefs.show_cache_rate_in_bar;
                        s.persist_preferences();
                        s.sync_native_host();
                        cx.notify();
                    });
                },
            ))
            .child(pill_sep())
            .child(metric_toggle_pill(
                "pill-bar-today",
                "TODAY",
                &preview.today,
                prefs.show_today_cost_in_bar,
                if Palette::is_light() { 0x1A1D24 } else { 0xECECEC },
                move |cx| {
                    st_today.update(cx, |s, cx| {
                        s.prefs.show_today_cost_in_bar = !s.prefs.show_today_cost_in_bar;
                        s.persist_preferences();
                        s.sync_native_host();
                        cx.notify();
                    });
                },
            ))
            .child(pill_sep())
            .child(metric_toggle_pill(
                "pill-bar-ctx",
                "CTX",
                &preview.ctx,
                prefs.show_context_in_bar,
                preview.ctx_hex,
                move |cx| {
                    st_ctx.update(cx, |s, cx| {
                        s.prefs.show_context_in_bar = !s.prefs.show_context_in_bar;
                        s.persist_preferences();
                        s.sync_native_host();
                        cx.notify();
                    });
                },
            ));

        let caps = platform::desktop_capabilities();

        // Native entry controls (adapted per OS & display server)
        let st_dock = self.state.clone();
        let st_off_l = self.state.clone();
        let st_off_r = self.state.clone();
        let st_off_0 = self.state.clone();
        let st_float_show = self.state.clone();
        let st_float_hide = self.state.clone();
        let st_mode_ball = self.state.clone();
        let st_mode_cap = self.state.clone();
        let st_hide = self.state.clone();
        let st_op1 = self.state.clone();
        let st_op2 = self.state.clone();
        let st_op3 = self.state.clone();
        let st_op4 = self.state.clone();

        let entry_card_title = if cfg!(target_os = "macos") {
            "macOS 顶部菜单栏"
        } else if cfg!(target_os = "linux") {
            "Linux 顶栏托盘与桌面悬浮层"
        } else {
            "Windows 任务栏嵌入与桌面悬浮层"
        };
        let dock_title = if cfg!(target_os = "macos") {
            "顶部菜单栏实时显示"
        } else if cfg!(target_os = "linux") {
            "顶栏实时文字（X-Ayatana-Label）"
        } else {
            "任务栏嵌入显示"
        };
        let dock_desc = if cfg!(target_os = "macos") {
            "在 macOS 顶部菜单栏原生绘制四芒星、呼吸灯与双行多列指标"
        } else if cfg!(target_os = "linux") {
            "通过 D-Bus StatusNotifierItem 在 GNOME/KDE 顶栏旁显示实时文本（Waybar 可用 --bar-json）"
        } else {
            "免 DLL 注入停靠于通知区域左侧；关闭后仅保留系统托盘图标"
        };
        let float_desc = if caps.floating_uses_layer_shell {
            "控制桌面悬浮胶囊/悬浮球显示或隐藏（Wayland Overlay 层），隐藏后仍可从顶栏打开主面板"
        } else if cfg!(target_os = "macos") {
            "控制桌面悬浮胶囊/悬浮球显示或隐藏（默认关闭，尊重 macOS 菜单栏优先习惯）"
        } else {
            "控制桌面悬浮胶囊/悬浮球显示或隐藏；隐藏后仍可通过任务栏或系统托盘打开主面板"
        };

        let mut entry_card = section_card(entry_card_title).child(setting_row(
            dock_title,
            dock_desc,
            toggle_button("set-dock", prefs.taskbar_dock_enabled, move |cx| {
                st_dock.update(cx, |s, cx| {
                    s.prefs.taskbar_dock_enabled = !s.prefs.taskbar_dock_enabled;
                    s.persist_preferences();
                    s.sync_native_host();
                    cx.notify();
                });
            }),
        ));

        if caps.has_taskbar_offset {
            entry_card = entry_card.child(setting_row(
                "任务栏水平微调偏移",
                "若左侧仍有其他任务栏插件，可微调位置避免遮挡",
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(action_pill(
                        "set-off-l".into(),
                        "← 10px".into(),
                        false,
                        move |cx| {
                            st_off_l.update(cx, |s, cx| {
                                s.prefs.adjust_taskbar_offset(-10);
                                s.persist_preferences();
                                s.sync_native_host();
                                cx.notify();
                            });
                        },
                    ))
                    .child(action_pill(
                        "set-off-0".into(),
                        format!("{}px", prefs.taskbar_offset_px),
                        false,
                        move |cx| {
                            st_off_0.update(cx, |s, cx| {
                                s.prefs.taskbar_offset_px = 0;
                                s.persist_preferences();
                                s.sync_native_host();
                                cx.notify();
                            });
                        },
                    ))
                    .child(action_pill(
                        "set-off-r".into(),
                        "10px →".into(),
                        false,
                        move |cx| {
                            st_off_r.update(cx, |s, cx| {
                                s.prefs.adjust_taskbar_offset(10);
                                s.persist_preferences();
                                s.sync_native_host();
                                cx.notify();
                            });
                        },
                    ))
                    .into_any_element(),
            ));
        }

        if caps.supports_floating_widget {
            entry_card = entry_card.child(setting_row(
                "桌面悬浮层",
                float_desc,
                div()
                    .p(px(2.0))
                    .rounded(px(7.0))
                    .bg(Palette::control_surface())
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(action_pill(
                        "set-float-show".into(),
                        "显示".into(),
                        prefs.floating_widget_enabled,
                        move |cx| {
                            let changed = st_float_show.update(cx, |s, cx| {
                                if s.prefs.floating_widget_enabled {
                                    return false;
                                }
                                s.prefs.floating_widget_enabled = true;
                                s.persist_preferences();
                                s.sync_native_host();
                                cx.notify();
                                true
                            });
                            if changed {
                                sync_floating_window(&st_float_show, true, cx);
                            }
                        },
                    ))
                    .child(action_pill(
                        "set-float-hidden".into(),
                        "隐藏".into(),
                        !prefs.floating_widget_enabled,
                        move |cx| {
                            let changed = st_float_hide.update(cx, |s, cx| {
                                if !s.prefs.floating_widget_enabled {
                                    return false;
                                }
                                s.prefs.floating_widget_enabled = false;
                                s.persist_preferences();
                                s.sync_native_host();
                                cx.notify();
                                true
                            });
                            if changed {
                                sync_floating_window(&st_float_hide, false, cx);
                            }
                        },
                    ))
                    .into_any_element(),
            ));

            if prefs.floating_widget_enabled {
                entry_card = entry_card
                    .child(setting_row(
                        "悬浮层形态",
                        "悬浮胶囊随上方勾选指标自动伸缩；悬浮球仅展示核心环形进度",
                        div()
                            .p(px(2.0))
                            .rounded(px(7.0))
                            .bg(Palette::control_surface())
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .child(action_pill(
                                "set-float-ball".into(),
                                "悬浮球".into(),
                                prefs.floating_mode == FloatingWidgetMode::Ball,
                                move |cx| {
                                    let changed = st_mode_ball.update(cx, |s, cx| {
                                        if s.prefs.floating_mode == FloatingWidgetMode::Ball {
                                            return false;
                                        }
                                        s.prefs.floating_mode = FloatingWidgetMode::Ball;
                                        s.persist_preferences();
                                        s.sync_native_host();
                                        cx.notify();
                                        true
                                    });
                                    if changed {
                                        reconcile_floating_window_mode(
                                            &st_mode_ball,
                                            FloatingWidgetMode::Ball,
                                            cx,
                                        );
                                    }
                                },
                            ))
                            .child(action_pill(
                                "set-float-capsule".into(),
                                "悬浮胶囊".into(),
                                prefs.floating_mode == FloatingWidgetMode::Capsule,
                                move |cx| {
                                    let changed = st_mode_cap.update(cx, |s, cx| {
                                        if s.prefs.floating_mode == FloatingWidgetMode::Capsule {
                                            return false;
                                        }
                                        s.prefs.floating_mode = FloatingWidgetMode::Capsule;
                                        s.persist_preferences();
                                        s.sync_native_host();
                                        cx.notify();
                                        true
                                    });
                                    if changed {
                                        reconcile_floating_window_mode(
                                            &st_mode_cap,
                                            FloatingWidgetMode::Capsule,
                                            cx,
                                        );
                                    }
                                },
                            ))
                            .into_any_element(),
                    ))
                    .child(setting_row(
                        "贴边自动半隐藏",
                        "将悬浮层拖至屏幕边缘停靠后自动缩进边缘，鼠标移入立即滑出",
                        toggle_button(
                            "set-float-hide",
                            prefs.floating_auto_hide_on_edge,
                            move |cx| {
                                st_hide.update(cx, |s, cx| {
                                    s.prefs.floating_auto_hide_on_edge =
                                        !s.prefs.floating_auto_hide_on_edge;
                                    s.persist_preferences();
                                    s.sync_native_host();
                                    cx.notify();
                                });
                            },
                        ),
                    ))
                    .child(setting_row(
                        "悬浮层不透明度",
                        "调整桌面悬浮球 / 悬浮胶囊背景不透明度",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(action_pill(
                                "set-op-75".into(),
                                "75%".into(),
                                (prefs.floating_opacity - 0.75).abs() < 0.04,
                                move |cx| {
                                    st_op1.update(cx, |s, cx| {
                                        s.prefs.floating_opacity = 0.75;
                                        s.persist_preferences();
                                        cx.notify();
                                    });
                                },
                            ))
                            .child(action_pill(
                                "set-op-85".into(),
                                "85%".into(),
                                (prefs.floating_opacity - 0.85).abs() < 0.04,
                                move |cx| {
                                    st_op2.update(cx, |s, cx| {
                                        s.prefs.floating_opacity = 0.85;
                                        s.persist_preferences();
                                        cx.notify();
                                    });
                                },
                            ))
                            .child(action_pill(
                                "set-op-94".into(),
                                "94%".into(),
                                (prefs.floating_opacity - 0.94).abs() < 0.04,
                                move |cx| {
                                    st_op3.update(cx, |s, cx| {
                                        s.prefs.floating_opacity = 0.94;
                                        s.persist_preferences();
                                        cx.notify();
                                    });
                                },
                            ))
                            .child(action_pill(
                                "set-op-100".into(),
                                "100%".into(),
                                (prefs.floating_opacity - 1.0).abs() < 0.04,
                                move |cx| {
                                    st_op4.update(cx, |s, cx| {
                                        s.prefs.floating_opacity = 1.0;
                                        s.persist_preferences();
                                        cx.notify();
                                    });
                                },
                            ))
                            .into_any_element(),
                    ));
            }
        } else if let Some(reason) = caps.floating_unsupported_reason {
            entry_card = entry_card.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(rgba(0x4F8CFF18))
                    .border_1()
                    .border_color(rgba(0x4F8CFF38))
                    .text_size(px(10.5))
                    .text_color(Palette::secondary())
                    .child(reason),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                section_card(if cfg!(target_os = "macos") {
                    "菜单栏显示项"
                } else {
                    "状态栏与悬浮胶囊显示项"
                })
                    .child(preview_bar)
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(Palette::tertiary())
                            .child(if cfg!(target_os = "macos") {
                                "亮起的数值会同步显示在 macOS 顶部菜单栏，点击即可开启或关闭（Agent 呼吸灯空闲时自动隐藏）。"
                            } else {
                                "亮起的数值会同步显示在系统状态栏与桌面悬浮胶囊，点击即可开启或关闭（Agent 呼吸灯空闲时自动隐藏）。"
                            }),
                    )
                    .child(pills_strip),
            )
            .child(entry_card)
            .into_any_element()
    }

    // MARK: - Tab 2: Panel Layout Density (1:1 parity with Mac Panel tab)

    fn render_panel_tab(&self, prefs: &AppPreferences) -> AnyElement {
        let st_proc = self.state.clone();
        let st_quota = self.state.clone();
        let st_speed_toggle = self.state.clone();
        let st_speed_den = self.state.clone();
        let st_spend = self.state.clone();

        let mut card = section_card("主面板区块密度（详细 / 简洁 / 隐藏）")
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(Palette::tertiary())
                    .child("与 macOS 版本保持一致，可自由设置主面板每个信息区块的展示密度或隐藏不需要的模块。"),
            )
            .child(setting_row(
                "活跃会话与进程",
                "详细：默认展开实时进程与会话列表；简洁：折叠单行显示总内存与运行数",
                density_segment("panel-den-proc", prefs.processes_density, move |d, cx| {
                    st_proc.update(cx, |s, cx| {
                        s.prefs.processes_density = d;
                        s.processes_expanded_override = None;
                        s.persist_preferences();
                        cx.notify();
                    });
                }),
            ))
            .child(setting_row(
                "官方配额限额",
                "详细：完整进度条 + 安全配速线 + 重置倒计时；简洁：单行紧凑芯片",
                density_segment("panel-den-quota", prefs.quota_density, move |d, cx| {
                    st_quota.update(cx, |s, cx| {
                        s.prefs.quota_density = d;
                        s.persist_preferences();
                        cx.notify();
                    });
                }),
            ))
            .child(setting_row(
                "显示输出速度区块",
                "展示模型生成速率（tok/s）、首字耗时（TTFT）与上下文占用",
                toggle_button("panel-toggle-speed", prefs.show_output_speed, move |cx| {
                    st_speed_toggle.update(cx, |s, cx| {
                        s.prefs.show_output_speed = !s.prefs.show_output_speed;
                        s.persist_preferences();
                        cx.notify();
                    });
                }),
            ));

        if prefs.show_output_speed {
            card = card.child(setting_row(
                "输出速度密度",
                "详细：含实时波形曲线与当前模型上下文；简洁：紧凑单行摘要",
                density_segment("panel-den-speed", prefs.speed_density, move |d, cx| {
                    st_speed_den.update(cx, |s, cx| {
                        s.prefs.speed_density = d;
                        s.persist_preferences();
                        cx.notify();
                    });
                }),
            ));
        }

        card = card.child(setting_row(
            "本地消耗估算",
            "详细：14 天柱状趋势 + 缓存命中省钱 + 模型构成；简洁：仅显示周期费用与总 Token",
            density_segment("panel-den-spend", prefs.spend_density, move |d, cx| {
                st_spend.update(cx, |s, cx| {
                    s.prefs.spend_density = d;
                    s.persist_preferences();
                    cx.notify();
                });
            }),
        ));

        div().flex().flex_col().gap(px(12.0)).child(card).into_any_element()
    }

    // MARK: - Tab 3: Data, All-Time Summary, Official Sync & External Sources (1:1 parity with Mac Data tab)

    #[allow(clippy::too_many_arguments)]
    fn render_data_tab(
        &self,
        prefs: &AppPreferences,
        snapshot: &usage_core::MonitorSnapshot,
        bridge_status: &BridgeStatus,
        agy_path: Option<&std::path::Path>,
        sync_in_progress: bool,
        sync_msg: Option<&str>,
        ext_sources: &[usage_core::ExternalSourceRecord],
        source_msg: Option<&str>,
        live_procs_count: usize,
    ) -> AnyElement {
        let all = &snapshot.all_time;
        let st_all_cur = self.state.clone();
        let st_sync = self.state.clone();
        let st_autosync = self.state.clone();
        let st_install = self.state.clone();
        let st_uninstall = self.state.clone();
        let st_add = self.state.clone();
        let st_rescan = self.state.clone();

        let has_official = snapshot.quota.is_official_bridge_ready;
        let synced_age = &snapshot.quota.synced_age_label;
        let agy_desc = match agy_path {
            Some(p) => format!("已检测到：{}", p.display()),
            None => "未在本机找到 agy.exe，请先安装并登录 Antigravity CLI".to_string(),
        };

        let (bridge_title, bridge_desc) = match bridge_status {
            BridgeStatus::NotInstalled {
                existing_command: None,
            } => (
                "未安装持久化桥接",
                "安装前将自动备份 ~/.gemini/antigravity-cli/settings.json，卸载时可完整还原。".to_string(),
            ),
            BridgeStatus::NotInstalled {
                existing_command: Some(cmd),
            } => (
                "检测到已有自定义 statusLine 命令",
                format!("一键安装将采用链式兼容模式，透明保留原命令：{cmd}"),
            ),
            BridgeStatus::InstalledDirect => (
                "已安装（直连模式）",
                "agy CLI 运行时将自动通过 --statusline-bridge 写入官方配额快照。".to_string(),
            ),
            BridgeStatus::InstalledChained { original_command } => (
                "已安装（链式兼容模式）",
                format!("已透明保留原 statusLine 命令：{original_command}"),
            ),
        };

        // 1. All-Time Cumulative API-Equivalent Card (matching Mac Settings › Data top card)
        let all_time_card = section_card("累计 API 等效用量（全部历史）")
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("settings-alltime-currency")
                                    .cursor_pointer()
                                    .rounded(px(5.0))
                                    .hover(|s| s.bg(Palette::hover_surface()))
                                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                        st_all_cur.update(cx, |s, cx| {
                                            s.prefs.currency = s.prefs.currency.toggled();
                                            s.persist_preferences();
                                            s.sync_native_host();
                                            cx.notify();
                                        });
                                    })
                                    .text_size(px(23.0))
                                    .font_weight(FontWeight::BOLD)
                                    .child(prefs.format_money(all.estimated_cost_usd)),
                            )
                            .when(all.cache_saved_usd > 0.01, |el| {
                                el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(Palette::live_green())
                                        .child(format!(
                                            "缓存累计省 {}",
                                            prefs.format_money(all.cache_saved_usd)
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(Palette::tertiary())
                            .child(if all.since_label.is_empty() {
                                "点击金额切换币种".to_string()
                            } else {
                                all.since_label.clone()
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(all_time_stat("总 Tokens", &format_compact_tokens(all.total_tokens)))
                    .child(all_time_stat("请求数", &all.request_count.to_string()))
                    .child(all_time_stat("会话数", &all.session_count.to_string()))
                    .child(all_time_stat(
                        "缓存命中",
                        &format!("{:.1}%", all.cache_hit_rate * 100.0),
                    )),
            )
            .child(div().w_full().h(px(1.0)).bg(Palette::divider()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(all_time_stat("新增输入", &format_compact_tokens(all.input_tokens)))
                    .child(all_time_stat("输出", &format_compact_tokens(all.output_tokens)))
                    .child(all_time_stat("缓存读取", &format_compact_tokens(all.cache_read_tokens)))
                    .child(all_time_stat("实时进程", &format!("{live_procs_count} 个"))),
            );

        // 2. Official CLI sync & reversible bridge card
        let official_card = section_card("官方配额同步与 agy CLI 桥接")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("官方快照状态"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(if has_official {
                                        Palette::live_green()
                                    } else {
                                        hex(0xE3A24B, 1.0)
                                    })
                                    .child(if has_official {
                                        format!("已就绪 · {synced_age}")
                                    } else {
                                        "尚未获取官方快照".to_string()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(Palette::tertiary())
                            .truncate()
                            .child(agy_desc),
                    ),
            )
            .child(setting_row(
                "后台静默同步官方配额",
                if cfg!(target_os = "macos") {
                    "使用 openpty + kqueue 看门狗静默调用 agy --settings，退出零残留不改配置"
                } else if cfg!(target_os = "linux") {
                    "使用 openpty + PR_SET_PDEATHSIG 看门狗静默调用 agy --settings，退出零残留不改配置"
                } else {
                    "隐藏原生控制台 + Win32 Job Object 沙箱调用 agy --settings，退出零残留不改配置"
                },
                action_pill(
                    "btn-sync-now".into(),
                    if sync_in_progress {
                        "同步中...".into()
                    } else {
                        "立即同步配额".into()
                    },
                    !sync_in_progress,
                    move |cx| {
                        st_sync.update(cx, |s, cx| s.trigger_official_quota_sync(cx));
                    },
                ),
            ))
            .child(setting_row(
                "自动后台无感同步",
                "官方快照缺失或过期（>30 分钟）时自动静默刷新",
                toggle_button("set-autosync", prefs.auto_sync_official_quota, move |cx| {
                    st_autosync.update(cx, |s, cx| {
                        s.prefs.auto_sync_official_quota = !s.prefs.auto_sync_official_quota;
                        s.persist_preferences();
                        cx.notify();
                    });
                }),
            ))
            .child(setting_row(
                bridge_title,
                bridge_desc,
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(action_pill(
                        "btn-bridge-install".into(),
                        if bridge_status.is_installed() {
                            "重装桥接".into()
                        } else {
                            "一键安装桥接".into()
                        },
                        true,
                        move |cx| {
                            st_install.update(cx, |s, cx| s.install_statusline_bridge(cx));
                        },
                    ))
                    .when(bridge_status.is_installed(), |el| {
                        el.child(action_pill(
                            "btn-bridge-uninstall".into(),
                            "还原原配置".into(),
                            false,
                            move |cx| {
                                st_uninstall.update(cx, |s, cx| s.uninstall_statusline_bridge(cx));
                            },
                        ))
                    })
                    .into_any_element(),
            ))
            .when_some(sync_msg.map(ToString::to_string), |el, msg| {
                el.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(hex(0x4F8CFF, 0.14))
                        .text_size(px(10.5))
                        .text_color(hex(0xB9D6FF, 1.0))
                        .child(msg),
                )
            });

        // 3. External Data Sources card
        let mut ext_card = section_card("外部隔离数据源（只读不改写）")
            .child(setting_row(
                "添加或发现外部目录",
                "支持手动选择第三方 Antigravity 目录或自动探测 T3 Code",
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(action_pill(
                        "btn-add-ext-dir".into(),
                        "+ 添加目录...".into(),
                        true,
                        move |cx| {
                            st_add.update(cx, |s, cx| s.pick_and_add_external_source(cx));
                        },
                    ))
                    .child(action_pill(
                        "btn-rescan-ext".into(),
                        "重新发现".into(),
                        false,
                        move |cx| {
                            st_rescan.update(cx, |s, cx| s.rescan_external_sources(cx));
                        },
                    ))
                    .into_any_element(),
            ))
            .when_some(source_msg.map(ToString::to_string), |el, msg| {
                let is_err = msg.contains("失败");
                el.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(6.0))
                        .bg(if is_err {
                            hex(0xE5584F, 0.16)
                        } else {
                            hex(0x4F8CFF, 0.14)
                        })
                        .text_size(px(10.5))
                        .text_color(if is_err {
                            hex(0xFFB4AF, 1.0)
                        } else {
                            hex(0xB9D6FF, 1.0)
                        })
                        .child(msg),
                )
            });

        if ext_sources.is_empty() {
            ext_card = ext_card.child(
                div()
                    .text_size(px(11.0))
                    .text_color(Palette::tertiary())
                    .child("暂未配置外部隔离目录，可点击「+ 添加目录...」选择包含 brain/ 的文件夹"),
            );
        } else {
            for src in ext_sources {
                let is_enabled = src.status == ExternalSourceStatus::Enabled;
                let id_toggle = src.id.clone();
                let id_remove = src.id.clone();
                let st_toggle = self.state.clone();
                let st_remove = self.state.clone();
                let origin_tag = if src.origin == "manual" { "手动" } else { "自动" };
                ext_card = ext_card.child(setting_row(
                    format!("{}  [{}]", src.label, origin_tag),
                    src.root_path.clone(),
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(toggle_button(
                            SharedString::from(format!("ext-toggle-{}", src.id)),
                            is_enabled,
                            move |cx| {
                                let id = id_toggle.clone();
                                st_toggle.update(cx, |s, cx| {
                                    s.toggle_external_source(id, !is_enabled, cx);
                                });
                            },
                        ))
                        .child(action_pill(
                            SharedString::from(format!("ext-remove-{}", src.id)),
                            "移除".into(),
                            false,
                            move |cx| {
                                let id = id_remove.clone();
                                st_remove.update(cx, |s, cx| {
                                    s.remove_external_source(id, cx);
                                });
                            },
                        ))
                        .into_any_element(),
                ));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(all_time_card)
            .child(official_card)
            .child(ext_card)
            .into_any_element()
    }

    // MARK: - Tab 4: General & Alerts (1:1 parity with Mac General tab)

    fn render_general_tab(
        &self,
        prefs: &AppPreferences,
        routing_alerts: &usage_core::RoutingAlertSummary,
        update_phase: &UpdatePhase,
        available_update: Option<&AppUpdateInfo>,
        update_status_text: Option<&str>,
        update_notes_visible: bool,
        is_update_dismissed: bool,
    ) -> AnyElement {
        let st_autostart = self.state.clone();
        let st_currency = self.state.clone();
        let st_bill_dec = self.state.clone();
        let st_bill_inc = self.state.clone();
        let st_bill_rst = self.state.clone();
        let st_usage = self.state.clone();
        let st_routing = self.state.clone();
        let st_billing = self.state.clone();
        let st_test = self.state.clone();
        let st_read_all = self.state.clone();
        let st_upd_check = self.state.clone();
        let st_upd_install = self.state.clone();
        let st_upd_notes = self.state.clone();
        let st_upd_dismiss = self.state.clone();
        let st_upd_open = self.state.clone();
        let st_upd_auto = self.state.clone();

        let billing_label = if prefs.billing_day == 0 {
            "滚动近 30 天".to_string()
        } else {
            format!("每月 {} 日", prefs.billing_day)
        };

        let mut refresh_pills = div().flex().items_center().gap(px(4.0));
        for &(secs, lbl) in &[
            (10u32, "10s"),
            (15, "15s"),
            (30, "30s"),
            (60, "60s"),
            (300, "5m"),
        ] {
            let st_ref = self.state.clone();
            refresh_pills = refresh_pills.child(action_pill(
                SharedString::from(format!("set-refresh-{secs}")),
                lbl.into(),
                prefs.refresh_interval_seconds == secs,
                move |cx| {
                    st_ref.update(cx, |s, cx| {
                        s.prefs.refresh_interval_seconds = secs;
                        s.persist_preferences();
                        cx.notify();
                    });
                },
            ));
        }

        let unread_total =
            routing_alerts.unread_hard_count + routing_alerts.unread_suspected_count;
        let routing_status_desc = if routing_alerts.hard_count > 0 {
            format!(
                "近 7 天发现 {} 条硬异常、{} 条疑似异常（未读 {} 条）",
                routing_alerts.hard_count, routing_alerts.suspected_count, unread_total
            )
        } else if routing_alerts.suspected_count > 0 {
            format!(
                "近 7 天发现 {} 条疑似路由偏差（未读 {} 条）",
                routing_alerts.suspected_count, unread_total
            )
        } else {
            "近 7 天所有会话路由健康，未检测到模型降级或字段冲突".to_string()
        };

        let mut theme_pills = div().flex().items_center().gap(px(4.0));
        for theme_opt in ThemePreference::ALL {
            let st_th = self.state.clone();
            theme_pills = theme_pills.child(action_pill(
                SharedString::from(format!("set-theme-{theme_opt:?}")),
                theme_opt.label_zh().into(),
                prefs.theme == theme_opt,
                move |cx| {
                    st_th.update(cx, |s, cx| {
                        s.prefs.theme = theme_opt;
                        s.persist_preferences();
                        cx.notify();
                    });
                },
            ));
        }

        div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                section_card("基础偏好")
                    .child(setting_row(
                        "详情仪表盘主题",
                        "切换深色 / 浅色 / 跟随操作系统主题（详情看板顶部也可一键切换）",
                        theme_pills.into_any_element(),
                    ))
                    .child(setting_row(
                        "费用显示币种",
                        "切换美元 ($) 与人民币 (¥，按默认汇率 7.2 折算；点击面板金额也可快速切换)",
                        action_pill(
                            "set-currency".into(),
                            match prefs.currency {
                                CurrencyCode::Usd => "USD ($)".into(),
                                CurrencyCode::Cny => "CNY (¥)".into(),
                            },
                            true,
                            move |cx| {
                                st_currency.update(cx, |s, cx| {
                                    s.prefs.currency = s.prefs.currency.toggled();
                                    s.persist_preferences();
                                    s.sync_native_host();
                                    cx.notify();
                                });
                            },
                        ),
                    ))
                    .child(setting_row(
                        "订阅账单日",
                        "按订阅扣费日统计月度消耗，0 表示滚动近 30 天",
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(action_pill("set-bill-dec".into(), "-".into(), false, move |cx| {
                                st_bill_dec.update(cx, |s, cx| {
                                    let next = if s.prefs.billing_day <= 1 {
                                        0
                                    } else {
                                        s.prefs.billing_day - 1
                                    };
                                    s.prefs.set_billing_day(next);
                                    s.persist_preferences();
                                    cx.notify();
                                });
                            }))
                            .child(action_pill(
                                "set-bill-val".into(),
                                billing_label,
                                prefs.billing_day > 0,
                                move |cx| {
                                    st_bill_rst.update(cx, |s, cx| {
                                        s.prefs.set_billing_day(0);
                                        s.persist_preferences();
                                        cx.notify();
                                    });
                                },
                            ))
                            .child(action_pill("set-bill-inc".into(), "+".into(), false, move |cx| {
                                st_bill_inc.update(cx, |s, cx| {
                                    let next = (s.prefs.billing_day + 1).min(31);
                                    s.prefs.set_billing_day(next);
                                    s.persist_preferences();
                                    cx.notify();
                                });
                            }))
                            .into_any_element(),
                    ))
                    .child(setting_row(
                        "本地数据刷新频率",
                        "控制后台自动增量扫描本地日志与实时进程的间隔",
                        refresh_pills.into_any_element(),
                    ))
                    .child(setting_row(
                        "开机自动启动",
                        if cfg!(target_os = "macos") {
                            "通过 macOS 登录项（SMAppService / LaunchAgent）自动启动"
                        } else if cfg!(target_os = "linux") {
                            "写入当前用户 ~/.config/autostart/ 桌面自启动项"
                        } else {
                            "写入当前用户 HKCU\\...\\Run，无需管理员权限"
                        },
                        toggle_button("set-autostart", prefs.launch_at_login, move |cx| {
                            st_autostart.update(cx, |s, cx| {
                                s.prefs.launch_at_login = !s.prefs.launch_at_login;
                                s.persist_preferences();
                                cx.notify();
                            });
                        }),
                    )),
            )
            .child(
                section_card(if cfg!(target_os = "macos") {
                    "macOS 原生通知与告警"
                } else if cfg!(target_os = "linux") {
                    "Linux 原生桌面通知与告警"
                } else {
                    "Windows 原生通知与告警"
                })
                    .child(setting_row(
                        "额度预警通知",
                        "5h / 周额度达到 95% 或超过当前时间安全配速线时提醒",
                        toggle_button("set-alert-usage", prefs.enable_usage_alerts, move |cx| {
                            st_usage.update(cx, |s, cx| {
                                s.prefs.enable_usage_alerts = !s.prefs.enable_usage_alerts;
                                s.persist_preferences();
                                cx.notify();
                            });
                        }),
                    ))
                    .child(setting_row(
                        "订阅到期提醒",
                        "在自定义账单日结束前 3 天与前 1 天推送续费提醒",
                        toggle_button("set-alert-billing", prefs.enable_billing_reminders, move |cx| {
                            st_billing.update(cx, |s, cx| {
                                s.prefs.enable_billing_reminders = !s.prefs.enable_billing_reminders;
                                s.persist_preferences();
                                cx.notify();
                            });
                        }),
                    ))
                    .child(setting_row(
                        "模型路由硬异常通知",
                        "检测到模型字段冲突、推理思考归零或临时降级时发送提醒",
                        toggle_button("set-alert-routing", prefs.enable_routing_alerts, move |cx| {
                            st_routing.update(cx, |s, cx| {
                                s.prefs.enable_routing_alerts = !s.prefs.enable_routing_alerts;
                                s.persist_preferences();
                                cx.notify();
                            });
                        }),
                    ))
                    .child(setting_row(
                        if routing_alerts.hard_count > 0 {
                            "当前存在路由异常"
                        } else {
                            "路由检测与通知通道"
                        },
                        routing_status_desc,
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(unread_total > 0, |el| {
                                el.child(action_pill(
                                    "btn-mark-routing-read".into(),
                                    format!("全部标为已读 ({unread_total})"),
                                    true,
                                    move |cx| {
                                        st_read_all
                                            .update(cx, |s, cx| s.mark_routing_alerts_read(cx));
                                    },
                                ))
                            })
                            .child(action_pill(
                                "btn-test-toast".into(),
                                "测试通知".into(),
                                false,
                                move |cx| {
                                    st_test.read(cx).send_test_notification();
                                },
                            ))
                            .into_any_element(),
                    )),
            )
            .child(self.render_update_card(
                prefs,
                update_phase,
                available_update,
                update_status_text,
                update_notes_visible,
                is_update_dismissed,
                st_upd_check,
                st_upd_install,
                st_upd_notes,
                st_upd_dismiss,
                st_upd_open,
                st_upd_auto,
            ))
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_update_card(
        &self,
        prefs: &AppPreferences,
        phase: &UpdatePhase,
        available: Option<&AppUpdateInfo>,
        status_text: Option<&str>,
        notes_visible: bool,
        is_dismissed: bool,
        st_check: Entity<AppState>,
        st_install: Entity<AppState>,
        st_notes: Entity<AppState>,
        st_dismiss: Entity<AppState>,
        st_open: Entity<AppState>,
        st_auto: Entity<AppState>,
    ) -> AnyElement {
        let busy = phase.is_busy();
        let download_frac = phase.download_fraction();
        let subtitle = status_text.map(ToString::to_string).unwrap_or_else(|| {
            format!("当前版本 v{CURRENT_APP_VERSION} · 支持 SHA-256 严格校验与原地升级重启")
        });

        let controls: AnyElement = if let Some(info) = available {
            if download_frac.is_some() {
                div()
                    .text_size(px(11.0))
                    .text_color(Palette::accent())
                    .child(format!("正在更新到 v{}…", info.version))
                    .into_any_element()
            } else {
                let can_auto_install =
                    info.install_kind.supports_in_place_install() && info.download_url.is_some();
                let install_label = if busy {
                    "更新中…".to_string()
                } else if can_auto_install {
                    format!("立即更新到 v{}", info.version)
                } else {
                    format!("前往下载 v{}", info.version)
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(action_pill(
                        "btn-upd-notes".into(),
                        if notes_visible {
                            "收起说明".into()
                        } else {
                            "更新说明".into()
                        },
                        notes_visible,
                        move |cx| {
                            st_notes.update(cx, |s, cx| s.toggle_update_notes(cx));
                        },
                    ))
                    .when(!is_dismissed && !busy, |el| {
                        el.child(action_pill(
                            "btn-upd-skip".into(),
                            "跳过此版本".into(),
                            false,
                            move |cx| {
                                dismiss_update_and_close_prompt(&st_dismiss, cx);
                            },
                        ))
                    })
                    .child(action_pill(
                        "btn-upd-install".into(),
                        install_label,
                        true,
                        move |cx| {
                            install_available_update(&st_install, cx);
                        },
                    ))
                    .into_any_element()
            }
        } else {
            let check_label = if matches!(phase, UpdatePhase::Checking) {
                "检查中…".to_string()
            } else {
                "检查更新".to_string()
            };
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .child(action_pill(
                    "btn-upd-browser".into(),
                    "发布页".into(),
                    false,
                    move |cx| {
                        st_open.read(cx).open_update_release_page();
                    },
                ))
                .child(action_pill(
                    "btn-upd-check".into(),
                    check_label,
                    false,
                    move |cx| {
                        check_for_updates(&st_check, true, cx);
                    },
                ))
                .into_any_element()
        };

        let mut card = section_card("软件更新").child(setting_row(
            format!("当前版本 v{CURRENT_APP_VERSION}"),
            subtitle,
            controls,
        ));

        if let Some(frac) = download_frac {
            let pct = (frac * 100.0).round() as i32;
            let bar_w = (430.0 * frac.clamp(0.0, 1.0)).max(4.0);
            card = card.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .h(px(5.0))
                            .rounded_full()
                            .bg(Palette::track())
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(px(bar_w))
                                    .h_full()
                                    .rounded_full()
                                    .bg(Palette::accent()),
                            ),
                    )
                    .child(
                        div()
                            .w(px(36.0))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(Palette::accent())
                            .child(format!("{pct}%")),
                    ),
            );
        }

        if notes_visible {
            if let Some(info) = available {
                let st_open_notes = self.state.clone();
                let bullets = extract_localized_release_notes(&info.release_notes, true);
                let mut notes_box = div()
                    .p(px(10.0))
                    .rounded(px(8.0))
                    .bg(Palette::sub_surface())
                    .border_1()
                    .border_color(Palette::card_border())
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
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Palette::text())
                                    .child(format!("版本 v{} 更新说明", info.version)),
                            )
                            .child(action_pill(
                                "btn-upd-open-notes".into(),
                                "在浏览器中打开 ↗".into(),
                                false,
                                move |cx| {
                                    st_open_notes.read(cx).open_update_release_page();
                                },
                            )),
                    );
                for line in bullets {
                    notes_box = notes_box.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(Palette::secondary())
                            .child(format!("• {line}")),
                    );
                }
                card = card.child(notes_box);
            }
        }

        card.child(setting_row(
            "自动检查新版本",
            "每 4 小时自动检查 GitHub Releases 并推送桌面提醒（下载前强制校验 SHA-256）",
            toggle_button("set-auto-update", prefs.auto_check_updates, move |cx| {
                st_auto.update(cx, |s, cx| {
                    s.prefs.auto_check_updates = !s.prefs.auto_check_updates;
                    s.persist_preferences();
                    cx.notify();
                });
            }),
        ))
        .into_any_element()
    }
}

fn metric_toggle_pill(
    id: &'static str,
    label: &'static str,
    sample: &str,
    is_on: bool,
    accent_hex: u32,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .flex_1()
        .py(px(5.0))
        .mx(px(2.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(if is_on {
            Palette::control_surface()
        } else {
            rgba(0x00000000).into()
        })
        .hover(|s| s.bg(Palette::hover_surface()))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            on_click(cx);
        })
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(2.0))
        .child(
            div()
                .text_size(px(8.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if is_on {
                    Palette::secondary()
                } else {
                    Palette::tertiary()
                })
                .child(label),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if is_on {
                    hex(accent_hex, 1.0)
                } else {
                    Palette::tertiary()
                })
                .child(sample.to_string()),
        )
        .into_any_element()
}

fn pill_sep() -> AnyElement {
    div()
        .w(px(1.0))
        .h(px(24.0))
        .bg(Palette::divider())
        .into_any_element()
}

fn density_segment(
    id_prefix: &'static str,
    current: SectionDensity,
    on_select: impl Fn(SectionDensity, &mut gpui::App) + Clone + 'static,
) -> AnyElement {
    let mut row = div()
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(Palette::control_surface())
        .flex()
        .items_center()
        .gap(px(2.0));

    for opt in SectionDensity::ALL {
        let selected = opt == current;
        let cb = on_select.clone();
        row = row.child(
            div()
                .id(SharedString::from(format!("{id_prefix}-{}", opt.label_zh())))
                .px(px(9.0))
                .py(px(3.5))
                .rounded(px(5.0))
                .cursor_pointer()
                .bg(if selected {
                    Palette::control_selected()
                } else {
                    rgba(0x00000000).into()
                })
                .hover(|s| {
                    if selected {
                        s
                    } else {
                        s.bg(Palette::hover_surface())
                    }
                })
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    cb(opt, cx);
                })
                .text_size(px(10.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if selected {
                    Palette::text()
                } else {
                    Palette::secondary()
                })
                .child(opt.label_zh()),
        );
    }

    row.into_any_element()
}

fn all_time_stat(label: &'static str, value: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(1.5))
        .child(
            div()
                .text_size(px(10.0))
                .text_color(Palette::tertiary())
                .child(label),
        )
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Palette::text())
                .child(value.to_string()),
        )
        .into_any_element()
}

fn section_card(title: &'static str) -> gpui::Div {
    div()
        .p(px(14.0))
        .rounded(px(10.0))
        .bg(Palette::card_bg())
        .border_1()
        .border_color(Palette::card_border())
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Palette::text())
                .child(title),
        )
}

fn setting_row(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    control: AnyElement,
) -> AnyElement {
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
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(Palette::text())
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(Palette::tertiary())
                        .truncate()
                        .child(subtitle.into()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
        .into_any_element()
}

fn toggle_button(
    id: impl Into<SharedString>,
    enabled: bool,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> AnyElement {
    action_pill(
        id.into(),
        if enabled { "已开启".to_string() } else { "已关闭".to_string() },
        enabled,
        on_click,
    )
}

fn action_pill(
    id: SharedString,
    label: String,
    active: bool,
    on_click: impl Fn(&mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .px(px(9.0))
        .py(px(4.5))
        .rounded(px(6.0))
        .cursor_pointer()
        .bg(if active {
            Palette::accent_pill_bg()
        } else {
            Palette::control_surface()
        })
        .border_1()
        .border_color(if active {
            Palette::accent_pill_border()
        } else {
            Palette::card_border()
        })
        .hover(|s| s.bg(Palette::control_selected()))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            on_click(cx);
        })
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if active {
            Palette::accent_pill_text()
        } else {
            Palette::secondary()
        })
        .child(label)
        .into_any_element()
}
