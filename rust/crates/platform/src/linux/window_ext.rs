use raw_window_handle::RawWindowHandle;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ConfigureWindowAux, ConnectionExt, PropMode, Window as XWindow,
};
use x11rb::wrapper::ConnectionExt as WrapperConnectionExt;

use crate::geometry::compute_panel_origin;
use crate::{DesktopCapabilities, PanelAnchor, ScreenRect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinuxDesktopEnv {
    pub is_wayland: bool,
    pub is_gnome: bool,
    pub is_kde: bool,
    pub is_wlroots: bool,
}

impl LinuxDesktopEnv {
    pub fn detect() -> Self {
        let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
        let wayland_disp = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
        let current_desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        Self::from_env(&session_type, &wayland_disp, &current_desktop)
    }

    pub fn from_env(session_type: &str, wayland_display: &str, current_desktop: &str) -> Self {
        let is_wayland = session_type.eq_ignore_ascii_case("wayland")
            || (!session_type.eq_ignore_ascii_case("x11") && !wayland_display.trim().is_empty());

        let tokens: Vec<String> = current_desktop
            .split(':')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();

        let is_gnome = tokens.iter().any(|t| t == "gnome" || t.contains("gnome"));
        let is_kde = tokens.iter().any(|t| t == "kde" || t.contains("plasma"));
        let is_wlroots = tokens.iter().any(|t| {
            matches!(
                t.as_str(),
                "hyprland" | "sway" | "river" | "wayfire" | "cosmic" | "niri" | "labwc"
            )
        });

        Self {
            is_wayland,
            is_gnome,
            is_kde,
            is_wlroots,
        }
    }

    pub fn capabilities(&self) -> DesktopCapabilities {
        if self.is_wayland && self.is_gnome {
            DesktopCapabilities {
                has_taskbar_dock: true,
                has_taskbar_offset: false,
                supports_floating_widget: false,
                floating_uses_layer_shell: false,
                default_floating_enabled: false,
                floating_unsupported_reason: Some(
                    "GNOME Wayland 禁止普通窗口全局强置顶悬浮球，已自动通过顶栏原生实时文字（X-Ayatana-Label）显示状态。",
                ),
                os_label: "Linux (GNOME Wayland)",
            }
        } else if self.is_wayland {
            DesktopCapabilities {
                has_taskbar_dock: true,
                has_taskbar_offset: false,
                supports_floating_widget: true,
                floating_uses_layer_shell: true,
                default_floating_enabled: true,
                floating_unsupported_reason: None,
                os_label: if self.is_kde {
                    "Linux (KDE Wayland)"
                } else {
                    "Linux (Wayland LayerShell)"
                },
            }
        } else {
            DesktopCapabilities {
                has_taskbar_dock: true,
                has_taskbar_offset: false,
                supports_floating_widget: true,
                floating_uses_layer_shell: false,
                default_floating_enabled: true,
                floating_unsupported_reason: None,
                os_label: "Linux (X11)",
            }
        }
    }
}

/// Queries the Linux system color-scheme preference via XDG Desktop Portal
/// (`org.freedesktop.appearance` / `color-scheme`: `1 = dark`, `2 = light`),
/// with fallback to `GTK_THEME`.
pub fn is_system_light_app_theme() -> bool {
    if let Some(scheme) = query_portal_color_scheme() {
        // Freedesktop spec: 1 = prefer dark, 2 = prefer light, 0 = no preference
        return scheme == 2;
    }
    if let Ok(gtk) = std::env::var("GTK_THEME") {
        let lower = gtk.to_ascii_lowercase();
        if lower.contains("dark") {
            return false;
        }
        if lower.contains("light") {
            return true;
        }
    }
    false
}

fn query_portal_color_scheme() -> Option<u32> {
    zbus::block_on(async {
        let conn = zbus::Connection::session().await.ok()?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.Settings"),
                "Read",
                &("org.freedesktop.appearance", "color-scheme"),
            )
            .await
            .ok()?;
        // Portal Settings.Read returns `v` containing nested `v` (u32) or direct `u32`.
        let outer: zbus::OwnedVariant = reply.body().deserialize().ok()?;
        match &*outer {
            zbus::Variant::U32(v) => Some(*v),
            zbus::Variant::Variant(inner) => match inner.as_ref() {
                zbus::Variant::U32(v) => Some(*v),
                _ => None,
            },
            _ => None,
        }
    })
}

pub fn x11_window_from_raw(raw: RawWindowHandle) -> Option<XWindow> {
    match raw {
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        _ => None,
    }
}

fn intern_atom<C: Connection>(conn: &C, name: &[u8]) -> Option<Atom> {
    conn.intern_atom(false, name)
        .ok()?
        .reply()
        .ok()
        .map(|r| r.atom)
}

/// Applies EWMH always-on-top + skip-taskbar + skip-pager + sticky properties to an X11 window.
pub fn configure_x11_floating_window(raw: RawWindowHandle) {
    let Some(win) = x11_window_from_raw(raw) else {
        return;
    };
    let Ok((conn, _)) = x11rb::connect(None) else {
        return;
    };

    if let (Some(wm_state), Some(above), Some(skip_tb), Some(skip_pg), Some(sticky)) = (
        intern_atom(&conn, b"_NET_WM_STATE"),
        intern_atom(&conn, b"_NET_WM_STATE_ABOVE"),
        intern_atom(&conn, b"_NET_WM_STATE_SKIP_TASKBAR"),
        intern_atom(&conn, b"_NET_WM_STATE_SKIP_PAGER"),
        intern_atom(&conn, b"_NET_WM_STATE_STICKY"),
    ) {
        let _ = conn.change_property32(
            PropMode::REPLACE,
            win,
            wm_state,
            AtomEnum::ATOM,
            &[above, skip_tb, skip_pg, sticky],
        );
    }

    if let (Some(wm_type), Some(utility)) = (
        intern_atom(&conn, b"_NET_WM_WINDOW_TYPE"),
        intern_atom(&conn, b"_NET_WM_WINDOW_TYPE_UTILITY"),
    ) {
        let _ = conn.change_property32(
            PropMode::REPLACE,
            win,
            wm_type,
            AtomEnum::ATOM,
            &[utility],
        );
    }

    let _ = conn.flush();
}

/// Configures and positions the GPUI main detail panel on X11 (no-op on Wayland where the
/// compositor manages LayerShell/PopUp placement).
pub fn configure_and_position_x11_panel(
    raw: RawWindowHandle,
    anchor: PanelAnchor,
    width_px: i32,
    height_px: i32,
) {
    let Some(win) = x11_window_from_raw(raw) else {
        return;
    };
    let Ok((conn, _)) = x11rb::connect(None) else {
        return;
    };

    if let (Some(wm_state), Some(above), Some(skip_tb), Some(skip_pg)) = (
        intern_atom(&conn, b"_NET_WM_STATE"),
        intern_atom(&conn, b"_NET_WM_STATE_ABOVE"),
        intern_atom(&conn, b"_NET_WM_STATE_SKIP_TASKBAR"),
        intern_atom(&conn, b"_NET_WM_STATE_SKIP_PAGER"),
    ) {
        let _ = conn.change_property32(
            PropMode::REPLACE,
            win,
            wm_state,
            AtomEnum::ATOM,
            &[above, skip_tb, skip_pg],
        );
    }

    let work = primary_work_area();
    let (x, y) = compute_panel_origin(anchor, work, width_px, height_px, 10);
    let _ = conn.configure_window(
        win,
        &ConfigureWindowAux::new()
            .x(x)
            .y(y)
            .width(width_px.max(1) as u32)
            .height(height_px.max(1) as u32),
    );
    let _ = conn.flush();
}

pub fn move_x11_window(raw: RawWindowHandle, x: i32, y: i32) {
    let Some(win) = x11_window_from_raw(raw) else {
        return;
    };
    let Ok((conn, _)) = x11rb::connect(None) else {
        return;
    };
    let _ = conn.configure_window(win, &ConfigureWindowAux::new().x(x).y(y));
    let _ = conn.flush();
}

pub fn set_x11_window_rect(raw: RawWindowHandle, x: i32, y: i32, w: i32, h: i32) {
    let Some(win) = x11_window_from_raw(raw) else {
        return;
    };
    let Ok((conn, _)) = x11rb::connect(None) else {
        return;
    };
    let _ = conn.configure_window(
        win,
        &ConfigureWindowAux::new()
            .x(x)
            .y(y)
            .width(w.max(1) as u32)
            .height(h.max(1) as u32),
    );
    let _ = conn.flush();
}

pub fn get_x11_window_rect(raw: RawWindowHandle) -> Option<ScreenRect> {
    let win = x11_window_from_raw(raw)?;
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let geom = conn.get_geometry(win).ok()?.reply().ok()?;
    let coords = conn.translate_coordinates(win, root, 0, 0).ok()?.reply().ok()?;
    let left = coords.dst_x as i32;
    let top = coords.dst_y as i32;
    Some(ScreenRect::new(
        left,
        top,
        left + geom.width as i32,
        top + geom.height as i32,
    ))
}

pub fn get_x11_cursor_pos() -> Option<(i32, i32)> {
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let reply = conn.query_pointer(root).ok()?.reply().ok()?;
    Some((reply.root_x as i32, reply.root_y as i32))
}

pub fn primary_work_area() -> ScreenRect {
    if let Ok((conn, screen_num)) = x11rb::connect(None) {
        if let Some(screen) = conn.setup().roots.get(screen_num) {
            if let Some(workarea_atom) = intern_atom(&conn, b"_NET_WORKAREA") {
                if let Ok(cookie) = conn.get_property(
                    false,
                    screen.root,
                    workarea_atom,
                    AtomEnum::CARDINAL,
                    0,
                    4,
                ) {
                    if let Ok(reply) = cookie.reply() {
                        if let Some(mut vals) = reply.value32() {
                            if let (Some(x), Some(y), Some(w), Some(h)) =
                                (vals.next(), vals.next(), vals.next(), vals.next())
                            {
                                if w > 0 && h > 0 {
                                    return ScreenRect::new(
                                        x as i32,
                                        y as i32,
                                        (x + w) as i32,
                                        (y + h) as i32,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            return ScreenRect::new(
                0,
                0,
                screen.width_in_pixels as i32,
                screen.height_in_pixels as i32,
            );
        }
    }
    ScreenRect::new(0, 32, 1920, 1080)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_env_detects_gnome_wayland_kde_wayland_and_x11() {
        let gnome_wl = LinuxDesktopEnv::from_env("wayland", "wayland-0", "ubuntu:GNOME");
        assert!(gnome_wl.is_wayland);
        assert!(gnome_wl.is_gnome);
        let gnome_caps = gnome_wl.capabilities();
        assert!(!gnome_caps.supports_floating_widget);
        assert!(!gnome_caps.default_floating_enabled);
        assert!(gnome_caps.floating_unsupported_reason.is_some());

        let hypr = LinuxDesktopEnv::from_env("wayland", "wayland-1", "Hyprland");
        let hypr_caps = hypr.capabilities();
        assert!(hypr_caps.supports_floating_widget);
        assert!(hypr_caps.floating_uses_layer_shell);

        let x11 = LinuxDesktopEnv::from_env("x11", "", "XFCE");
        let x11_caps = x11.capabilities();
        assert!(x11_caps.supports_floating_widget);
        assert!(!x11_caps.floating_uses_layer_shell);
    }
}
