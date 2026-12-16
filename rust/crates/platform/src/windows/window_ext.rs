use std::ffi::c_void;

use raw_window_handle::RawWindowHandle;
use usage_core::FloatingWidgetMode;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, BringWindowToTop, CreatePopupMenu, DestroyMenu,
    GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR,
    LoadImageW, MA_NOACTIVATE, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    PW_RENDERFULLCONTENT, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
    WM_MOUSEACTIVATE, WM_NCDESTROY, WM_SETICON, WS_BORDER, WS_CAPTION, WS_CLIPSIBLINGS,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{BOOL, PCSTR, PCWSTR};

use crate::{NativeHostState, PanelAnchor, PlatformEvent, ScreenRect};

const SUBCLASS_ID_NO_ACTIVATE: usize = 0x4147_554D; // "AGUM"

// Menu command IDs shared across Taskbar Dock, Tray Icon, and Floating Widget.
const CMD_TOGGLE_PANEL: u32 = 1001;
const CMD_REFRESH_NOW: u32 = 1002;
const CMD_SYNC_QUOTA_NOW: u32 = 1003;
const CMD_OPEN_SETTINGS: u32 = 1004;
const CMD_OPEN_DASHBOARD: u32 = 1005;
const CMD_TOGGLE_TASKBAR_DOCK: u32 = 1010;
const CMD_OFFSET_LEFT: u32 = 1011;
const CMD_OFFSET_RIGHT: u32 = 1012;
const CMD_OFFSET_RESET: u32 = 1013;
const CMD_TOGGLE_FLOATING: u32 = 1020;
const CMD_FLOATING_BALL: u32 = 1021;
const CMD_FLOATING_CAPSULE: u32 = 1022;
const CMD_FLOATING_AUTO_HIDE: u32 = 1023;
const CMD_QUIT: u32 = 1099;

pub fn hwnd_from_raw(raw: RawWindowHandle) -> Option<HWND> {
    match raw {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut c_void)),
        _ => None,
    }
}

/// Configures a GPUI `WindowKind::PopUp` transparent window to behave like a true
/// desktop floating ball/capsule:
/// - Always on top (`WS_EX_TOPMOST`)
/// - Excluded from taskbar & Alt+Tab (`WS_EX_TOOLWINDOW`, no `WS_EX_APPWINDOW`)
/// - Never steals focus on click or drag (`WS_EX_NOACTIVATE` + `WM_MOUSEACTIVATE -> MA_NOACTIVATE`)
/// - Pure borderless `WS_POPUP` (no `WS_CAPTION` 1px top line) + `ACCENT_DISABLED` so
///   DirectComposition's `DXGI_ALPHA_MODE_PREMULTIPLIED` surface renders crystal-clear
///   per-pixel alpha transparency without any rectangular Windows accent tint.
pub fn configure_floating_window(hwnd: HWND) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let new_style = (style & !(WS_CAPTION.0 | WS_THICKFRAME.0 | WS_BORDER.0))
            | WS_POPUP.0
            | WS_CLIPSIBLINGS.0;
        SetWindowLongPtrW(hwnd, GWL_STYLE, new_style as isize);

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let new_ex = (ex_style | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0 | WS_EX_NOACTIVATE.0)
            & !WS_EX_APPWINDOW.0;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex as isize);

        disable_window_accent_policy(hwnd);

        let border_none = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_none as *const _ as *const c_void,
            std::mem::size_of_val(&border_none) as u32,
        );

        let no_round: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &no_round as *const _ as *const c_void,
            std::mem::size_of_val(&no_round) as u32,
        );

        let _ = SetWindowSubclass(
            hwnd,
            Some(no_activate_subclass_proc),
            SUBCLASS_ID_NO_ACTIVATE,
            0,
        );

        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// Clears `ACCENT_ENABLE_TRANSPARENTGRADIENT` that GPUI applies for `Transparent` on Windows,
/// letting DirectComposition (`WS_EX_NOREDIRECTIONBITMAP`) handle pure per-pixel transparency.
fn disable_window_accent_policy(hwnd: HWND) {
    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut c_void,
        cb_data: usize,
    }

    type SetWcaFn = unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

    unsafe {
        let Ok(user32) = GetModuleHandleA(PCSTR(c"user32.dll".as_ptr() as *const u8)) else {
            return;
        };
        let Some(proc) = GetProcAddress(
            user32,
            PCSTR(c"SetWindowCompositionAttribute".as_ptr() as *const u8),
        ) else {
            return;
        };
        let set_wca: SetWcaFn = std::mem::transmute(proc);
        let mut accent = AccentPolicy {
            accent_state: 0, // ACCENT_DISABLED
            accent_flags: 0,
            gradient_color: 0,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: 19, // WCA_ACCENT_POLICY
            pv_data: &mut accent as *mut AccentPolicy as *mut c_void,
            cb_data: std::mem::size_of::<AccentPolicy>(),
        };
        let _ = set_wca(hwnd, &mut data);
    }
}

unsafe extern "system" fn no_activate_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    _ref_data: usize,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCDESTROY => {
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(no_activate_subclass_proc), uid_subclass);
                DefSubclassProc(hwnd, msg, wparam, lparam)
            }
        }
        _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
    }
}

pub fn set_immersive_dark_titlebar(hwnd: HWND, dark_mode: bool) {
    unsafe {
        let dark: BOOL = if dark_mode { BOOL(1) } else { BOOL(0) };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const c_void,
            std::mem::size_of_val(&dark) as u32,
        );
    }
}

/// Applies the embedded executable application icon (resource ID `1`) as both the
/// small titlebar icon and large taskbar/Alt+Tab icon on a standard Win32 window.
pub fn set_window_app_icon(hwnd: HWND) {
    unsafe {
        let Ok(hinstance) = GetModuleHandleW(PCWSTR::null()) else {
            return;
        };
        let res_id = PCWSTR(1usize as *const u16);
        if let Ok(small) = LoadImageW(Some(hinstance.into()), res_id, IMAGE_ICON, 16, 16, LR_DEFAULTCOLOR) {
            let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(small.0 as isize)));
        }
        if let Ok(big) = LoadImageW(Some(hinstance.into()), res_id, IMAGE_ICON, 32, 32, LR_DEFAULTCOLOR) {
            let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(big.0 as isize)));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForegroundState {
    ThisWindow,
    OtherWindow,
    NoForeground,
}

/// Checks whether the given raw HWND is currently the Windows foreground window.
pub fn window_foreground_state(hwnd_raw: isize) -> ForegroundState {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            ForegroundState::NoForeground
        } else if (fg.0 as isize) == hwnd_raw {
            ForegroundState::ThisWindow
        } else {
            ForegroundState::OtherWindow
        }
    }
}

/// Configures the GPUI main detail panel with Windows 11 rounded Acrylic blur,
/// dark immersive mode, and tool-window topmost flags.
pub fn configure_frosted_panel(hwnd: HWND, dark_mode: bool) {
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let new_style = (style & !(WS_CAPTION.0 | WS_THICKFRAME.0 | WS_BORDER.0))
            | WS_POPUP.0
            | WS_CLIPSIBLINGS.0;
        SetWindowLongPtrW(hwnd, GWL_STYLE, new_style as isize);

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let new_ex = (ex_style | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0) & !WS_EX_APPWINDOW.0;
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex as isize);

        let dark: BOOL = if dark_mode { BOOL(1) } else { BOOL(0) };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const c_void,
            std::mem::size_of_val(&dark) as u32,
        );

        let round: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const _ as *const c_void,
            std::mem::size_of_val(&round) as u32,
        );

        let border_none = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border_none as *const _ as *const c_void,
            std::mem::size_of_val(&border_none) as u32,
        );

        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

pub fn move_window_no_activate(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

pub fn set_window_rect_no_activate(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
    }
}

pub fn allow_current_process_foreground() {
    unsafe {
        let _ = AllowSetForegroundWindow(GetCurrentProcessId());
    }
}

pub fn show_and_activate_panel(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let fg = GetForegroundWindow();
        let cur_tid = GetCurrentThreadId();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }
    }
}

pub fn show_window_no_activate(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
}

pub fn hide_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

pub fn get_window_rect(hwnd: HWND) -> Option<ScreenRect> {
    unsafe {
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_ok() {
            Some(ScreenRect::new(r.left, r.top, r.right, r.bottom))
        } else {
            None
        }
    }
}

pub fn get_cursor_pos() -> Option<(i32, i32)> {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            Some((pt.x, pt.y))
        } else {
            None
        }
    }
}

pub fn get_window_dpi(hwnd: HWND) -> u32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        if dpi > 0 { dpi } else { 96 }
    }
}

pub fn set_mouse_capture(hwnd: HWND) {
    unsafe {
        SetCapture(hwnd);
    }
}

pub fn release_mouse_capture() {
    unsafe {
        let _ = ReleaseCapture();
    }
}

fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Displays a native Win32 context menu at `(screen_x, screen_y)` and converts
/// the chosen menu item into a `PlatformEvent`.
pub fn show_native_context_menu(
    owner_hwnd: HWND,
    screen_x: i32,
    screen_y: i32,
    state: &NativeHostState,
    default_anchor: PanelAnchor,
) -> Option<PlatformEvent> {
    unsafe {
        let Ok(hmenu) = CreatePopupMenu() else {
            return None;
        };

        let add_item = |id: u32, text: &str, checked: Option<bool>| {
            let wide = wide_null(text);
            let mut flags = MF_STRING;
            if let Some(is_checked) = checked {
                flags |= if is_checked { MF_CHECKED } else { MF_UNCHECKED };
            }
            let _ = AppendMenuW(hmenu, flags, id as usize, PCWSTR(wide.as_ptr()));
        };

        let add_sep = || {
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        };

        add_item(
            CMD_TOGGLE_PANEL,
            if state.panel_visible {
                "隐藏概览弹窗"
            } else {
                "打开概览弹窗"
            },
            None,
        );
        add_item(CMD_OPEN_DASHBOARD, "打开详情仪表盘...", None);
        add_item(CMD_REFRESH_NOW, "立即刷新数据", None);
        add_item(CMD_SYNC_QUOTA_NOW, "后台同步官方配额", None);
        add_item(CMD_OPEN_SETTINGS, "打开设置中心...", None);
        add_sep();
        add_item(
            CMD_TOGGLE_TASKBAR_DOCK,
            "任务栏嵌入双行显示",
            Some(state.taskbar_dock_enabled),
        );
        add_item(
            CMD_OFFSET_LEFT,
            &format!("任务栏左移 10px（当前 {}px）", state.taskbar_offset_px),
            None,
        );
        add_item(CMD_OFFSET_RIGHT, "任务栏右移 10px", None);
        if state.taskbar_offset_px != 0 {
            add_item(CMD_OFFSET_RESET, "重置任务栏偏移", None);
        }
        add_sep();
        add_item(
            CMD_TOGGLE_FLOATING,
            if state.floating_widget_enabled {
                "隐藏桌面悬浮层"
            } else {
                "显示桌面悬浮层"
            },
            None,
        );
        add_item(
            CMD_FLOATING_BALL,
            "  悬浮球模式",
            Some(state.floating_mode == FloatingWidgetMode::Ball),
        );
        add_item(
            CMD_FLOATING_CAPSULE,
            "  悬浮胶囊模式",
            Some(state.floating_mode == FloatingWidgetMode::Capsule),
        );
        add_item(
            CMD_FLOATING_AUTO_HIDE,
            "  贴边自动半隐藏",
            Some(state.floating_auto_hide),
        );
        add_sep();
        add_item(CMD_QUIT, "退出 Antigravity Usage Monitor", None);

        // Required by Win32 so clicking outside dismisses the popup menu immediately.
        let _ = SetForegroundWindow(owner_hwnd);

        let flags = (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD | TPM_RIGHTBUTTON).0;
        let cmd = TrackPopupMenuEx(hmenu, flags, screen_x, screen_y, owner_hwnd, None).0 as u32;
        let _ = DestroyMenu(hmenu);

        match cmd {
            CMD_TOGGLE_PANEL => Some(PlatformEvent::TogglePanel(default_anchor)),
            CMD_OPEN_DASHBOARD => Some(PlatformEvent::OpenDashboard),
            CMD_REFRESH_NOW => Some(PlatformEvent::RefreshNow),
            CMD_SYNC_QUOTA_NOW => Some(PlatformEvent::SyncOfficialQuotaNow),
            CMD_OPEN_SETTINGS => Some(PlatformEvent::OpenSettings),
            CMD_TOGGLE_TASKBAR_DOCK => Some(PlatformEvent::ToggleTaskbarDock),
            CMD_OFFSET_LEFT => Some(PlatformEvent::AdjustTaskbarOffset(-10)),
            CMD_OFFSET_RIGHT => Some(PlatformEvent::AdjustTaskbarOffset(10)),
            CMD_OFFSET_RESET => Some(PlatformEvent::ResetTaskbarOffset),
            CMD_TOGGLE_FLOATING => Some(PlatformEvent::ToggleFloatingWidget),
            CMD_FLOATING_BALL => Some(PlatformEvent::SetFloatingMode(FloatingWidgetMode::Ball)),
            CMD_FLOATING_CAPSULE => {
                Some(PlatformEvent::SetFloatingMode(FloatingWidgetMode::Capsule))
            }
            CMD_FLOATING_AUTO_HIDE => Some(PlatformEvent::ToggleFloatingAutoHide),
            CMD_QUIT => Some(PlatformEvent::QuitApp),
            _ => None,
        }
    }
}

/// Captures a live Win32 window via `PrintWindow(PW_RENDERFULLCONTENT)` into a PNG file.
pub fn capture_window_png(raw: RawWindowHandle, path: &std::path::Path) -> anyhow::Result<()> {
    let Some(hwnd) = hwnd_from_raw(raw) else {
        anyhow::bail!("raw window handle is not a Win32 HWND");
    };
    let Some(rect) = get_window_rect(hwnd) else {
        anyhow::bail!("GetWindowRect failed");
    };
    let width = rect.width().max(1);
    let height = rect.height().max(1);

    let bgra = unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            anyhow::bail!("CreateCompatibleDC failed");
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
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
                anyhow::bail!("CreateDIBSection failed");
            }
        };

        let byte_len = (width as usize) * (height as usize) * 4;
        std::ptr::write_bytes(bits as *mut u8, 0, byte_len);

        let old_obj = SelectObject(mem_dc, hbitmap.into());
        let ok = PrintWindow(hwnd, mem_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool();
        let pixels = std::slice::from_raw_parts(bits as *const u8, byte_len).to_vec();

        let _ = SelectObject(mem_dc, old_obj);
        let _ = DeleteObject(hbitmap.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);

        if !ok {
            anyhow::bail!("PrintWindow(PW_RENDERFULLCONTENT) returned false");
        }
        pixels
    };

    let rgba = crate::screenshot::bgra_window_pixels_to_rgba(&bgra, true);
    crate::screenshot::write_rgba_png(path, width as u32, height as u32, &rgba)
}
