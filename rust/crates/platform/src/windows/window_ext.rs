use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use raw_window_handle::RawWindowHandle;
use usage_core::{FloatingWidgetMode, SnapEdge};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DWMWCP_ROUND, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    AttachThreadInput, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW,
    GetCurrentProcessId, GetCurrentThreadId, SetWaitableTimer, TIMER_ALL_ACCESS,
    WaitForSingleObject,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, BringWindowToTop, CreatePopupMenu, DestroyMenu,
    GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON,
    IsWindow, LR_DEFAULTCOLOR, LoadImageW, MA_NOACTIVATE, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, PW_RENDERFULLCONTENT, PostMessageW, SM_SWAPBUTTON, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenuEx, WM_APP, WM_CANCELMODE, WM_CAPTURECHANGED, WM_DPICHANGED, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY, WM_RBUTTONDOWN,
    WM_RBUTTONUP, WM_SETICON, WS_BORDER, WS_CAPTION, WS_CLIPSIBLINGS, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{BOOL, PCSTR, PCWSTR};

use crate::{NativeHostState, PanelAnchor, PlatformEvent, ScreenRect};

const SUBCLASS_ID_NO_ACTIVATE: usize = 0x4147_554D; // "AGUM"
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const WM_AUM_DRAG_TICK: u32 = WM_APP + 0x51;
const MK_LBUTTON_FLAG: usize = 0x0001;
const DRAG_MOVE_MIN_INTERVAL: Duration = Duration::from_micros(2_000);

/// Lifecycle events emitted by the native Win32 floating-window drag controller back to GPUI.
#[derive(Debug, Clone, Copy)]
pub enum FloatingDragNotification {
    /// Left-button movement crossed the drag threshold and the HWND is actively tracking the cursor.
    DragStarted,
    /// Left-button press and release stayed within the click threshold (toggle main panel).
    Clicked(ScreenRect),
    /// Active drag finished; the HWND has already landed at the snapped `origin_px`.
    DragFinished {
        origin_px: (i32, i32),
        snap_edge: SnapEdge,
        cursor_inside: bool,
    },
}

struct ActiveWin32Drag {
    generation: u64,
    start_cursor_px: (i32, i32),
    start_win_origin_px: (i32, i32),
    grab_ratio: (f32, f32),
    last_applied_origin_px: (i32, i32),
    last_move_at: Instant,
    threshold_sq: i32,
    moved: bool,
    async_key_state_ok: bool,
    saw_mouse_leave: bool,
    stop_flag: Arc<AtomicBool>,
    tick_pending: Arc<AtomicBool>,
}

struct FloatingDragState {
    next_generation: u64,
    drag: Option<ActiveWin32Drag>,
    notifier: Option<async_channel::Sender<FloatingDragNotification>>,
}

impl FloatingDragState {
    fn new(notifier: Option<async_channel::Sender<FloatingDragNotification>>) -> Self {
        Self {
            next_generation: 1,
            drag: None,
            notifier,
        }
    }
}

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

        install_or_update_floating_subclass(hwnd, None);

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

/// Attaches (or updates) the async channel that receives native Win32 drag/click notifications
/// for a configured floating widget window. Safe to call multiple times on the same HWND.
pub fn set_floating_drag_notifier(
    hwnd: HWND,
    notifier: async_channel::Sender<FloatingDragNotification>,
) {
    install_or_update_floating_subclass(hwnd, Some(notifier));
}

thread_local! {
    /// Tracks installed floating-window subclass state pointers on the UI thread without
    /// depending on `GetWindowSubclass` (which is ordinal-only in comctl32 v5).
    static FLOATING_DRAG_STATES: RefCell<HashMap<isize, *const RefCell<FloatingDragState>>> =
        RefCell::new(HashMap::new());
}

fn install_or_update_floating_subclass(
    hwnd: HWND,
    notifier: Option<async_channel::Sender<FloatingDragNotification>>,
) {
    let key = hwnd.0 as isize;
    let existing = FLOATING_DRAG_STATES.with(|map| map.borrow().get(&key).copied());

    if let Some(ptr) = existing {
        if let Some(tx) = notifier {
            let cell = unsafe { &*ptr };
            if let Ok(mut st) = cell.try_borrow_mut() {
                st.notifier = Some(tx);
            }
        }
        return;
    }

    let state_box = Box::new(RefCell::new(FloatingDragState::new(notifier)));
    let raw_ptr = Box::into_raw(state_box);
    unsafe {
        if SetWindowSubclass(
            hwnd,
            Some(floating_window_subclass_proc),
            SUBCLASS_ID_NO_ACTIVATE,
            raw_ptr as usize,
        )
        .as_bool()
        {
            FLOATING_DRAG_STATES.with(|map| {
                map.borrow_mut().insert(key, raw_ptr as *const _);
            });
        } else {
            drop(Box::from_raw(raw_ptr));
        }
    }
}

/// Returns whether the user's logical primary mouse button is physically pressed,
/// honoring Windows' left-handed button-swap setting (`SM_SWAPBUTTON`).
pub fn is_primary_mouse_button_down() -> bool {
    unsafe {
        let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
        let vk = if swapped { VK_RBUTTON } else { VK_LBUTTON };
        (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0
    }
}

fn is_point_inside_rect(pt: (i32, i32), rect: ScreenRect) -> bool {
    pt.0 >= rect.left && pt.0 < rect.right && pt.1 >= rect.top && pt.1 < rect.bottom
}

fn move_window_drag_fast(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
        );
    }
}

fn spawn_drag_pacer(
    hwnd_raw: isize,
    generation: u64,
    initial_cursor: (i32, i32),
    mut async_key_state_ok: bool,
    stop_flag: Arc<AtomicBool>,
    tick_pending: Arc<AtomicBool>,
) {
    let _ = std::thread::Builder::new()
        .name("aum-floating-drag".to_string())
        .spawn(move || {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            let timer = unsafe {
                CreateWaitableTimerExW(
                    None,
                    PCWSTR::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS.0,
                )
                .ok()
            };
            let mut last_cursor = initial_cursor;

            while !stop_flag.load(Ordering::Acquire) {
                if let Some(h_timer) = timer {
                    // 2ms high-resolution wait (~500Hz max): keeps tracking locked to the cursor
                    // across 60/120/144/240Hz and mixed-Hz multi-monitor setups with zero global
                    // `timeBeginPeriod` impact.
                    let due_100ns: i64 = -20_000;
                    unsafe {
                        if SetWaitableTimer(h_timer, &due_100ns, 0, None, None, false).is_ok() {
                            let _ = WaitForSingleObject(h_timer, 16);
                        } else {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                } else {
                    let start = Instant::now();
                    let ok = unsafe { DwmFlush().is_ok() };
                    if !ok || start.elapsed() < Duration::from_millis(1) {
                        std::thread::sleep(Duration::from_millis(4));
                    }
                }

                if stop_flag.load(Ordering::Acquire) {
                    break;
                }
                if unsafe { !IsWindow(Some(hwnd)).as_bool() } {
                    break;
                }

                let btn_down = is_primary_mouse_button_down();
                if btn_down && !async_key_state_ok {
                    async_key_state_ok = true;
                }
                let released = async_key_state_ok && !btn_down;

                let cursor_changed = match get_cursor_pos() {
                    Some(pt) if pt != last_cursor => {
                        last_cursor = pt;
                        true
                    }
                    _ => false,
                };

                if released || cursor_changed {
                    // Coalesce motion ticks so the UI message queue can never back up,
                    // while always delivering button-release ticks immediately.
                    if released || !tick_pending.swap(true, Ordering::AcqRel) {
                        let ok = unsafe {
                            PostMessageW(
                                Some(hwnd),
                                WM_AUM_DRAG_TICK,
                                WPARAM(generation as usize),
                                LPARAM(0),
                            )
                            .is_ok()
                        };
                        if !ok {
                            break;
                        }
                    }
                    if released {
                        break;
                    }
                }
            }

            if let Some(h_timer) = timer {
                unsafe {
                    let _ = CloseHandle(h_timer);
                }
            }
        });
}

fn begin_win32_drag(hwnd: HWND, cell: &RefCell<FloatingDragState>) {
    // Cancel any stale drag before starting a fresh session.
    let prev_stop = cell
        .try_borrow_mut()
        .ok()
        .and_then(|mut st| st.drag.take().map(|d| d.stop_flag));
    if let Some(flag) = prev_stop {
        flag.store(true, Ordering::Release);
    }

    let (Some(cursor), Some(rect)) = (get_cursor_pos(), get_window_rect(hwnd)) else {
        return;
    };
    let scale = get_window_dpi(hwnd) as f32 / 96.0;
    let threshold_px = (4.0 * scale).round().max(4.0) as i32;
    let threshold_sq = threshold_px * threshold_px;
    let grab_ratio = crate::geometry::compute_grab_ratio(cursor, rect);
    let async_key_state_ok = is_primary_mouse_button_down();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let tick_pending = Arc::new(AtomicBool::new(false));

    let generation = {
        let Ok(mut st) = cell.try_borrow_mut() else {
            return;
        };
        let drag_gen = st.next_generation;
        st.next_generation = st.next_generation.wrapping_add(1).max(1);
        st.drag = Some(ActiveWin32Drag {
            generation: drag_gen,
            start_cursor_px: cursor,
            start_win_origin_px: (rect.left, rect.top),
            grab_ratio,
            last_applied_origin_px: (rect.left, rect.top),
            last_move_at: Instant::now() - DRAG_MOVE_MIN_INTERVAL,
            threshold_sq,
            moved: false,
            async_key_state_ok,
            saw_mouse_leave: false,
            stop_flag: Arc::clone(&stop_flag),
            tick_pending: Arc::clone(&tick_pending),
        });
        drag_gen
    };

    unsafe {
        SetCapture(hwnd);
    }
    spawn_drag_pacer(
        hwnd.0 as isize,
        generation,
        cursor,
        async_key_state_ok,
        stop_flag,
        tick_pending,
    );
}

fn step_win32_drag(hwnd: HWND, cell: &RefCell<FloatingDragState>, from_tick: bool) {
    let Some((cx_px, cy_px)) = get_cursor_pos() else {
        return;
    };

    let (move_to, notify_started) = {
        let Ok(mut st) = cell.try_borrow_mut() else {
            return;
        };
        let Some(drag) = st.drag.as_mut() else {
            return;
        };

        let dx = cx_px - drag.start_cursor_px.0;
        let dy = cy_px - drag.start_cursor_px.1;
        let mut just_started = false;
        if !drag.moved && (dx * dx + dy * dy) >= drag.threshold_sq {
            drag.moved = true;
            just_started = true;
        }
        if !drag.moved {
            return;
        }

        let nx = drag.start_win_origin_px.0 + dx;
        let ny = drag.start_win_origin_px.1 + dy;
        let move_to = if (nx, ny) != drag.last_applied_origin_px
            && (from_tick || just_started || drag.last_move_at.elapsed() >= DRAG_MOVE_MIN_INTERVAL)
        {
            drag.last_applied_origin_px = (nx, ny);
            drag.last_move_at = Instant::now();
            Some((nx, ny))
        } else {
            None
        };
        let notifier = if just_started {
            st.notifier.clone()
        } else {
            None
        };
        (move_to, notifier)
    };

    if let Some((nx, ny)) = move_to {
        move_window_drag_fast(hwnd, nx, ny);
    }
    if let Some(tx) = notify_started {
        let _ = tx.try_send(FloatingDragNotification::DragStarted);
    }
}

fn sync_hover_after_drag(hwnd: HWND, final_rect: ScreenRect, saw_mouse_leave: bool) -> bool {
    let cursor_inside = get_cursor_pos()
        .map(|pt| is_point_inside_rect(pt, final_rect))
        .unwrap_or(false);
    unsafe {
        if cursor_inside {
            if saw_mouse_leave {
                // Re-arm one-shot TME_LEAVE because WM_MOUSELEAVE was suppressed mid-drag.
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
        } else {
            // Cursor ended outside (e.g. snapped to screen edge): post WM_MOUSELEAVE so GPUI
            // resets hover cleanly on the next top-level message dispatch without re-entrancy.
            let _ = PostMessageW(Some(hwnd), WM_MOUSELEAVE_MSG, WPARAM(0), LPARAM(0));
        }
    }
    cursor_inside
}

fn finish_win32_drag(hwnd: HWND, cell: &RefCell<FloatingDragState>) {
    let (drag, notifier) = {
        let Ok(mut st) = cell.try_borrow_mut() else {
            return;
        };
        let Some(drag) = st.drag.take() else {
            return;
        };
        (drag, st.notifier.clone())
    };

    drag.stop_flag.store(true, Ordering::Release);
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }

    let Some(rect) = get_window_rect(hwnd) else {
        return;
    };

    let final_cursor = get_cursor_pos();
    let moved = drag.moved
        || final_cursor.is_some_and(|(cx_px, cy_px)| {
            let dx = cx_px - drag.start_cursor_px.0;
            let dy = cy_px - drag.start_cursor_px.1;
            (dx * dx + dy * dy) >= drag.threshold_sq
        });

    if !moved {
        sync_hover_after_drag(hwnd, rect, drag.saw_mouse_leave);
        if let Some(tx) = notifier {
            let _ = tx.try_send(FloatingDragNotification::Clicked(rect));
        }
        return;
    }

    let final_drag_rect = if let Some((cx_px, cy_px)) = final_cursor {
        let nx = drag.start_win_origin_px.0 + (cx_px - drag.start_cursor_px.0);
        let ny = drag.start_win_origin_px.1 + (cy_px - drag.start_cursor_px.1);
        ScreenRect::new(nx, ny, nx + rect.width(), ny + rect.height())
    } else {
        rect
    };

    let scale = get_window_dpi(hwnd) as f32 / 96.0;
    let snap_threshold = (24.0 * scale).round().max(20.0) as i32;
    let margin = (6.0 * scale).round().max(4.0) as i32;
    let work = crate::windows::theme::monitor_work_area_for_point(
        final_drag_rect.center_x(),
        final_drag_rect.center_y(),
    );
    let ((final_x, final_y), edge) = crate::geometry::snap_floating_rect_to_work_area(
        final_drag_rect,
        work,
        snap_threshold,
        margin,
    );

    // Re-assert HWND_TOPMOST once on drop while landing on the snapped position.
    move_window_no_activate(hwnd, final_x, final_y);

    let final_rect = ScreenRect::new(
        final_x,
        final_y,
        final_x + rect.width(),
        final_y + rect.height(),
    );
    let cursor_inside = sync_hover_after_drag(hwnd, final_rect, drag.saw_mouse_leave);

    if let Some(tx) = notifier {
        let _ = tx.try_send(FloatingDragNotification::DragFinished {
            origin_px: (final_x, final_y),
            snap_edge: edge,
            cursor_inside,
        });
    }
}

fn reanchor_drag_after_dpi_change(hwnd: HWND, cell: &RefCell<FloatingDragState>) {
    let (Some(cursor), Some(rect)) = (get_cursor_pos(), get_window_rect(hwnd)) else {
        return;
    };

    let new_origin = {
        let Ok(mut st) = cell.try_borrow_mut() else {
            return;
        };
        let Some(drag) = st.drag.as_mut() else {
            return;
        };
        let (nx, ny) =
            crate::geometry::origin_for_grab_ratio(cursor, (rect.width(), rect.height()), drag.grab_ratio);
        drag.start_cursor_px = cursor;
        drag.start_win_origin_px = (nx, ny);
        drag.last_applied_origin_px = (nx, ny);
        drag.last_move_at = Instant::now();
        let scale = get_window_dpi(hwnd) as f32 / 96.0;
        let threshold_px = (4.0 * scale).round().max(4.0) as i32;
        drag.threshold_sq = threshold_px * threshold_px;
        Some((nx, ny))
    };

    if let Some((nx, ny)) = new_origin {
        move_window_drag_fast(hwnd, nx, ny);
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

unsafe extern "system" fn floating_window_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid_subclass: usize,
    ref_data: usize,
) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return LRESULT(MA_NOACTIVATE as isize);
    }

    if ref_data == 0 {
        return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
    }
    let cell = unsafe { &*(ref_data as *const RefCell<FloatingDragState>) };

    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            begin_win32_drag(hwnd, cell);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let drag_action = cell.try_borrow().ok().and_then(|st| {
                st.drag.as_ref().map(|_| (wparam.0 & MK_LBUTTON_FLAG) != 0)
            });
            match drag_action {
                Some(true) => {
                    step_win32_drag(hwnd, cell, false);
                    LRESULT(0)
                }
                Some(false) => {
                    finish_win32_drag(hwnd, cell);
                    LRESULT(0)
                }
                None => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
            }
        }
        WM_AUM_DRAG_TICK => {
            let target_gen = wparam.0 as u64;
            let action = {
                let Ok(mut st) = cell.try_borrow_mut() else {
                    return LRESULT(0);
                };
                match st.drag.as_mut() {
                    Some(drag) if drag.generation == target_gen => {
                        drag.tick_pending.store(false, Ordering::Release);
                        let btn_down = is_primary_mouse_button_down();
                        if btn_down && !drag.async_key_state_ok {
                            drag.async_key_state_ok = true;
                        }
                        if drag.async_key_state_ok && !btn_down {
                            Some(false)
                        } else {
                            Some(true)
                        }
                    }
                    _ => None,
                }
            };
            match action {
                Some(true) => step_win32_drag(hwnd, cell, true),
                Some(false) => finish_win32_drag(hwnd, cell),
                None => {}
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let is_dragging = cell
                .try_borrow()
                .ok()
                .is_some_and(|st| st.drag.is_some());
            if is_dragging {
                finish_win32_drag(hwnd, cell);
                LRESULT(0)
            } else {
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
        }
        WM_MOUSELEAVE_MSG => {
            let suppressed = cell
                .try_borrow_mut()
                .ok()
                .is_some_and(|mut st| {
                    if let Some(drag) = st.drag.as_mut() {
                        drag.saw_mouse_leave = true;
                        true
                    } else {
                        false
                    }
                });
            if suppressed {
                LRESULT(0)
            } else {
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
        }
        WM_RBUTTONDOWN | WM_RBUTTONUP => {
            let is_dragging = cell
                .try_borrow()
                .ok()
                .is_some_and(|st| st.drag.is_some());
            if is_dragging {
                LRESULT(0)
            } else {
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
        }
        WM_CAPTURECHANGED => {
            let should_finish = cell.try_borrow().ok().is_some_and(|st| {
                st.drag.as_ref().is_some_and(|drag| {
                    !drag.async_key_state_ok || !is_primary_mouse_button_down()
                })
            });
            if should_finish {
                finish_win32_drag(hwnd, cell);
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        WM_CANCELMODE => {
            let is_dragging = cell
                .try_borrow()
                .ok()
                .is_some_and(|st| st.drag.is_some());
            if is_dragging {
                finish_win32_drag(hwnd, cell);
            }
            unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
        }
        WM_DPICHANGED => {
            let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
            let is_dragging = cell
                .try_borrow()
                .ok()
                .is_some_and(|st| st.drag.is_some());
            if is_dragging {
                reanchor_drag_after_dpi_change(hwnd, cell);
            }
            res
        }
        WM_NCDESTROY => {
            FLOATING_DRAG_STATES.with(|map| {
                map.borrow_mut().remove(&(hwnd.0 as isize));
            });
            let stop_flag = cell
                .try_borrow_mut()
                .ok()
                .and_then(|mut st| st.drag.take().map(|d| d.stop_flag));
            if let Some(flag) = stop_flag {
                flag.store(true, Ordering::Release);
            }
            unsafe {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                let _ =
                    RemoveWindowSubclass(hwnd, Some(floating_window_subclass_proc), uid_subclass);
                drop(Box::from_raw(ref_data as *mut RefCell<FloatingDragState>));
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, WNDCLASSW,
    };
    use windows::core::w;

    unsafe extern "system" fn test_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    #[test]
    fn floating_subclass_is_idempotent_nonactivating_and_emits_click() {
        unsafe {
            let hinstance = GetModuleHandleW(PCWSTR::null()).expect("module handle");
            let cls = w!("AntigravityFloatingDragTestWnd");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(test_wnd_proc),
                hInstance: hinstance.into(),
                lpszClassName: cls,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);

            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                cls,
                w!("drag-test"),
                WS_POPUP,
                100,
                100,
                280,
                38,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("create test hwnd");

            // Installing twice (as happens in new + apply_post_open_window_style) must stay idempotent.
            configure_floating_window(hwnd);
            let (tx, rx) = async_channel::unbounded();
            set_floating_drag_notifier(hwnd, tx.clone());
            configure_floating_window(hwnd);
            set_floating_drag_notifier(hwnd, tx);

            // WM_MOUSEACTIVATE must always return MA_NOACTIVATE so focus is never stolen.
            let ma = SendMessageW(hwnd, WM_MOUSEACTIVATE, Some(WPARAM(0)), Some(LPARAM(0)));
            assert_eq!(ma.0, MA_NOACTIVATE as isize);

            // Press + release without moving cursor must emit Clicked without getting stuck.
            let _ = SendMessageW(hwnd, WM_LBUTTONDOWN, Some(WPARAM(MK_LBUTTON_FLAG)), Some(LPARAM(0)));
            let _ = SendMessageW(hwnd, WM_LBUTTONUP, Some(WPARAM(0)), Some(LPARAM(0)));

            let ev = rx.try_recv().expect("expected click notification");
            assert!(matches!(ev, FloatingDragNotification::Clicked(_)));
            assert!(rx.try_recv().is_err(), "must not emit duplicate notifications");

            // Destroy must cleanly stop pacer and reclaim subclass state.
            let _ = DestroyWindow(hwnd);
        }
    }
}
