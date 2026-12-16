pub mod autostart;
pub mod file_dialog;
pub mod process_scan;
pub mod pty_sync;
pub mod taskbar_dock;
pub mod theme;
pub mod tray;
pub mod window_ext;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use usage_core::NotificationSeverity;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, IDC_HAND, KillTimer, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
    RegisterClassW, RegisterWindowMessageW, SetTimer, TranslateMessage, WM_DPICHANGED,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_TIMER, WM_USER, WNDCLASSW,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

use crate::windows::taskbar_dock::TaskbarDock;
use crate::windows::tray::{SystemTrayIcon, WM_TRAY_CALLBACK};
use crate::windows::window_ext::{
    allow_current_process_foreground, get_cursor_pos, show_native_context_menu,
};
use crate::{NativeHostState, PanelAnchor, PlatformEvent};

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_STATE_UPDATED: u32 = WM_USER + 201;
const WM_HOST_SHUTDOWN: u32 = WM_USER + 202;
const WM_SHOW_CONTEXT_MENU: u32 = WM_USER + 203;
const WM_SHOW_NOTIFICATION: u32 = WM_USER + 204;

const TIMER_LAYOUT_POLL: usize = 1;
const TIMER_BREATH_ANIM: usize = 2;

struct PendingMenuRequest {
    x: i32,
    y: i32,
    anchor: PanelAnchor,
}

struct PendingNotification {
    title: String,
    body: String,
    severity: NotificationSeverity,
}

struct SharedHostBox {
    state: Mutex<NativeHostState>,
    control_hwnd: Mutex<Option<isize>>,
    pending_menu: Mutex<Option<PendingMenuRequest>>,
    pending_notifications: Mutex<VecDeque<PendingNotification>>,
}

pub struct WindowsPlatformHost {
    shared: Arc<SharedHostBox>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl WindowsPlatformHost {
    pub fn start(
        initial: NativeHostState,
        event_tx: async_channel::Sender<PlatformEvent>,
    ) -> anyhow::Result<Self> {
        let shared = Arc::new(SharedHostBox {
            state: Mutex::new(initial),
            control_hwnd: Mutex::new(None),
            pending_menu: Mutex::new(None),
            pending_notifications: Mutex::new(VecDeque::new()),
        });

        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<anyhow::Result<()>>();
        let shared_for_thread = Arc::clone(&shared);

        let handle = thread::Builder::new()
            .name("win32-taskbar-tray-host".to_string())
            .spawn(move || {
                run_win32_host_thread(shared_for_thread, event_tx, ready_tx);
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                shared,
                thread: Mutex::new(Some(handle)),
            }),
            Ok(Err(err)) => Err(err),
            Err(err) => Err(anyhow::anyhow!("win32 platform host startup aborted: {err}")),
        }
    }

    pub fn update_state(&self, state: NativeHostState) {
        if let Ok(mut guard) = self.shared.state.lock() {
            *guard = state;
        }
        if let Ok(hwnd_guard) = self.shared.control_hwnd.lock() {
            if let Some(raw) = *hwnd_guard {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        WM_STATE_UPDATED,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    pub fn show_context_menu_at(&self, x: i32, y: i32, anchor: PanelAnchor) {
        if let Ok(mut guard) = self.shared.pending_menu.lock() {
            *guard = Some(PendingMenuRequest { x, y, anchor });
        }
        if let Ok(hwnd_guard) = self.shared.control_hwnd.lock() {
            if let Some(raw) = *hwnd_guard {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        WM_SHOW_CONTEXT_MENU,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    pub fn show_notification(&self, title: String, body: String, severity: NotificationSeverity) {
        if let Ok(mut queue) = self.shared.pending_notifications.lock() {
            queue.push_back(PendingNotification {
                title,
                body,
                severity,
            });
        }
        if let Ok(hwnd_guard) = self.shared.control_hwnd.lock() {
            if let Some(raw) = *hwnd_guard {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        WM_SHOW_NOTIFICATION,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    pub fn shutdown(&self) {
        if let Ok(hwnd_guard) = self.shared.control_hwnd.lock() {
            if let Some(raw) = *hwnd_guard {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        WM_HOST_SHUTDOWN,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
        if let Ok(mut guard) = self.thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for WindowsPlatformHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct ThreadHostRuntime {
    shared: Arc<SharedHostBox>,
    event_tx: async_channel::Sender<PlatformEvent>,
    control_hwnd: HWND,
    dock: Option<TaskbarDock>,
    tray: SystemTrayIcon,
    taskbar_created_msg: u32,
    breath_phase: f32,
    breath_timer_active: bool,
    tracking_mouse_leave: bool,
}

thread_local! {
    static HOST_RUNTIME: RefCell<Option<ThreadHostRuntime>> = const { RefCell::new(None) };
}

fn run_win32_host_thread(
    shared: Arc<SharedHostBox>,
    event_tx: async_channel::Sender<PlatformEvent>,
    ready_tx: std::sync::mpsc::Sender<anyhow::Result<()>>,
) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let init_result = init_host_windows(Arc::clone(&shared), event_tx);
    match init_result {
        Ok(()) => {
            let _ = ready_tx.send(Ok(()));
        }
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            unsafe {
                CoUninitialize();
            }
            return;
        }
    }

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Cleanly remove taskbar child window & tray icon before thread exit.
    HOST_RUNTIME.with(|slot| {
        if let Some(mut rt) = slot.borrow_mut().take() {
            rt.tray.remove();
            if let Some(mut dock) = rt.dock.take() {
                let dock_hwnd = dock.hwnd();
                dock.hide();
                unsafe {
                    let _ = DestroyWindow(dock_hwnd);
                }
            }
            unsafe {
                let _ = DestroyWindow(rt.control_hwnd);
            }
        }
    });

    if let Ok(mut guard) = shared.control_hwnd.lock() {
        *guard = None;
    }

    unsafe {
        CoUninitialize();
    }
}

fn init_host_windows(
    shared: Arc<SharedHostBox>,
    event_tx: async_channel::Sender<PlatformEvent>,
) -> anyhow::Result<()> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let ctrl_cls = w!("AntigravityUsageTrayHost");
        let dock_cls = w!("AntigravityUsageTaskbarDock");

        let ctrl_wc = WNDCLASSW {
            lpfnWndProc: Some(control_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: ctrl_cls,
            ..Default::default()
        };
        RegisterClassW(&ctrl_wc);

        let dock_wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(dock_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            lpszClassName: dock_cls,
            ..Default::default()
        };
        RegisterClassW(&dock_wc);

        let control_hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            ctrl_cls,
            w!("Antigravity Usage Tray Host"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;

        let dock_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            dock_cls,
            w!("Antigravity Usage Taskbar"),
            WS_POPUP | WS_CLIPSIBLINGS,
            0,
            0,
            152,
            48,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;

        let initial_state = shared
            .state
            .lock()
            .map(|g| g.clone())
            .map_err(|_| anyhow::anyhow!("shared host state poisoned"))?;

        let tray = SystemTrayIcon::new(control_hwnd, &initial_state.metrics);
        let dock = match TaskbarDock::new(dock_hwnd) {
            Ok(d) => Some(d),
            Err(err) => {
                log::warn!("Taskbar dock init failed, falling back to tray icon only: {err}");
                let _ = DestroyWindow(dock_hwnd);
                None
            }
        };

        let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));

        let mut rt = ThreadHostRuntime {
            shared: Arc::clone(&shared),
            event_tx,
            control_hwnd,
            dock,
            tray,
            taskbar_created_msg,
            breath_phase: std::f32::consts::PI,
            breath_timer_active: false,
            tracking_mouse_leave: false,
        };
        rt.sync_all();

        let _ = SetTimer(Some(control_hwnd), TIMER_LAYOUT_POLL, 800, None);

        HOST_RUNTIME.with(|slot| {
            *slot.borrow_mut() = Some(rt);
        });

        if let Ok(mut guard) = shared.control_hwnd.lock() {
            *guard = Some(control_hwnd.0 as isize);
        }

        Ok(())
    }
}

impl ThreadHostRuntime {
    fn snapshot_state(&self) -> NativeHostState {
        self.shared
            .state
            .lock()
            .map(|g| g.clone())
            .expect("native host state lock")
    }

    fn sync_all(&mut self) {
        let state = self.snapshot_state();
        self.tray.install_or_update(&state.metrics);

        if let Some(dock) = self.dock.as_mut() {
            dock.refresh_theme();
            dock.sync_and_render(
                state.taskbar_dock_enabled,
                state.taskbar_offset_px,
                &state.metrics,
                self.breath_phase,
            );
        }

        let want_breath = state.taskbar_dock_enabled && state.metrics.running_agents > 0;
        self.set_breath_timer(want_breath);
    }

    fn set_breath_timer(&mut self, enable: bool) {
        if enable == self.breath_timer_active {
            return;
        }
        unsafe {
            if enable {
                let _ = SetTimer(Some(self.control_hwnd), TIMER_BREATH_ANIM, 110, None);
            } else {
                let _ = KillTimer(Some(self.control_hwnd), TIMER_BREATH_ANIM);
            }
        }
        self.breath_timer_active = enable;
    }

    fn emit(&self, ev: PlatformEvent) {
        let _ = self.event_tx.try_send(ev);
    }
}

unsafe extern "system" fn control_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let mut handled = false;
    let mut deferred_menu: Option<(
        HWND,
        i32,
        i32,
        NativeHostState,
        PanelAnchor,
        async_channel::Sender<PlatformEvent>,
    )> = None;

    HOST_RUNTIME.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(rt) = borrow.as_mut() else {
            return;
        };

        if msg == rt.taskbar_created_msg && rt.taskbar_created_msg != 0 {
            let state = rt.snapshot_state();
            rt.tray.reinstall(&state.metrics);
            if let Some(dock) = rt.dock.as_mut() {
                dock.force_reattach();
                dock.sync_and_render(
                    state.taskbar_dock_enabled,
                    state.taskbar_offset_px,
                    &state.metrics,
                    rt.breath_phase,
                );
            }
            handled = true;
            return;
        }

        match msg {
            WM_STATE_UPDATED => {
                rt.sync_all();
                handled = true;
            }
            WM_SHOW_CONTEXT_MENU => {
                if let Ok(mut pending) = rt.shared.pending_menu.lock() {
                    if let Some(req) = pending.take() {
                        deferred_menu = Some((
                            rt.control_hwnd,
                            req.x,
                            req.y,
                            rt.snapshot_state(),
                            req.anchor,
                            rt.event_tx.clone(),
                        ));
                    }
                }
                handled = true;
            }
            WM_SHOW_NOTIFICATION => {
                if let Ok(mut queue) = rt.shared.pending_notifications.lock() {
                    while let Some(note) = queue.pop_front() {
                        rt.tray
                            .show_notification(&note.title, &note.body, note.severity);
                    }
                }
                handled = true;
            }
            WM_HOST_SHUTDOWN => {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_LAYOUT_POLL);
                    let _ = KillTimer(Some(hwnd), TIMER_BREATH_ANIM);
                    PostQuitMessage(0);
                }
                handled = true;
            }
            WM_SETTINGCHANGE => {
                let state = rt.snapshot_state();
                if let Some(dock) = rt.dock.as_mut() {
                    if dock.refresh_theme() {
                        dock.paint_only(&state.metrics, rt.breath_phase);
                    }
                }
                handled = true;
            }
            WM_TIMER => {
                let timer_id = wparam.0;
                if timer_id == TIMER_LAYOUT_POLL {
                    let state = rt.snapshot_state();
                    if let Some(dock) = rt.dock.as_mut() {
                        dock.refresh_theme();
                        dock.sync_and_render(
                            state.taskbar_dock_enabled,
                            state.taskbar_offset_px,
                            &state.metrics,
                            rt.breath_phase,
                        );
                    }
                } else if timer_id == TIMER_BREATH_ANIM {
                    rt.breath_phase = (rt.breath_phase + 0.24) % std::f32::consts::TAU;
                    let state = rt.snapshot_state();
                    if let Some(dock) = rt.dock.as_mut() {
                        dock.paint_only(&state.metrics, rt.breath_phase);
                    }
                }
                handled = true;
            }
            WM_TRAY_CALLBACK => {
                let mouse_msg = (lparam.0 & 0xFFFF) as u32;
                match mouse_msg {
                    WM_LBUTTONUP => {
                        allow_current_process_foreground();
                        let (x, y) = get_cursor_pos().unwrap_or((0, 0));
                        rt.emit(PlatformEvent::TogglePanel(PanelAnchor::TrayPoint { x, y }));
                    }
                    WM_RBUTTONUP => {
                        let (x, y) = get_cursor_pos().unwrap_or((0, 0));
                        let state = rt.snapshot_state();
                        let anchor = PanelAnchor::TrayPoint { x, y };
                        deferred_menu = Some((hwnd, x, y, state, anchor, rt.event_tx.clone()));
                    }
                    _ => {}
                }
                handled = true;
            }
            _ => {}
        }
    });

    if let Some((owner, x, y, state, anchor, tx)) = deferred_menu {
        if let Some(ev) = show_native_context_menu(owner, x, y, &state, anchor) {
            let _ = tx.try_send(ev);
        }
    }

    if handled {
        LRESULT(0)
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let mut handled = false;
    let mut deferred_menu: Option<(
        HWND,
        i32,
        i32,
        NativeHostState,
        PanelAnchor,
        async_channel::Sender<PlatformEvent>,
    )> = None;

    HOST_RUNTIME.with(|slot| {
        let Ok(mut borrow) = slot.try_borrow_mut() else {
            return;
        };
        let Some(rt) = borrow.as_mut() else {
            return;
        };

        match msg {
            WM_MOUSEMOVE => {
                if !rt.tracking_mouse_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    rt.tracking_mouse_leave = true;
                }
                let state = rt.snapshot_state();
                let breath = rt.breath_phase;
                if let Some(dock) = rt.dock.as_mut() {
                    if dock.set_hovered(true) {
                        dock.paint_only(&state.metrics, breath);
                    }
                }
                handled = true;
            }
            WM_MOUSELEAVE => {
                rt.tracking_mouse_leave = false;
                let state = rt.snapshot_state();
                let breath = rt.breath_phase;
                if let Some(dock) = rt.dock.as_mut() {
                    if dock.set_hovered(false) {
                        dock.paint_only(&state.metrics, breath);
                    }
                }
                handled = true;
            }
            WM_LBUTTONUP => {
                allow_current_process_foreground();
                let anchor = rt
                    .dock
                    .as_ref()
                    .and_then(TaskbarDock::screen_rect)
                    .map(PanelAnchor::TaskbarDock)
                    .unwrap_or_else(|| {
                        let (x, y) = get_cursor_pos().unwrap_or((0, 0));
                        PanelAnchor::TrayPoint { x, y }
                    });
                rt.emit(PlatformEvent::TogglePanel(anchor));
                handled = true;
            }
            WM_RBUTTONUP => {
                let (x, y) = get_cursor_pos().unwrap_or((0, 0));
                let state = rt.snapshot_state();
                let anchor = rt
                    .dock
                    .as_ref()
                    .and_then(TaskbarDock::screen_rect)
                    .map(PanelAnchor::TaskbarDock)
                    .unwrap_or(PanelAnchor::TrayPoint { x, y });
                deferred_menu = Some((rt.control_hwnd, x, y, state, anchor, rt.event_tx.clone()));
                handled = true;
            }
            WM_DPICHANGED => {
                let state = rt.snapshot_state();
                if let Some(dock) = rt.dock.as_mut() {
                    dock.sync_and_render(
                        state.taskbar_dock_enabled,
                        state.taskbar_offset_px,
                        &state.metrics,
                        rt.breath_phase,
                    );
                }
                handled = true;
            }
            _ => {}
        }
    });

    if let Some((owner, x, y, state, anchor, tx)) = deferred_menu {
        if let Some(ev) = show_native_context_menu(owner, x, y, &state, anchor) {
            let _ = tx.try_send(ev);
        }
    }

    if handled {
        LRESULT(0)
    } else {
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}
