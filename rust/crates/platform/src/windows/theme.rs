use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_DWORD, RegCloseKey, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::core::w;

use crate::{PanelAnchor, ScreenRect};

/// Returns `true` when Windows taskbar uses Light theme (`SystemUsesLightTheme == 1`).
pub fn is_system_light_taskbar() -> bool {
    read_personalize_dword(w!("SystemUsesLightTheme")).unwrap_or(0) != 0
}

/// Returns `true` when Windows apps use Light theme (`AppsUseLightTheme == 1`).
pub fn is_apps_light_theme() -> bool {
    read_personalize_dword(w!("AppsUseLightTheme")).unwrap_or(0) != 0
}

fn read_personalize_dword(value_name: windows::core::PCWSTR) -> Option<u32> {
    unsafe {
        let mut hkey = windows::Win32::System::Registry::HKEY::default();
        let subkey = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let mut data: u32 = 0;
        let mut data_size = std::mem::size_of::<u32>() as u32;
        let status = RegGetValueW(
            hkey,
            None,
            value_name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut std::ffi::c_void),
            Some(&mut data_size),
        );
        let _ = RegCloseKey(hkey);
        if status.is_ok() { Some(data) } else { None }
    }
}

fn rect_to_screen_rect(r: RECT) -> ScreenRect {
    ScreenRect::new(r.left, r.top, r.right, r.bottom)
}

pub fn monitor_work_area_for_point(x: i32, y: i32) -> ScreenRect {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            rect_to_screen_rect(info.rcWork)
        } else {
            ScreenRect::new(0, 0, 1920, 1040)
        }
    }
}

pub fn primary_monitor_work_area() -> ScreenRect {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            rect_to_screen_rect(info.rcWork)
        } else {
            ScreenRect::new(0, 0, 1920, 1040)
        }
    }
}

pub fn monitor_dpi_for_point(x: i32, y: i32) -> u32 {
    unsafe {
        let hmon = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0 {
            dpi_x
        } else {
            96
        }
    }
}

/// Computes an onscreen physical-pixel top-left origin `(x, y)` for the frosted detail
/// panel relative to `anchor`, strictly clamped inside the monitor's work area.
pub fn smart_panel_position(
    anchor: PanelAnchor,
    panel_w_px: i32,
    panel_h_px: i32,
    margin_px: i32,
) -> (i32, i32) {
    let (probe_x, probe_y) = match anchor {
        PanelAnchor::TaskbarDock(r) | PanelAnchor::FloatingWidget(r) => {
            (r.center_x(), r.center_y())
        }
        PanelAnchor::TrayPoint { x, y } => (x, y),
    };
    let work = monitor_work_area_for_point(probe_x, probe_y);
    compute_panel_origin(anchor, work, panel_w_px, panel_h_px, margin_px)
}

pub fn compute_panel_origin(
    anchor: PanelAnchor,
    work: ScreenRect,
    panel_w: i32,
    panel_h: i32,
    margin: i32,
) -> (i32, i32) {
    let min_x = work.left + margin;
    let max_x = (work.right - panel_w - margin).max(min_x);
    let min_y = work.top + margin;
    let max_y = (work.bottom - panel_h - margin).max(min_y);

    match anchor {
        PanelAnchor::TaskbarDock(rect) => {
            let preferred_x = rect.center_x() - panel_w / 2;
            // Place above a bottom taskbar, or below a top taskbar.
            let preferred_y = if rect.top >= work.bottom - 4 {
                work.bottom - panel_h - margin
            } else if rect.bottom <= work.top + 4 {
                work.top + margin
            } else {
                work.bottom - panel_h - margin
            };
            (
                preferred_x.clamp(min_x, max_x),
                preferred_y.clamp(min_y, max_y),
            )
        }
        PanelAnchor::TrayPoint { x, y } => {
            let preferred_x = x - panel_w / 2;
            let preferred_y = if y >= work.center_y() {
                work.bottom - panel_h - margin
            } else {
                work.top + margin
            };
            (
                preferred_x.clamp(min_x, max_x),
                preferred_y.clamp(min_y, max_y),
            )
        }
        PanelAnchor::FloatingWidget(rect) => {
            let gap = margin;
            let space_left = rect.left - gap - work.left;
            let space_right = work.right - (rect.right + gap);

            let prefer_left = rect.center_x() >= work.center_x();
            let raw_x = if prefer_left && space_left >= panel_w {
                rect.left - gap - panel_w
            } else if !prefer_left && space_right >= panel_w {
                rect.right + gap
            } else if space_left >= panel_w {
                rect.left - gap - panel_w
            } else if space_right >= panel_w {
                rect.right + gap
            } else {
                rect.center_x() - panel_w / 2
            };

            // Align top or bottom smoothly depending on vertical position.
            let raw_y = if rect.center_y() > work.center_y() {
                rect.bottom - panel_h
            } else {
                rect.top
            };

            (raw_x.clamp(min_x, max_x), raw_y.clamp(min_y, max_y))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_origin_clamps_on_primary_and_negative_x_monitors() {
        let work = ScreenRect::new(0, 0, 3440, 1392);
        let dock = ScreenRect::new(2600, 1392, 2790, 1440);
        let (x, y) = compute_panel_origin(PanelAnchor::TaskbarDock(dock), work, 356, 620, 10);
        assert!(x >= 10 && x + 356 <= 3430);
        assert_eq!(y, 1392 - 620 - 10);

        // Secondary monitor to the left with negative X coordinates
        let left_work = ScreenRect::new(-2048, 0, 0, 1104);
        let widget = ScreenRect::new(-2040, 200, -1984, 256);
        let (wx, wy) =
            compute_panel_origin(PanelAnchor::FloatingWidget(widget), left_work, 356, 620, 10);
        assert_eq!(wx, -1984 + 10);
        assert_eq!(wy, 200);
    }

    #[test]
    fn panel_origin_opens_left_of_right_edge_floating_widget() {
        let work = ScreenRect::new(0, 0, 1920, 1040);
        let widget = ScreenRect::new(1700, 300, 1916, 340);
        let (x, y) = compute_panel_origin(PanelAnchor::FloatingWidget(widget), work, 356, 600, 10);
        assert_eq!(x, 1700 - 10 - 356);
        assert_eq!(y, 300);
    }
}
