use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Render,
    SharedString, Subscription, Window, div, linear_color_stop, linear_gradient, prelude::*, px,
    rgba,
};
use usage_core::{
    AppUpdateInfo, CURRENT_APP_VERSION, ThemePreference, UpdatePhase,
    extract_localized_release_notes,
};

use crate::state::{AppState, install_available_update};
use crate::theme::{Palette, hex};
use crate::ui::star_icon::four_point_star;

pub const UPDATE_PROMPT_WIDTH_DIP: f32 = 436.0;
pub const UPDATE_PROMPT_HEIGHT_DIP: f32 = 344.0;

pub struct UpdatePromptWindowView {
    state: Entity<AppState>,
    focus_handle: FocusHandle,
    last_titlebar_dark: Option<bool>,
    _subscriptions: Vec<Subscription>,
}

impl UpdatePromptWindowView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dark_mode = !state
            .read(cx)
            .prefs
            .theme
            .resolve_is_light(platform::is_system_light_app_theme());
        apply_update_titlebar_theme(window, dark_mode);

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        let sub = cx.observe(&state, |_, _, cx| {
            cx.notify();
        });

        let state_for_close = state.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let handle = window.window_handle();
            state_for_close.update(cx, |s, cx| {
                s.mark_update_prompt_closed(handle, cx);
            });
            true
        });

        Self {
            state,
            focus_handle,
            last_titlebar_dark: Some(dark_mode),
            _subscriptions: vec![sub],
        }
    }
}

fn apply_update_titlebar_theme(window: &Window, dark_mode: bool) {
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

fn dismiss_prompt_window(state_entity: &Entity<AppState>, window: &mut Window, cx: &mut gpui::App) {
    let handle = window.window_handle();
    state_entity.update(cx, |s, cx| {
        s.mark_update_prompt_closed(handle, cx);
    });
    window.remove_window();
}

impl Render for UpdatePromptWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.state.read(cx);
        let is_light = match app.prefs.theme {
            ThemePreference::Light => true,
            ThemePreference::Dark => false,
            ThemePreference::System => platform::is_system_light_app_theme(),
        };
        let dark_mode = !is_light;
        if self.last_titlebar_dark != Some(dark_mode) {
            self.last_titlebar_dark = Some(dark_mode);
            apply_update_titlebar_theme(window, dark_mode);
        }
        Palette::set_light_mode(is_light);

        let update_info = app.available_update.clone();
        let update_phase = app.update_phase.clone();
        let status_text = app.update_status_text.clone();
        let is_dismissed = app.is_update_dismissed();

        let state_for_esc = self.state.clone();
        let body: AnyElement = if let Some(info) = update_info {
            self.render_update_content(&info, &update_phase, status_text.as_deref(), is_dismissed)
        } else {
            self.render_empty_state()
        };

        div()
            .id("update-prompt-root")
            .track_focus(&self.focus_handle)
            .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    dismiss_prompt_window(&state_for_esc, window, cx);
                }
            })
            .size_full()
            .bg(Palette::settings_bg())
            .text_color(Palette::text())
            .font_family(platform::ui_font_family())
            .flex()
            .flex_col()
            .child(body)
    }
}

impl UpdatePromptWindowView {
    fn render_update_content(
        &self,
        info: &AppUpdateInfo,
        phase: &UpdatePhase,
        status_text: Option<&str>,
        is_dismissed: bool,
    ) -> AnyElement {
        let busy = phase.is_busy();
        let download_frac = phase.download_fraction();
        let failed_msg = match phase {
            UpdatePhase::Failed(err) => Some(err.as_str()),
            _ => None,
        };
        let can_auto_install =
            info.install_kind.supports_in_place_install() && info.download_url.is_some();

        let bullets = extract_localized_release_notes(&info.release_notes, true);
        let version_badge_bg = linear_gradient(
            135.0,
            linear_color_stop(hex(0x3B82F6, 1.0), 0.0),
            linear_color_stop(hex(0x6366F1, 1.0), 1.0),
        );

        let st_open_notes = self.state.clone();
        let st_skip = self.state.clone();
        let st_later = self.state.clone();
        let st_install = self.state.clone();

        let install_btn_label: SharedString = if busy {
            match phase {
                UpdatePhase::Installing { .. } => "正在安装…".into(),
                _ => "下载更新中…".into(),
            }
        } else if failed_msg.is_some() {
            if can_auto_install {
                "重试更新".into()
            } else {
                "打开发布页".into()
            }
        } else if can_auto_install {
            format!("立即更新到 v{}", info.version).into()
        } else {
            format!("前往下载 v{}", info.version).into()
        };

        let mut notes_list = div()
            .id("update-prompt-notes-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(11.0))
            .rounded(px(9.0))
            .bg(Palette::card_bg())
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
                    .pb(px(3.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Palette::text())
                            .child(format!("v{} 更新内容", info.version)),
                    )
                    .child(
                        div()
                            .id("update-prompt-release-link")
                            .cursor_pointer()
                            .text_size(px(10.5))
                            .text_color(Palette::accent())
                            .hover(|s| s.text_color(Palette::accent_pill_text()))
                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                st_open_notes.read(cx).open_update_release_page();
                            })
                            .child("查看完整发布页 ↗"),
                    ),
            );

        if bullets.is_empty() {
            notes_list = notes_list.child(
                div()
                    .text_size(px(11.0))
                    .text_color(Palette::secondary())
                    .child("包含功能优化与稳定性修复，建议尽快升级体验最新版本。"),
            );
        } else {
            for line in bullets.iter().take(12) {
                notes_list = notes_list.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(6.0))
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(Palette::secondary())
                        .child(
                            div()
                                .mt(px(5.5))
                                .w(px(4.0))
                                .h(px(4.0))
                                .rounded_full()
                                .flex_shrink_0()
                                .bg(Palette::accent()),
                        )
                        .child(div().flex_1().child(line.clone())),
                );
            }
        }

        let mut container = div()
            .size_full()
            .p(px(18.0))
            .flex()
            .flex_col()
            .gap(px(12.0))
            // Header
            .child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .w(px(36.0))
                                    .h(px(36.0))
                                    .rounded(px(10.0))
                                    .bg(Palette::accent_pill_bg())
                                    .border_1()
                                    .border_color(Palette::accent_pill_border())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(four_point_star(18.0, Palette::accent())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(Palette::text())
                                            .child(format!("发现新版本 v{}", info.version)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .text_color(Palette::secondary())
                                            .child(if can_auto_install {
                                                "支持 SHA-256 严格校验并自动安装重启"
                                            } else {
                                                "点击更新将打开 GitHub Releases 下载页面"
                                            }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(8.5))
                            .h(px(22.0))
                            .rounded_full()
                            .bg(version_badge_bg)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgba(0xFFFFFFFF))
                            .child(format!("v{CURRENT_APP_VERSION} → v{}", info.version)),
                    ),
            )
            // Release notes body
            .child(notes_list);

        // Live progress bar or status feedback
        if let Some(frac) = download_frac {
            let pct = (frac * 100.0).round() as i32;
            let bar_w = (352.0 * frac.clamp(0.0, 1.0)).max(4.0);
            let progress_label = status_text
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("正在下载 v{} ({pct}%)", info.version));
            container = container.child(
                div()
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.0))
                            .child(div().text_color(Palette::secondary()).child(progress_label))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(Palette::accent())
                                    .child(format!("{pct}%")),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(6.0))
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
                    ),
            );
        } else if let Some(err) = failed_msg {
            container = container.child(
                div()
                    .flex_shrink_0()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(hex(0xE5584F, 0.14))
                    .border_1()
                    .border_color(hex(0xE5584F, 0.38))
                    .text_size(px(11.0))
                    .text_color(Palette::critical())
                    .child(format!("更新失败：{err}")),
            );
        } else if matches!(phase, UpdatePhase::Installing { .. }) {
            container = container.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(Palette::accent())
                    .child(
                        status_text
                            .map(ToString::to_string)
                            .unwrap_or_else(|| format!("SHA-256 校验通过，正在安装 v{} 并重启…", info.version)),
                    ),
            );
        }

        // Bottom actions: [跳过此版本]         [稍后提醒] [立即更新]
        container
            .child(
                div()
                    .flex_shrink_0()
                    .pt(px(2.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .when(!is_dismissed && !busy, |el| {
                                el.child(
                                    div()
                                        .id("btn-prompt-skip-version")
                                        .px(px(10.0))
                                        .py(px(6.0))
                                        .rounded(px(7.0))
                                        .bg(Palette::control_surface())
                                        .border_1()
                                        .border_color(Palette::card_border())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(Palette::control_selected()))
                                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                            st_skip.update(cx, |s, cx| s.dismiss_available_update(cx));
                                            dismiss_prompt_window(&st_skip, window, cx);
                                        })
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(Palette::secondary())
                                        .child("跳过此版本"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .when(!busy, |el| {
                                el.child(
                                    div()
                                        .id("btn-prompt-later")
                                        .px(px(11.0))
                                        .py(px(6.0))
                                        .rounded(px(7.0))
                                        .bg(Palette::control_surface())
                                        .border_1()
                                        .border_color(Palette::card_border())
                                        .cursor_pointer()
                                        .hover(|s| s.bg(Palette::control_selected()))
                                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                            dismiss_prompt_window(&st_later, window, cx);
                                        })
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(Palette::text())
                                        .child("稍后提醒"),
                                )
                            })
                            .child(
                                div()
                                    .id("btn-prompt-install")
                                    .px(px(14.0))
                                    .py(px(6.0))
                                    .rounded(px(7.0))
                                    .bg(if busy {
                                        Palette::accent_pill_bg()
                                    } else {
                                        Palette::accent()
                                    })
                                    .border_1()
                                    .border_color(if busy {
                                        Palette::accent_pill_border()
                                    } else {
                                        Palette::accent()
                                    })
                                    .when(!busy, |el| {
                                        el.cursor_pointer()
                                            .hover(|s| s.bg(hex(0x3B78F0, 1.0)))
                                            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                install_available_update(&st_install, cx);
                                            })
                                    })
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if busy {
                                        Palette::accent_pill_text()
                                    } else {
                                        rgba(0xFFFFFFFF).into()
                                    })
                                    .child(install_btn_label),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_empty_state(&self) -> AnyElement {
        let st_close = self.state.clone();
        div()
            .size_full()
            .p(px(20.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.0))
            .child(four_point_star(22.0, Palette::accent()))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("当前已是最新版本 (v{CURRENT_APP_VERSION})")),
            )
            .child(
                div()
                    .id("btn-prompt-close-empty")
                    .px(px(14.0))
                    .py(px(6.0))
                    .rounded(px(7.0))
                    .bg(Palette::control_surface())
                    .cursor_pointer()
                    .hover(|s| s.bg(Palette::control_selected()))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        dismiss_prompt_window(&st_close, window, cx);
                    })
                    .text_size(px(11.5))
                    .child("关闭"),
            )
            .into_any_element()
    }
}
