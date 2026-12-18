use std::time::Duration;

#[cfg(not(target_os = "windows"))]
use gpui::{DispatchPhase, MouseDownEvent, MouseMoveEvent, canvas};
use gpui::{
    AnyElement, Context, Entity, FontWeight, MouseButton, MouseUpEvent, Render, Subscription,
    Window, div, prelude::*, px, transparent_black,
};
use platform::{PanelAnchor, PlatformEvent};
use usage_core::{FloatingWidgetMode, SnapEdge};

use crate::state::{AppState, handle_platform_event};
use crate::theme::{Palette, hex};
use crate::ui::star_icon::{four_point_star, quota_ring_canvas};

pub const BALL_SIZE_DIP: f32 = 56.0;
pub const CAPSULE_HEIGHT_DIP: f32 = 38.0;

pub fn floating_window_size_dip(
    mode: FloatingWidgetMode,
    metrics: &usage_core::TaskbarMetrics,
) -> (f32, f32) {
    match mode {
        FloatingWidgetMode::Ball => (BALL_SIZE_DIP, BALL_SIZE_DIP),
        FloatingWidgetMode::Capsule => (capsule_width_dip_for_metrics(metrics), CAPSULE_HEIGHT_DIP),
    }
}

pub fn capsule_width_dip_for_metrics(metrics: &usage_core::TaskbarMetrics) -> f32 {
    let show_agents = metrics.show_running_agents && metrics.running_agents > 0;
    let mut w = 40.0f32; // outer margin + pill horizontal padding + 14px star
    if show_agents {
        let digits = metrics.running_agents.to_string().len() as f32;
        w += 18.0 + digits * 6.8;
    }
    if !metrics.columns.is_empty() {
        w += 8.0; // gap after star/agent cluster
    }
    for (idx, col) in metrics.columns.iter().enumerate() {
        if idx > 0 {
            w += 14.0; // separator dot + gaps
        }
        let label_w = if col.short_label.is_empty() {
            0.0
        } else {
            col.short_label
                .chars()
                .map(|c| if c.is_ascii() { 7.0 } else { 11.5 })
                .sum::<f32>()
                + 4.0
        };
        let val_w = col.value.chars().count() as f32 * 7.4;
        w += (label_w + val_w).max(24.0);
    }
    let rounded = (w.clamp(46.0, 410.0) / 2.0).ceil() * 2.0;
    rounded
}

#[cfg(not(target_os = "windows"))]
#[derive(Debug, Clone, Copy)]
struct DragSession {
    start_cursor_px: (i32, i32),
    start_win_origin_px: (i32, i32),
    moved: bool,
}

pub struct FloatingWidgetView {
    state: Entity<AppState>,
    hovered: bool,
    tucked: bool,
    #[cfg(target_os = "windows")]
    native_dragging: bool,
    #[cfg(target_os = "windows")]
    drag_notifier: async_channel::Sender<platform::windows::window_ext::FloatingDragNotification>,
    #[cfg(not(target_os = "windows"))]
    drag: Option<DragSession>,
    snap_edge: SnapEdge,
    /// Un-tucked resting top-left physical position.
    resting_origin_px: (i32, i32),
    last_applied_size_dip: (f32, f32),
    tuck_generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl FloatingWidgetView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (initial_prefs, initial_metrics) = {
            let s = state.read(cx);
            (s.prefs.clone(), s.snapshot.taskbar_metrics_with_prefs(&s.prefs))
        };
        let mode = initial_prefs.floating_mode;
        let (w_dip, h_dip) = floating_window_size_dip(mode, &initial_metrics);

        let (resting_origin_px, snap_edge) = init_floating_window_platform(
            window,
            w_dip,
            h_dip,
            initial_prefs.floating_origin_px,
            initial_prefs.floating_snap_edge,
        );

        #[cfg(target_os = "windows")]
        let drag_notifier = {
            let (drag_tx, drag_rx) = async_channel::unbounded();
            attach_windows_drag_notifier(window, drag_tx.clone());
            let window_handle = window.window_handle();
            cx.spawn(async move |this, cx| {
                while let Ok(ev) = drag_rx.recv().await {
                    let _ = cx.update_window(window_handle, |_, window, cx| {
                        let _ = this.update(cx, |view, cx| {
                            view.handle_native_drag_notification(ev, window, cx);
                        });
                    });
                }
            })
            .detach();
            drag_tx
        };

        let state_sub = cx.observe(&state, |this, state, cx| {
            let auto_hide = state.read(cx).prefs.floating_auto_hide_on_edge;
            if !auto_hide && this.tucked {
                this.tucked = false;
            }
            cx.notify();
        });

        let state_for_close = state.clone();
        window.on_window_should_close(cx, move |window, cx| {
            let handle = window.window_handle();
            state_for_close.update(cx, |s, cx| {
                s.mark_floating_closed(handle, cx);
            });
            true
        });

        Self {
            state,
            hovered: false,
            tucked: false,
            #[cfg(target_os = "windows")]
            native_dragging: false,
            #[cfg(target_os = "windows")]
            drag_notifier,
            #[cfg(not(target_os = "windows"))]
            drag: None,
            snap_edge,
            resting_origin_px,
            last_applied_size_dip: (w_dip, h_dip),
            tuck_generation: 0,
            _subscriptions: vec![state_sub],
        }
    }

    fn is_dragging(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.native_dragging
        }
        #[cfg(not(target_os = "windows"))]
        {
            self.drag.is_some()
        }
    }

    /// Re-applies borderless transparent Win32 styling *after* GPUI finishes `Window::new`
    /// and its own `set_background_appearance(Transparent)` call.
    pub fn apply_post_open_window_style(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (prefs, metrics) = {
            let s = self.state.read(cx);
            (s.prefs.clone(), s.snapshot.taskbar_metrics_with_prefs(&s.prefs))
        };
        let (w_dip, h_dip) = floating_window_size_dip(prefs.floating_mode, &metrics);
        let (origin, edge) = init_floating_window_platform(
            window,
            w_dip,
            h_dip,
            prefs.floating_origin_px.or(Some(self.resting_origin_px)),
            prefs.floating_snap_edge,
        );
        #[cfg(target_os = "windows")]
        attach_windows_drag_notifier(window, self.drag_notifier.clone());
        self.resting_origin_px = origin;
        self.snap_edge = edge;
        self.last_applied_size_dip = (w_dip, h_dip);
    }

    #[cfg(target_os = "windows")]
    fn handle_native_drag_notification(
        &mut self,
        event: platform::windows::window_ext::FloatingDragNotification,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use platform::windows::window_ext::{
            FloatingDragNotification, allow_current_process_foreground, get_window_rect,
            hwnd_from_raw,
        };
        use raw_window_handle::HasWindowHandle;

        match event {
            FloatingDragNotification::DragStarted => {
                self.native_dragging = true;
                self.tuck_generation = self.tuck_generation.wrapping_add(1);
                self.tucked = false;
            }
            FloatingDragNotification::Clicked(mut rect) => {
                self.native_dragging = false;
                if self.tucked {
                    self.apply_tuck_state(false, window);
                    if let Ok(handle) = HasWindowHandle::window_handle(window) {
                        if let Some(hwnd) = hwnd_from_raw(handle.as_raw()) {
                            if let Some(fresh) = get_window_rect(hwnd) {
                                rect = fresh;
                            }
                        }
                    }
                }
                allow_current_process_foreground();
                let anchor = PanelAnchor::FloatingWidget(rect);
                let state = self.state.clone();
                cx.defer(move |cx| {
                    handle_platform_event(&state, PlatformEvent::TogglePanel(anchor), cx);
                });
            }
            FloatingDragNotification::DragFinished {
                origin_px,
                snap_edge,
                cursor_inside,
            } => {
                self.native_dragging = false;
                self.tucked = false;
                self.snap_edge = snap_edge;
                self.resting_origin_px = origin_px;
                self.hovered = cursor_inside;

                self.state.update(cx, |s, _| {
                    s.prefs.floating_origin_px = Some(origin_px);
                    s.prefs.floating_snap_edge = snap_edge;
                    s.persist_preferences();
                });

                if snap_edge != SnapEdge::None && !cursor_inside {
                    self.schedule_edge_tuck(window, cx);
                }
                cx.notify();
            }
        }
    }

    fn apply_tuck_state(&mut self, tucked: bool, window: &Window) {
        self.tucked = tucked;
        #[cfg(target_os = "windows")]
        {
            use platform::geometry::compute_tucked_origin;
            use platform::windows::theme::monitor_work_area_for_point;
            use platform::windows::window_ext::{
                get_window_rect, hwnd_from_raw, move_window_no_activate,
            };
            use raw_window_handle::HasWindowHandle;

            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return;
            };
            let Some(hwnd) = hwnd_from_raw(handle.as_raw()) else {
                return;
            };
            let Some(rect) = get_window_rect(hwnd) else {
                return;
            };
            let w = rect.width();
            let h = rect.height();
            let (rx, ry) = self.resting_origin_px;
            let work = monitor_work_area_for_point(rx + w / 2, ry + h / 2);
            let (tx, ty) =
                compute_tucked_origin((rx, ry), w, h, self.snap_edge, work, tucked);
            move_window_no_activate(hwnd, tx, ty);
        }

        #[cfg(target_os = "macos")]
        {
            use platform::geometry::compute_tucked_origin;
            use platform::macos::panel_ext::{
                get_window_rect, monitor_work_area_for_point, move_window,
            };
            use raw_window_handle::HasWindowHandle;

            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return;
            };
            let Some(rect) = get_window_rect(handle.as_raw()) else {
                return;
            };
            let w = rect.width();
            let h = rect.height();
            let (rx, ry) = self.resting_origin_px;
            let work = monitor_work_area_for_point(rx + w / 2, ry + h / 2);
            let (tx, ty) =
                compute_tucked_origin((rx, ry), w, h, self.snap_edge, work, tucked);
            move_window(handle.as_raw(), tx, ty);
        }

        #[cfg(target_os = "linux")]
        {
            use platform::geometry::compute_tucked_origin;
            use platform::linux::window_ext::{
                get_x11_window_rect, move_x11_window, primary_work_area,
            };
            use raw_window_handle::HasWindowHandle;

            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return;
            };
            let Some(rect) = get_x11_window_rect(handle.as_raw()) else {
                return;
            };
            let w = rect.width();
            let h = rect.height();
            let work = primary_work_area();
            let (tx, ty) = compute_tucked_origin(
                self.resting_origin_px,
                w,
                h,
                self.snap_edge,
                work,
                tucked,
            );
            move_x11_window(handle.as_raw(), tx, ty);
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        let _ = window;
    }

    fn schedule_edge_tuck(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let auto_hide = self.state.read(cx).prefs.floating_auto_hide_on_edge;
        if !auto_hide || self.snap_edge == SnapEdge::None || self.is_dragging() || self.hovered {
            return;
        }
        self.tuck_generation = self.tuck_generation.wrapping_add(1);
        let generation = self.tuck_generation;
        let window_handle = window.window_handle();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(650))
                .await;
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = this.update(cx, |view, cx| {
                    let still_auto = view.state.read(cx).prefs.floating_auto_hide_on_edge;
                    if view.tuck_generation == generation
                        && still_auto
                        && !view.hovered
                        && !view.is_dragging()
                        && view.snap_edge != SnapEdge::None
                    {
                        view.apply_tuck_state(true, window);
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    #[cfg(not(target_os = "windows"))]
    fn on_left_mouse_down(
        &mut self,
        _ev: &MouseDownEvent,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        if self.tucked {
            self.apply_tuck_state(false, window);
        }
        self.tuck_generation = self.tuck_generation.wrapping_add(1);

        #[cfg(target_os = "macos")]
        {
            use platform::macos::panel_ext::{get_cursor_pos, get_window_rect};
            use raw_window_handle::HasWindowHandle;

            if let Ok(handle) = HasWindowHandle::window_handle(window) {
                if let (Some(cursor), Some(rect)) =
                    (get_cursor_pos(), get_window_rect(handle.as_raw()))
                {
                    self.drag = Some(DragSession {
                        start_cursor_px: cursor,
                        start_win_origin_px: (rect.left, rect.top),
                        moved: false,
                    });
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            use platform::linux::window_ext::{get_x11_cursor_pos, get_x11_window_rect};
            use raw_window_handle::HasWindowHandle;

            if let Ok(handle) = HasWindowHandle::window_handle(window) {
                if let (Some(cursor), Some(rect)) =
                    (get_x11_cursor_pos(), get_x11_window_rect(handle.as_raw()))
                {
                    self.drag = Some(DragSession {
                        start_cursor_px: cursor,
                        start_win_origin_px: (rect.left, rect.top),
                        moved: false,
                    });
                } else {
                    // Wayland LayerShell surface: click toggles panel directly.
                    self.drag = Some(DragSession {
                        start_cursor_px: (0, 0),
                        start_win_origin_px: self.resting_origin_px,
                        moved: false,
                    });
                }
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn on_window_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut drag) = self.drag else {
            return;
        };

        // Guard against missed MouseUpEvent (e.g. compositor/WM cancelled pointer grab).
        if ev.pressed_button != Some(MouseButton::Left) {
            self.finish_non_windows_drag(window, cx);
            return;
        }

        #[cfg(target_os = "macos")]
        {
            use platform::macos::panel_ext::{get_cursor_pos, move_window};
            use raw_window_handle::HasWindowHandle;

            if let Some((cx_px, cy_px)) = get_cursor_pos() {
                let dx = cx_px - drag.start_cursor_px.0;
                let dy = cy_px - drag.start_cursor_px.1;
                if !drag.moved && (dx * dx + dy * dy) >= 20 {
                    drag.moved = true;
                }
                if drag.moved {
                    let nx = drag.start_win_origin_px.0 + dx;
                    let ny = drag.start_win_origin_px.1 + dy;
                    if (nx, ny) != self.resting_origin_px {
                        if let Ok(handle) = HasWindowHandle::window_handle(window) {
                            move_window(handle.as_raw(), nx, ny);
                            self.resting_origin_px = (nx, ny);
                        }
                    }
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            use platform::linux::window_ext::{get_x11_cursor_pos, move_x11_window};
            use raw_window_handle::HasWindowHandle;

            if let Ok(handle) = HasWindowHandle::window_handle(window) {
                if platform::linux::window_ext::x11_window_from_raw(handle.as_raw()).is_some() {
                    if let Some((cx_px, cy_px)) = get_x11_cursor_pos() {
                        let dx = cx_px - drag.start_cursor_px.0;
                        let dy = cy_px - drag.start_cursor_px.1;
                        if !drag.moved && (dx * dx + dy * dy) >= 20 {
                            drag.moved = true;
                        }
                        if drag.moved {
                            let nx = drag.start_win_origin_px.0 + dx;
                            let ny = drag.start_win_origin_px.1 + dy;
                            if (nx, ny) != self.resting_origin_px {
                                move_x11_window(handle.as_raw(), nx, ny);
                                self.resting_origin_px = (nx, ny);
                            }
                        }
                    }
                }
            }
        }

        self.drag = Some(drag);
    }

    #[cfg(not(target_os = "windows"))]
    fn finish_non_windows_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };

        #[cfg(target_os = "macos")]
        {
            use platform::geometry::snap_floating_rect_to_work_area;
            use platform::macos::panel_ext::{
                get_window_rect, monitor_work_area_for_point, move_window,
            };
            use raw_window_handle::HasWindowHandle;

            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return;
            };
            let Some(rect) = get_window_rect(handle.as_raw()) else {
                return;
            };

            if !drag.moved {
                let anchor = PanelAnchor::FloatingWidget(rect);
                let state = self.state.clone();
                cx.defer(move |cx| {
                    handle_platform_event(&state, PlatformEvent::TogglePanel(anchor), cx);
                });
                return;
            }

            let work = monitor_work_area_for_point(rect.center_x(), rect.center_y());
            let ((final_x, final_y), edge) = snap_floating_rect_to_work_area(rect, work, 24, 6);

            self.snap_edge = edge;
            self.resting_origin_px = (final_x, final_y);
            move_window(handle.as_raw(), final_x, final_y);

            self.state.update(cx, |s, _| {
                s.prefs.floating_origin_px = Some((final_x, final_y));
                s.prefs.floating_snap_edge = edge;
                s.persist_preferences();
            });

            if edge != SnapEdge::None {
                self.schedule_edge_tuck(window, cx);
            }
        }

        #[cfg(target_os = "linux")]
        {
            use platform::geometry::snap_floating_rect_to_work_area;
            use platform::linux::window_ext::{
                get_x11_window_rect, move_x11_window, primary_work_area,
            };
            use raw_window_handle::HasWindowHandle;

            let Ok(handle) = HasWindowHandle::window_handle(window) else {
                return;
            };

            if let Some(rect) = get_x11_window_rect(handle.as_raw()) {
                if !drag.moved {
                    let anchor = PanelAnchor::FloatingWidget(rect);
                    let state = self.state.clone();
                    cx.defer(move |cx| {
                        handle_platform_event(&state, PlatformEvent::TogglePanel(anchor), cx);
                    });
                    return;
                }
                let work = primary_work_area();
                let ((final_x, final_y), edge) = snap_floating_rect_to_work_area(rect, work, 28, 6);
                self.snap_edge = edge;
                self.resting_origin_px = (final_x, final_y);
                move_x11_window(handle.as_raw(), final_x, final_y);
                self.state.update(cx, |s, _| {
                    s.prefs.floating_origin_px = Some((final_x, final_y));
                    s.prefs.floating_snap_edge = edge;
                    s.persist_preferences();
                });
                if edge != SnapEdge::None {
                    self.schedule_edge_tuck(window, cx);
                }
            } else {
                // Wayland LayerShell surface: left click opens/closes panel.
                let work = primary_work_area();
                let anchor = PanelAnchor::TrayPoint {
                    x: work.right - 200,
                    y: work.top + 16,
                };
                let state = self.state.clone();
                cx.defer(move |cx| {
                    handle_platform_event(&state, PlatformEvent::TogglePanel(anchor), cx);
                });
                return;
            }
        }

        cx.notify();
    }

    fn on_right_mouse_up(
        &mut self,
        _ev: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        #[cfg(target_os = "windows")]
        {
            use platform::windows::window_ext::{get_cursor_pos, get_window_rect, hwnd_from_raw};
            use raw_window_handle::HasWindowHandle;

            let (cx_px, cy_px) = get_cursor_pos().unwrap_or((0, 0));
            let anchor = HasWindowHandle::window_handle(window)
                .ok()
                .and_then(|h| hwnd_from_raw(h.as_raw()))
                .and_then(get_window_rect)
                .map(PanelAnchor::FloatingWidget)
                .unwrap_or(PanelAnchor::TrayPoint { x: cx_px, y: cy_px });

            self.state
                .read(cx)
                .host
                .show_context_menu_at(cx_px, cy_px, anchor);
        }

        #[cfg(target_os = "macos")]
        {
            use platform::macos::panel_ext::{get_cursor_pos, get_window_rect};
            use raw_window_handle::HasWindowHandle;

            let (cx_px, cy_px) = get_cursor_pos().unwrap_or((0, 0));
            let anchor = HasWindowHandle::window_handle(window)
                .ok()
                .and_then(|h| get_window_rect(h.as_raw()))
                .map(PanelAnchor::FloatingWidget)
                .unwrap_or(PanelAnchor::TrayPoint { x: cx_px, y: cy_px });

            self.state
                .read(cx)
                .host
                .show_context_menu_at(cx_px, cy_px, anchor);
        }

        #[cfg(target_os = "linux")]
        {
            let _ = window;
            // Right-click on Linux floating widget toggles compact Ball <-> Capsule mode.
            let next_mode = self.state.read(cx).prefs.floating_mode.toggled();
            let state = self.state.clone();
            cx.defer(move |cx| {
                handle_platform_event(&state, PlatformEvent::SetFloatingMode(next_mode), cx);
            });
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        let _ = (window, cx);
    }
}

impl Render for FloatingWidgetView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        Palette::set_light_mode(false);
        let app_state = self.state.read(cx);
        let metrics = app_state
            .snapshot
            .taskbar_metrics_with_prefs(&app_state.prefs);
        let mode = app_state.prefs.floating_mode;
        let opacity = app_state.prefs.floating_opacity;
        let auto_hide = app_state.prefs.floating_auto_hide_on_edge;

        if !auto_hide && self.tucked {
            self.apply_tuck_state(false, window);
        }

        // Auto-resize capsule smoothly whenever user toggles visible bar columns or running count changes.
        // Defer resizing while an active drag is underway so live worker ticks never hijack the window position.
        let target_size = floating_window_size_dip(mode, &metrics);
        if !self.is_dragging()
            && ((target_size.0 - self.last_applied_size_dip.0).abs() > 1.0
                || (target_size.1 - self.last_applied_size_dip.1).abs() > 1.0)
        {
            self.last_applied_size_dip = target_size;
            let (nw, nh) = target_size;
            let weak_view = cx.entity().downgrade();
            window.defer(cx, move |window, cx| {
                window.resize(gpui::size(px(nw), px(nh)));
                if let Some(new_origin) = reposition_after_mode_switch(window, nw, nh) {
                    let _ = weak_view.update(cx, |view, _| {
                        if !view.tucked {
                            view.resting_origin_px = new_origin;
                        }
                    });
                }
            });
        }

        let bg = if self.hovered {
            Palette::floating_hover_bg(opacity)
        } else {
            Palette::floating_bg(opacity)
        };
        let border = if self.hovered || self.tucked {
            hex(0x4F8CFF, 0.55)
        } else {
            Palette::floating_border()
        };

        let content: AnyElement = match mode {
            FloatingWidgetMode::Ball => self.render_ball(&metrics, bg, border),
            FloatingWidgetMode::Capsule => self.render_capsule(&metrics, bg, border),
        };

        let root = div()
            .id("floating-widget-root")
            .size_full()
            .bg(transparent_black())
            .cursor_pointer()
            .font_family(platform::ui_font_family())
            .text_color(Palette::text())
            .on_hover(cx.listener(|this, &inside: &bool, window, cx| {
                if this.is_dragging() && !inside {
                    return;
                }
                this.hovered = inside;
                if inside {
                    this.tuck_generation = this.tuck_generation.wrapping_add(1);
                    if this.tucked {
                        this.apply_tuck_state(false, window);
                    }
                } else {
                    this.schedule_edge_tuck(window, cx);
                }
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_right_mouse_up))
            .child(content);

        #[cfg(target_os = "windows")]
        {
            root
        }

        #[cfg(not(target_os = "windows"))]
        {
            // Register window-wide capture-phase MouseMove/MouseUp listeners via `window.on_mouse_event`
            // (unlike `div().on_mouse_move/up`, these still fire when a fast drag moves outside the
            // 38px-tall capsule hitbox!).
            let view_for_move = cx.entity().downgrade();
            let view_for_up = cx.entity().downgrade();
            let drag_hook = canvas(
                |_bounds, _window, _cx| (),
                move |_bounds, _, window, _cx| {
                    let move_view = view_for_move.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = move_view.update(cx, |this, cx| {
                                this.on_window_mouse_move(ev, window, cx);
                            });
                        }
                    });
                    let up_view = view_for_up.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                            let _ = up_view.update(cx, |this, cx| {
                                this.finish_non_windows_drag(window, cx);
                            });
                        }
                    });
                },
            )
            .absolute()
            .w(px(0.0))
            .h(px(0.0));

            root.on_mouse_down(MouseButton::Left, cx.listener(Self::on_left_mouse_down))
                .child(drag_hook)
        }
    }
}

impl FloatingWidgetView {
    fn render_ball(
        &self,
        metrics: &usage_core::TaskbarMetrics,
        bg: gpui::Hsla,
        border: gpui::Hsla,
    ) -> AnyElement {
        let (center_val, ring_color) = if let Some(first) = metrics.columns.first() {
            (first.value.clone(), hex(first.dark_hex, 1.0))
        } else {
            (metrics.top_value.clone(), Palette::quota_level(metrics.top_level))
        };

        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .relative()
                    .w(px(50.0))
                    .h(px(50.0))
                    .rounded_full()
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div().absolute().inset_0().child(quota_ring_canvas(
                            50.0,
                            3.0,
                            metrics.primary_fraction as f32,
                            ring_color,
                            Palette::track(),
                        )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap(px(1.0))
                            .child(four_point_star(14.0, Palette::accent()))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .line_height(px(10.0))
                                    .text_color(ring_color)
                                    .child(center_val),
                            ),
                    )
                    .when(metrics.show_running_agents && metrics.running_agents > 0, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(1.0))
                                .right(px(1.0))
                                .w(px(9.0))
                                .h(px(9.0))
                                .rounded_full()
                                .bg(Palette::live_green())
                                .border_2()
                                .border_color(bg),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_capsule(
        &self,
        metrics: &usage_core::TaskbarMetrics,
        bg: gpui::Hsla,
        border: gpui::Hsla,
    ) -> AnyElement {
        let show_agents = metrics.show_running_agents && metrics.running_agents > 0;

        let mut pill = div()
            .size_full()
            .px(px(11.0))
            .rounded_full()
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.5))
                    .flex_shrink_0()
                    .child(four_point_star(14.0, Palette::accent()))
                    .when(show_agents, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded_full()
                                        .bg(hex(0x7AB8FF, 1.0)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(hex(0x8EC0FF, 1.0))
                                        .child(metrics.running_agents.to_string()),
                                ),
                        )
                    }),
            );

        for (idx, col) in metrics.columns.iter().enumerate() {
            if idx > 0 {
                pill = pill.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(Palette::tertiary())
                        .child("·"),
                );
            }
            let val_color = hex(col.dark_hex, 1.0);
            let mut item = div()
                .flex()
                .items_center()
                .gap(px(3.0))
                .flex_shrink_0()
                .text_size(px(11.0));
            if !col.short_label.is_empty() {
                item = item.child(
                    div()
                        .text_color(Palette::tertiary())
                        .child(col.short_label.clone()),
                );
            }
            item = item.child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_color(val_color)
                    .child(col.value.clone()),
            );
            pill = pill.child(item);
        }

        div()
            .size_full()
            .p(px(2.0))
            .child(pill)
            .into_any_element()
    }
}

#[cfg(target_os = "windows")]
fn attach_windows_drag_notifier(
    window: &Window,
    notifier: async_channel::Sender<platform::windows::window_ext::FloatingDragNotification>,
) {
    use platform::windows::window_ext::{hwnd_from_raw, set_floating_drag_notifier};
    use raw_window_handle::HasWindowHandle;

    if let Ok(handle) = HasWindowHandle::window_handle(window) {
        if let Some(hwnd) = hwnd_from_raw(handle.as_raw()) {
            set_floating_drag_notifier(hwnd, notifier);
        }
    }
}

#[cfg(target_os = "windows")]
fn init_floating_window_platform(
    window: &Window,
    w_dip: f32,
    h_dip: f32,
    saved_origin: Option<(i32, i32)>,
    saved_edge: SnapEdge,
) -> ((i32, i32), SnapEdge) {
    use platform::windows::theme::{
        monitor_dpi_for_point, monitor_work_area_for_point, primary_monitor_work_area,
    };
    use platform::windows::window_ext::{
        configure_floating_window, hwnd_from_raw, set_window_rect_no_activate,
        show_window_no_activate,
    };
    use raw_window_handle::HasWindowHandle;

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return ((0, 0), SnapEdge::None);
    };
    let Some(hwnd) = hwnd_from_raw(handle.as_raw()) else {
        return ((0, 0), SnapEdge::None);
    };

    configure_floating_window(hwnd);

    let work = match saved_origin {
        Some((x, y)) => monitor_work_area_for_point(x, y),
        None => primary_monitor_work_area(),
    };
    let dpi = monitor_dpi_for_point(work.center_x(), work.center_y()) as f32;
    let scale = dpi / 96.0;
    let w_px = (w_dip * scale).round() as i32;
    let h_px = (h_dip * scale).round() as i32;

    let (x, y) = match saved_origin {
        Some((sx, sy)) => (
            sx.clamp(work.left, (work.right - w_px).max(work.left)),
            sy.clamp(work.top, (work.bottom - h_px).max(work.top)),
        ),
        None => {
            // Default position: right side of primary monitor, comfortably above bottom panel zone.
            let default_x = (work.right - w_px - (24.0 * scale).round() as i32).max(work.left);
            let default_y = (work.top + (work.height() as f32 * 0.28).round() as i32)
                .clamp(work.top + 24, (work.bottom - h_px - 24).max(work.top));
            (default_x, default_y)
        }
    };

    set_window_rect_no_activate(hwnd, x, y, w_px, h_px);
    show_window_no_activate(hwnd);

    let edge = if saved_origin.is_some() {
        saved_edge
    } else {
        SnapEdge::None
    };
    ((x, y), edge)
}

#[cfg(target_os = "macos")]
fn init_floating_window_platform(
    window: &Window,
    w_dip: f32,
    h_dip: f32,
    saved_origin: Option<(i32, i32)>,
    saved_edge: SnapEdge,
) -> ((i32, i32), SnapEdge) {
    use platform::macos::panel_ext::{
        configure_floating_window, monitor_work_area_for_point, primary_work_area, set_window_rect,
    };
    use raw_window_handle::HasWindowHandle;

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return ((0, 0), SnapEdge::None);
    };
    configure_floating_window(handle.as_raw());

    let work = match saved_origin {
        Some((x, y)) => monitor_work_area_for_point(x, y),
        None => primary_work_area(),
    };
    let w_i = w_dip.round() as i32;
    let h_i = h_dip.round() as i32;
    let (x, y) = match saved_origin {
        Some((sx, sy)) => (
            sx.clamp(work.left, (work.right - w_i).max(work.left)),
            sy.clamp(work.top, (work.bottom - h_i).max(work.top)),
        ),
        None => (
            (work.right - w_i - 20).max(work.left),
            (work.top + (work.height() as f32 * 0.24).round() as i32)
                .clamp(work.top + 16, (work.bottom - h_i - 16).max(work.top)),
        ),
    };
    set_window_rect(handle.as_raw(), x, y, w_dip, h_dip);
    let edge = if saved_origin.is_some() {
        saved_edge
    } else {
        SnapEdge::None
    };
    ((x, y), edge)
}

#[cfg(target_os = "linux")]
fn init_floating_window_platform(
    window: &Window,
    w_dip: f32,
    h_dip: f32,
    saved_origin: Option<(i32, i32)>,
    saved_edge: SnapEdge,
) -> ((i32, i32), SnapEdge) {
    use platform::linux::window_ext::{
        configure_x11_floating_window, primary_work_area, set_x11_window_rect, x11_window_from_raw,
    };
    use raw_window_handle::HasWindowHandle;

    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return (saved_origin.unwrap_or((120, 120)), saved_edge);
    };
    if x11_window_from_raw(handle.as_raw()).is_none() {
        // Wayland LayerShell manages anchor/margin natively.
        return (saved_origin.unwrap_or((120, 120)), saved_edge);
    }

    configure_x11_floating_window(handle.as_raw());
    let work = primary_work_area();
    let w_i = w_dip.round() as i32;
    let h_i = h_dip.round() as i32;
    let (x, y) = match saved_origin {
        Some((sx, sy)) => (
            sx.clamp(work.left, (work.right - w_i).max(work.left)),
            sy.clamp(work.top, (work.bottom - h_i).max(work.top)),
        ),
        None => (
            (work.right - w_i - 20).max(work.left),
            (work.top + (work.height() as f32 * 0.24).round() as i32)
                .clamp(work.top + 16, (work.bottom - h_i - 16).max(work.top)),
        ),
    };
    set_x11_window_rect(handle.as_raw(), x, y, w_i, h_i);
    let edge = if saved_origin.is_some() {
        saved_edge
    } else {
        SnapEdge::None
    };
    ((x, y), edge)
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn init_floating_window_platform(
    _window: &Window,
    _w_dip: f32,
    _h_dip: f32,
    saved_origin: Option<(i32, i32)>,
    saved_edge: SnapEdge,
) -> ((i32, i32), SnapEdge) {
    (saved_origin.unwrap_or((120, 120)), saved_edge)
}

pub fn reposition_after_mode_switch(
    window: &Window,
    new_w_dip: f32,
    new_h_dip: f32,
) -> Option<(i32, i32)> {
    #[cfg(target_os = "windows")]
    {
        use platform::windows::theme::monitor_work_area_for_point;
        use platform::windows::window_ext::{
            get_window_dpi, get_window_rect, hwnd_from_raw, set_window_rect_no_activate,
        };
        use raw_window_handle::HasWindowHandle;

        let handle = HasWindowHandle::window_handle(window).ok()?;
        let hwnd = hwnd_from_raw(handle.as_raw())?;
        let old = get_window_rect(hwnd)?;

        let scale = get_window_dpi(hwnd) as f32 / 96.0;
        let new_w = (new_w_dip * scale).round() as i32;
        let new_h = (new_h_dip * scale).round() as i32;
        let work = monitor_work_area_for_point(old.center_x(), old.center_y());

        let raw_x = if old.center_x() >= work.center_x() {
            old.right - new_w
        } else {
            old.left
        };
        let raw_y = old.center_y() - new_h / 2;

        let clamped_x = raw_x.clamp(work.left, (work.right - new_w).max(work.left));
        let clamped_y = raw_y.clamp(work.top, (work.bottom - new_h).max(work.top));
        set_window_rect_no_activate(hwnd, clamped_x, clamped_y, new_w, new_h);
        Some((clamped_x, clamped_y))
    }

    #[cfg(target_os = "macos")]
    {
        use platform::macos::panel_ext::{
            get_window_rect, monitor_work_area_for_point, set_window_rect,
        };
        use raw_window_handle::HasWindowHandle;

        let handle = HasWindowHandle::window_handle(window).ok()?;
        let old = get_window_rect(handle.as_raw())?;
        let new_w = new_w_dip.round() as i32;
        let new_h = new_h_dip.round() as i32;
        let work = monitor_work_area_for_point(old.center_x(), old.center_y());
        let raw_x = if old.center_x() >= work.center_x() {
            old.right - new_w
        } else {
            old.left
        };
        let raw_y = old.center_y() - new_h / 2;
        let clamped_x = raw_x.clamp(work.left, (work.right - new_w).max(work.left));
        let clamped_y = raw_y.clamp(work.top, (work.bottom - new_h).max(work.top));
        set_window_rect(handle.as_raw(), clamped_x, clamped_y, new_w_dip, new_h_dip);
        Some((clamped_x, clamped_y))
    }

    #[cfg(target_os = "linux")]
    {
        use platform::linux::window_ext::{
            get_x11_window_rect, primary_work_area, set_x11_window_rect,
        };
        use raw_window_handle::HasWindowHandle;

        let handle = HasWindowHandle::window_handle(window).ok()?;
        let old = get_x11_window_rect(handle.as_raw())?;
        let new_w = new_w_dip.round() as i32;
        let new_h = new_h_dip.round() as i32;
        let work = primary_work_area();
        let raw_x = if old.center_x() >= work.center_x() {
            old.right - new_w
        } else {
            old.left
        };
        let raw_y = old.center_y() - new_h / 2;
        let clamped_x = raw_x.clamp(work.left, (work.right - new_w).max(work.left));
        let clamped_y = raw_y.clamp(work.top, (work.bottom - new_h).max(work.top));
        set_x11_window_rect(handle.as_raw(), clamped_x, clamped_y, new_w, new_h);
        Some((clamped_x, clamped_y))
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (window, new_w_dip, new_h_dip);
        None
    }
}
