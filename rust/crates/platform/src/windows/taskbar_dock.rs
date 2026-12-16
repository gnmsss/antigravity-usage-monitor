use std::ffi::c_void;

use usage_core::TaskbarMetrics;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F,
    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, FindWindowExW, FindWindowW, GWL_STYLE, GetClassNameW, GetParent,
    GetWindowLongPtrW, GetWindowRect, HWND_TOP, IsWindow, IsWindowVisible, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetParent,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WS_CHILD,
    WS_CLIPSIBLINGS, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, w};
use windows_numerics::Vector2;

use crate::ScreenRect;
use crate::windows::theme::is_system_light_taskbar;

pub struct TaskbarDock {
    hwnd: HWND,
    attached_tray: Option<HWND>,
    last_rect_rel: Option<(i32, i32, i32, i32)>,
    last_dpi: u32,
    is_light_taskbar: bool,
    visible: bool,
    hovered: bool,
    d2d_factory: ID2D1Factory,
    _dwrite_factory: IDWriteFactory,
    render_target: ID2D1DCRenderTarget,
    micro_label_fmt: IDWriteTextFormat,
    center_val_fmt: IDWriteTextFormat,
    single_val_fmt: IDWriteTextFormat,
    agent_count_fmt: IDWriteTextFormat,
}

fn measure_bar_column_width_dip(top_label: &str, value: &str) -> f32 {
    let top_w = top_label.chars().count() as f32 * 5.6;
    let val_w = value.chars().count() as f32 * 7.1;
    top_w.max(val_w).max(28.0).ceil()
}

fn compute_dock_width_dip(metrics: &TaskbarMetrics) -> f32 {
    let star_zone = 26.0f32;
    let right_pad = 7.0f32;
    let show_agents = metrics.show_running_agents && metrics.running_agents > 0;

    if metrics.columns.is_empty() && !show_agents {
        return 34.0;
    }

    if metrics.columns.len() == 1 {
        let only = &metrics.columns[0];
        let val_w = (only.value.chars().count() as f32 * 7.8).max(24.0);
        let agent_w = if show_agents {
            let digits = metrics.running_agents.to_string().len() as f32;
            14.0 + digits * 6.8 + 7.0
        } else {
            0.0
        };
        return (star_zone + agent_w + val_w + right_pad).clamp(56.0, 220.0).ceil();
    }

    let mut w = star_zone;
    if show_agents {
        let digits = metrics.running_agents.to_string().len() as f32;
        w += (digits * 7.0).max(14.0) + 8.0;
    }
    let col_gap = 8.0f32;
    for (idx, col) in metrics.columns.iter().enumerate() {
        if idx > 0 {
            w += col_gap;
        }
        w += measure_bar_column_width_dip(&col.top_label, &col.value);
    }
    (w + right_pad).clamp(44.0, 290.0).ceil()
}

impl TaskbarDock {
    pub fn new(hwnd: HWND) -> anyhow::Result<Self> {
        let d2d_factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
            minLevel: Default::default(),
        };
        let render_target = unsafe { d2d_factory.CreateDCRenderTarget(&rt_props)? };
        unsafe {
            render_target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }

        let micro_label_fmt = create_text_format(
            &dwrite_factory,
            7.8,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        let center_val_fmt = create_text_format(
            &dwrite_factory,
            11.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        let single_val_fmt = create_text_format(
            &dwrite_factory,
            12.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        let agent_count_fmt = create_text_format(
            &dwrite_factory,
            10.8,
            DWRITE_FONT_WEIGHT_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;

        Ok(Self {
            hwnd,
            attached_tray: None,
            last_rect_rel: None,
            last_dpi: 96,
            is_light_taskbar: is_system_light_taskbar(),
            visible: false,
            hovered: false,
            d2d_factory,
            _dwrite_factory: dwrite_factory,
            render_target,
            micro_label_fmt,
            center_val_fmt,
            single_val_fmt,
            agent_count_fmt,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn set_hovered(&mut self, hovered: bool) -> bool {
        if self.hovered != hovered {
            self.hovered = hovered;
            true
        } else {
            false
        }
    }

    pub fn refresh_theme(&mut self) -> bool {
        let light = is_system_light_taskbar();
        if light != self.is_light_taskbar {
            self.is_light_taskbar = light;
            true
        } else {
            false
        }
    }

    pub fn force_reattach(&mut self) {
        self.attached_tray = None;
        self.last_rect_rel = None;
    }

    pub fn screen_rect(&self) -> Option<ScreenRect> {
        let mut r = RECT::default();
        unsafe {
            if GetWindowRect(self.hwnd, &mut r).is_ok() {
                Some(ScreenRect::new(r.left, r.top, r.right, r.bottom))
            } else {
                None
            }
        }
    }

    pub fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if self.attached_tray.is_some() {
                let _ = SetParent(self.hwnd, None);
                let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32;
                let new_style = (style & !WS_CHILD.0) | WS_POPUP.0;
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, new_style as isize);
                self.attached_tray = None;
            }
        }
        self.last_rect_rel = None;
        self.visible = false;
    }

    /// Synchronizes docking geometry inside `Shell_TrayWnd` and paints the current frame.
    pub fn sync_and_render(
        &mut self,
        enabled: bool,
        offset_dip: i32,
        metrics: &TaskbarMetrics,
        breath_phase: f32,
    ) {
        if !enabled {
            if self.visible || self.attached_tray.is_some() {
                self.hide();
            }
            return;
        }

        let dock_width_dip = compute_dock_width_dip(metrics);
        let Some(layout) = self.compute_dock_layout(offset_dip, dock_width_dip) else {
            if self.visible {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_HIDE);
                }
                self.visible = false;
            }
            return;
        };

        // Attach to `Shell_TrayWnd` if needed (or after Explorer restart).
        let needs_attach = match self.attached_tray {
            Some(prev) => prev != layout.tray_hwnd || unsafe { !IsWindow(Some(prev)).as_bool() },
            None => true,
        };

        if needs_attach {
            unsafe {
                let _ = SetParent(self.hwnd, Some(layout.tray_hwnd));
                let style = GetWindowLongPtrW(self.hwnd, GWL_STYLE) as u32;
                let new_style = (style & !WS_POPUP.0) | WS_CHILD.0 | WS_CLIPSIBLINGS.0;
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, new_style as isize);
            }
            self.attached_tray = Some(layout.tray_hwnd);
            self.last_rect_rel = None;
        }

        let rect_rel = (layout.x_rel, layout.y_rel, layout.width_px, layout.height_px);
        if self.last_rect_rel != Some(rect_rel) || !self.visible {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOP),
                    layout.x_rel,
                    layout.y_rel,
                    layout.width_px,
                    layout.height_px,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED,
                );
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.last_rect_rel = Some(rect_rel);
            self.visible = true;
        }

        self.last_dpi = layout.dpi;
        self.render_frame(
            layout.width_px,
            layout.height_px,
            layout.dpi,
            metrics,
            breath_phase,
        );
    }

    /// Re-paints pixels in place without changing geometry (fast path for hover / breath pulse).
    pub fn paint_only(&mut self, metrics: &TaskbarMetrics, breath_phase: f32) {
        if !self.visible {
            return;
        }
        if let Some((_, _, w, h)) = self.last_rect_rel {
            self.render_frame(w, h, self.last_dpi, metrics, breath_phase);
        }
    }

    fn compute_dock_layout(&self, offset_dip: i32, dock_width_dip: f32) -> Option<DockLayout> {
        unsafe {
            let tray_hwnd = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
            if tray_hwnd.0.is_null() {
                return None;
            }

            let mut tray_rect = RECT::default();
            GetWindowRect(tray_hwnd, &mut tray_rect).ok()?;
            let tray_w = tray_rect.right - tray_rect.left;
            let tray_h = tray_rect.bottom - tray_rect.top;
            if tray_w < 200 || tray_h < 24 || tray_w < tray_h {
                return None;
            }

            let notify_hwnd =
                FindWindowExW(Some(tray_hwnd), None, w!("TrayNotifyWnd"), PCWSTR::null()).ok()?;
            if notify_hwnd.0.is_null() {
                return None;
            }
            let mut notify_rect = RECT::default();
            GetWindowRect(notify_hwnd, &mut notify_rect).ok()?;

            let rebar_right = FindWindowExW(
                Some(tray_hwnd),
                None,
                w!("ReBarWindow32"),
                PCWSTR::null(),
            )
            .ok()
            .and_then(|rebar| {
                let mut r = RECT::default();
                GetWindowRect(rebar, &mut r).ok().map(|_| r.right)
            })
            .unwrap_or(tray_rect.left + tray_w / 3);

            let dpi = {
                let d = GetDpiForWindow(tray_hwnd);
                if d > 0 { d } else { 96 }
            };
            let scale = dpi as f32 / 96.0;
            let width_px = (dock_width_dip * scale).round() as i32;
            let height_px = tray_h.clamp((36.0 * scale) as i32, (64.0 * scale) as i32);
            let gap_px = (6.0 * scale).round() as i32;
            let offset_px = (offset_dip as f32 * scale).round() as i32;

            // Avoid colliding with sibling third-party taskbar docks (e.g., Argus, TrafficMonitor)
            // sitting between ReBarWindow32 and TrayNotifyWnd.
            let mut probe = SiblingDockProbe {
                tray_hwnd,
                self_hwnd: self.hwnd,
                tray_left: tray_rect.left,
                tray_width: tray_w,
                notify_left: notify_rect.left,
                leftmost_dock_x: notify_rect.left,
            };
            let _ = EnumChildWindows(
                Some(tray_hwnd),
                Some(enum_sibling_dock_proc),
                LPARAM(&mut probe as *mut SiblingDockProbe as isize),
            );

            let anchor_right = probe.leftmost_dock_x - gap_px + offset_px;
            let raw_left = anchor_right - width_px;

            let min_left = (rebar_right + gap_px).min(notify_rect.left - width_px - 2);
            let max_left = notify_rect.left - width_px - 2;
            let clamped_left = if min_left <= max_left {
                raw_left.clamp(min_left, max_left)
            } else {
                raw_left.max(tray_rect.left + 4)
            };

            Some(DockLayout {
                tray_hwnd,
                x_rel: clamped_left - tray_rect.left,
                y_rel: (tray_h - height_px) / 2,
                width_px,
                height_px,
                dpi,
            })
        }
    }

    fn render_frame(
        &self,
        width_px: i32,
        height_px: i32,
        dpi: u32,
        metrics: &TaskbarMetrics,
        breath_phase: f32,
    ) {
        if width_px <= 0 || height_px <= 0 {
            return;
        }

        let scale = dpi as f32 / 96.0;
        let w_dip = width_px as f32 / scale;
        let h_dip = height_px as f32 / scale;

        unsafe {
            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(Some(screen_dc));
            if mem_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                return;
            }

            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width_px,
                    biHeight: -height_px, // top-down 32bpp PARGB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(hbitmap) =
                CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return;
            };

            if bits.is_null() {
                let _ = DeleteObject(hbitmap.into());
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                return;
            }

            // Guarantee zero stale pixels (eliminates ghosting).
            std::ptr::write_bytes(bits as *mut u8, 0, (width_px * height_px * 4) as usize);

            let old_obj = SelectObject(mem_dc, hbitmap.into());
            let bind_rect = RECT {
                left: 0,
                top: 0,
                right: width_px,
                bottom: height_px,
            };

            if self.render_target.BindDC(mem_dc, &bind_rect).is_ok() {
                self.render_target.SetDpi(dpi as f32, dpi as f32);
                self.render_target.BeginDraw();
                self.render_target.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));

                self.draw_contents(w_dip, h_dip, metrics, breath_phase);
                let _ = self.render_target.EndDraw(None, None);
            }

            let size = SIZE {
                cx: width_px,
                cy: height_px,
            };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };

            let _ = UpdateLayeredWindow(
                self.hwnd,
                None,
                None,
                Some(&size),
                Some(mem_dc),
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );

            let _ = SelectObject(mem_dc, old_obj);
            let _ = DeleteObject(hbitmap.into());
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
        }
    }

    fn draw_contents(&self, w: f32, h: f32, metrics: &TaskbarMetrics, breath_phase: f32) {
        let light = self.is_light_taskbar;

        let muted_color = if light {
            rgba(0.14, 0.18, 0.24, 0.66)
        } else {
            rgba(1.0, 1.0, 1.0, 0.56)
        };
        let star_color = if light {
            hex_color(0x2563EB, 1.0)
        } else {
            hex_color(0x4F8CFF, 1.0)
        };

        let pill_rect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 1.0,
                top: 3.0,
                right: (w - 1.0).max(2.0),
                bottom: (h - 3.0).max(4.0),
            },
            radiusX: 6.0,
            radiusY: 6.0,
        };

        // Always paint at least alpha = 1/255 inside the pill so Windows hit-testing
        // catches clicks across the entire widget rather than falling through gaps.
        let bg_color = if self.hovered {
            if light {
                rgba(0.0, 0.0, 0.0, 0.065)
            } else {
                rgba(1.0, 1.0, 1.0, 0.095)
            }
        } else {
            rgba(0.5, 0.5, 0.5, 0.005)
        };

        unsafe {
            if let Ok(bg_brush) = self.render_target.CreateSolidColorBrush(&bg_color, None) {
                self.render_target.FillRoundedRectangle(&pill_rect, &bg_brush);
            }

            if self.hovered {
                let border_color = if light {
                    rgba(0.0, 0.0, 0.0, 0.08)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.11)
                };
                if let Ok(border_brush) =
                    self.render_target.CreateSolidColorBrush(&border_color, None)
                {
                    self.render_target
                        .DrawRoundedRectangle(&pill_rect, &border_brush, 1.0, None);
                }
            }

            let show_agents = metrics.show_running_agents && metrics.running_agents > 0;
            let raw_pulse = (1.0 - breath_phase.cos()) * 0.5;
            let breath = raw_pulse.powf(1.35);

            // Left: crisp 4-pointed Antigravity vector star
            let star_cx = if metrics.columns.is_empty() && !show_agents {
                w * 0.5
            } else {
                14.0
            };
            let star_cy = h * 0.5;
            if let Ok(star_brush) = self.render_target.CreateSolidColorBrush(&star_color, None) {
                if let Ok(geom) = build_four_point_star(&self.d2d_factory, star_cx, star_cy, 7.6) {
                    self.render_target.FillGeometry(&geom, &star_brush, None);
                }
            }

            if metrics.columns.is_empty() && !show_agents {
                return;
            }

            let draw_dot = |dot_x: f32, dot_y: f32| {
                let dot_color = if light {
                    hex_color(0x2563EB, 0.62 + 0.38 * breath)
                } else {
                    hex_color(0x60A5FA, 0.55 + 0.45 * breath)
                };
                let glow_color = if light {
                    hex_color(0x2563EB, 0.16 * breath)
                } else {
                    hex_color(0x4F8CFF, 0.30 * breath)
                };
                if let Ok(glow_brush) = self.render_target.CreateSolidColorBrush(&glow_color, None)
                {
                    let halo = D2D1_ELLIPSE {
                        point: Vector2 { X: dot_x, Y: dot_y },
                        radiusX: 4.3 + 1.4 * breath,
                        radiusY: 4.3 + 1.4 * breath,
                    };
                    self.render_target.FillEllipse(&halo, &glow_brush);
                }
                if let Ok(dot_brush) = self.render_target.CreateSolidColorBrush(&dot_color, None) {
                    let core = D2D1_ELLIPSE {
                        point: Vector2 { X: dot_x, Y: dot_y },
                        radiusX: 2.5,
                        radiusY: 2.5,
                    };
                    self.render_target.FillEllipse(&core, &dot_brush);
                }
            };

            let agent_text_color = if light {
                hex_color(0x1D4ED8, 0.85 + 0.15 * breath)
            } else {
                hex_color(0x8EC0FF, 0.78 + 0.22 * breath)
            };

            let mut x = 26.0f32;

            // Single-metric mode (1:1 parity with Mac single-column MenuBarRenderer):
            // Large centered value, with optional inline breathing dot + count.
            if metrics.columns.len() == 1 {
                let only = &metrics.columns[0];
                if show_agents {
                    draw_dot(x + 4.5, h * 0.5);
                    x += 11.0;
                    let count_text = metrics.running_agents.to_string();
                    let count_w = (count_text.len() as f32 * 7.0).max(10.0);
                    draw_text(
                        &self.render_target,
                        &self.agent_count_fmt,
                        &count_text,
                        D2D_RECT_F {
                            left: x,
                            top: 2.0,
                            right: x + count_w,
                            bottom: h - 2.0,
                        },
                        agent_text_color,
                    );
                    x += count_w + 6.0;
                }
                let val_color = hex_color(
                    if light { only.light_hex } else { only.dark_hex },
                    1.0,
                );
                draw_text(
                    &self.render_target,
                    &self.single_val_fmt,
                    &only.value,
                    D2D_RECT_F {
                        left: x,
                        top: 2.0,
                        right: (w - 5.0).max(x + 16.0),
                        bottom: h - 2.0,
                    },
                    val_color,
                );
                return;
            }

            // Multi-column stacked mode (1:1 parity with Mac MenuBarRenderer):
            // Top micro label (5H / WEEK / CACHE / TODAY / CTX) over crisp tabular value.
            let mid_y = h * 0.5;
            let top_y0 = (mid_y - 14.5).max(3.0);
            let top_y1 = mid_y - 1.5;
            let val_y0 = mid_y - 2.0;
            let val_y1 = (mid_y + 15.0).min(h - 2.0);

            if show_agents {
                let count_text = metrics.running_agents.to_string();
                let col_w = (count_text.len() as f32 * 7.0).max(14.0);
                draw_dot(x + col_w * 0.5, (top_y0 + top_y1) * 0.5 + 0.5);
                draw_text(
                    &self.render_target,
                    &self.agent_count_fmt,
                    &count_text,
                    D2D_RECT_F {
                        left: x,
                        top: val_y0,
                        right: x + col_w,
                        bottom: val_y1,
                    },
                    agent_text_color,
                );
                x += col_w + 8.0;
            }

            let col_gap = 8.0f32;
            for col in &metrics.columns {
                let col_w = measure_bar_column_width_dip(&col.top_label, &col.value);
                let val_color = hex_color(
                    if light { col.light_hex } else { col.dark_hex },
                    1.0,
                );
                draw_text(
                    &self.render_target,
                    &self.micro_label_fmt,
                    &col.top_label,
                    D2D_RECT_F {
                        left: x,
                        top: top_y0,
                        right: x + col_w,
                        bottom: top_y1,
                    },
                    muted_color,
                );
                draw_text(
                    &self.render_target,
                    &self.center_val_fmt,
                    &col.value,
                    D2D_RECT_F {
                        left: x,
                        top: val_y0,
                        right: x + col_w,
                        bottom: val_y1,
                    },
                    val_color,
                );
                x += col_w + col_gap;
            }
        }
    }
}

struct DockLayout {
    tray_hwnd: HWND,
    x_rel: i32,
    y_rel: i32,
    width_px: i32,
    height_px: i32,
    dpi: u32,
}

struct SiblingDockProbe {
    tray_hwnd: HWND,
    self_hwnd: HWND,
    tray_left: i32,
    tray_width: i32,
    notify_left: i32,
    leftmost_dock_x: i32,
}

unsafe extern "system" fn enum_sibling_dock_proc(child: HWND, lparam: LPARAM) -> BOOL {
    let probe = unsafe { &mut *(lparam.0 as *mut SiblingDockProbe) };
    if child == probe.self_hwnd {
        return BOOL(1);
    }

    unsafe {
        if GetParent(child).ok() != Some(probe.tray_hwnd) || !IsWindowVisible(child).as_bool() {
            return BOOL(1);
        }

        let mut cls_buf = [0u16; 128];
        let len = GetClassNameW(child, &mut cls_buf) as usize;
        if len == 0 {
            return BOOL(1);
        }
        let cls = String::from_utf16_lossy(&cls_buf[..len]);
        if is_windows_system_taskbar_class(&cls) {
            return BOOL(1);
        }

        let mut rect = RECT::default();
        if GetWindowRect(child, &mut rect).is_err() {
            return BOOL(1);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 16 || h <= 16 || w > probe.tray_width / 3 {
            return BOOL(1);
        }

        // Only shift left of widgets docked near the right-side notification area.
        if rect.right <= probe.notify_left + 12 && rect.left >= probe.tray_left + probe.tray_width / 2
        {
            probe.leftmost_dock_x = probe.leftmost_dock_x.min(rect.left);
        }
    }

    BOOL(1)
}

fn is_windows_system_taskbar_class(cls: &str) -> bool {
    matches!(
        cls,
        "Windows.UI.Composition.DesktopWindowContentBridge"
            | "Windows.UI.Input.InputSite.WindowClass"
            | "Windows.UI.Core.CoreWindow"
            | "Start"
            | "TrayDummySearchControl"
            | "TrayNotifyWnd"
            | "ReBarWindow32"
            | "MSTaskSwWClass"
            | "MSTaskListWClass"
            | "TrayButton"
            | "ToggleDesktopButton"
            | "InputIndicatorButton"
            | "CiceroUIWndFrame"
    )
}

fn create_text_format(
    factory: &IDWriteFactory,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    align: windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT,
) -> anyhow::Result<IDWriteTextFormat> {
    unsafe {
        let fmt = factory.CreateTextFormat(
            w!("Segoe UI Variable Text"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-US"),
        )?;
        fmt.SetTextAlignment(align)?;
        fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(fmt)
    }
}

unsafe fn draw_text(
    rt: &ID2D1DCRenderTarget,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: D2D_RECT_F,
    color: D2D1_COLOR_F,
) {
    let wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return;
    }
    unsafe {
        if let Ok(brush) = rt.CreateSolidColorBrush(&color, None) {
            rt.DrawText(
                &wide,
                fmt,
                &rect,
                &brush,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

unsafe fn build_four_point_star(
    factory: &ID2D1Factory,
    cx: f32,
    cy: f32,
    r: f32,
) -> windows::core::Result<windows::Win32::Graphics::Direct2D::ID2D1PathGeometry> {
    unsafe {
        let geom = factory.CreatePathGeometry()?;
        let sink = geom.Open()?;
        let k = r * 0.16;

        sink.BeginFigure(
            Vector2 { X: cx, Y: cy - r },
            D2D1_FIGURE_BEGIN_FILLED,
        );
        // Top -> Right
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: Vector2 { X: cx + k, Y: cy - k },
            point2: Vector2 { X: cx + k, Y: cy - k },
            point3: Vector2 { X: cx + r, Y: cy },
        });
        // Right -> Bottom
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: Vector2 { X: cx + k, Y: cy + k },
            point2: Vector2 { X: cx + k, Y: cy + k },
            point3: Vector2 { X: cx, Y: cy + r },
        });
        // Bottom -> Left
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: Vector2 { X: cx - k, Y: cy + k },
            point2: Vector2 { X: cx - k, Y: cy + k },
            point3: Vector2 { X: cx - r, Y: cy },
        });
        // Left -> Top
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: Vector2 { X: cx - k, Y: cy - k },
            point2: Vector2 { X: cx - k, Y: cy - k },
            point3: Vector2 { X: cx, Y: cy - r },
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        Ok(geom)
    }
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

fn hex_color(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a,
    }
}

/// Renders the exact Direct2D + DirectWrite Windows taskbar dock into an offscreen 2x DPI
/// DIB section composited over a realistic Windows 11 dark/light taskbar strip, and writes PNG.
pub fn export_taskbar_dock_png(
    path: &std::path::Path,
    metrics: &TaskbarMetrics,
    is_light: bool,
) -> anyhow::Result<()> {
    let mut dock = TaskbarDock::new(HWND::default())?;
    dock.is_light_taskbar = is_light;
    dock.hovered = false;

    let dpi: u32 = 192; // Crisp 2x HiDPI rendering
    let scale = dpi as f32 / 96.0;
    let w_dip = compute_dock_width_dip(metrics);
    let h_dip = 40.0f32;
    let width_px = (w_dip * scale).round().max(16.0) as i32;
    let height_px = (h_dip * scale).round().max(16.0) as i32;

    let bgra = unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            anyhow::bail!("CreateCompatibleDC failed for taskbar dock screenshot");
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width_px,
                biHeight: -height_px,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbitmap = match CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            Ok(bmp) if !bits.is_null() => bmp,
            _ => {
                let _ = DeleteDC(mem_dc);
                let _ = ReleaseDC(None, screen_dc);
                anyhow::bail!("CreateDIBSection failed for taskbar dock screenshot");
            }
        };

        let byte_len = (width_px as usize) * (height_px as usize) * 4;
        std::ptr::write_bytes(bits as *mut u8, 0, byte_len);

        let old_obj = SelectObject(mem_dc, hbitmap.into());
        let bind_rect = RECT {
            left: 0,
            top: 0,
            right: width_px,
            bottom: height_px,
        };

        if dock.render_target.BindDC(mem_dc, &bind_rect).is_ok() {
            dock.render_target.SetDpi(dpi as f32, dpi as f32);
            dock.render_target.BeginDraw();
            dock.render_target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            dock.draw_contents(w_dip, h_dip, metrics, std::f32::consts::PI);
            let _ = dock.render_target.EndDraw(None, None);
        }

        let pixels = std::slice::from_raw_parts(bits as *const u8, byte_len).to_vec();

        let _ = SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(hbitmap.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        pixels
    };

    let premul_rgba = crate::screenshot::bgra_to_rgba(&bgra);
    let bg_rgb = if is_light {
        (0xEE, 0xF2, 0xF7)
    } else {
        (0x1C, 0x20, 0x29)
    };
    let (out_w, out_h, out_rgba) = crate::screenshot::composite_premultiplied_rgba_on_backdrop(
        &premul_rgba,
        width_px as u32,
        height_px as u32,
        24,
        8,
        bg_rgb,
    );
    crate::screenshot::write_rgba_png(path, out_w, out_h, &out_rgba)
}
