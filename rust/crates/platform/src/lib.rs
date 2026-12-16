use std::path::{Path, PathBuf};
use std::time::Duration;

use usage_core::{
    FloatingWidgetMode, LiveProcessInfo, NotificationSeverity, SilentSyncOutcome, TaskbarMetrics,
};

#[cfg(target_os = "windows")]
pub mod windows;

/// Screen-space rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub const fn center_x(&self) -> i32 {
        self.left + self.width() / 2
    }

    pub const fn center_y(&self) -> i32 {
        self.top + self.height() / 2
    }
}

/// Anchor used to position the GPUI frosted detail panel intelligently near the
/// clicked entry point without clipping off any display.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelAnchor {
    TaskbarDock(ScreenRect),
    TrayPoint { x: i32, y: i32 },
    FloatingWidget(ScreenRect),
}

/// Events emitted from native OS entry points (taskbar dock, tray icon, context menus)
/// back into the GPUI app event loop.
#[derive(Debug, Clone)]
pub enum PlatformEvent {
    TogglePanel(PanelAnchor),
    RefreshNow,
    SyncOfficialQuotaNow,
    OpenDashboard,
    OpenSettings,
    ToggleTaskbarDock,
    AdjustTaskbarOffset(i32),
    ResetTaskbarOffset,
    ToggleFloatingWidget,
    SetFloatingMode(FloatingWidgetMode),
    ToggleFloatingAutoHide,
    QuitApp,
}

/// Snapshot of menu checkmarks and dock configuration shared with the native host.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeHostState {
    pub metrics: TaskbarMetrics,
    pub taskbar_dock_enabled: bool,
    pub taskbar_offset_px: i32,
    pub floating_widget_enabled: bool,
    pub floating_mode: FloatingWidgetMode,
    pub floating_auto_hide: bool,
    pub panel_visible: bool,
}

/// Cross-platform handle to the native taskbar/tray host.
pub struct PlatformHost {
    #[cfg(target_os = "windows")]
    inner: windows::WindowsPlatformHost,
}

impl PlatformHost {
    pub fn start(
        initial: NativeHostState,
        event_tx: async_channel::Sender<PlatformEvent>,
    ) -> anyhow::Result<Self> {
        #[cfg(target_os = "windows")]
        {
            let inner = windows::WindowsPlatformHost::start(initial, event_tx)?;
            Ok(Self { inner })
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = (initial, event_tx);
            Ok(Self {})
        }
    }

    pub fn update_state(&self, state: NativeHostState) {
        #[cfg(target_os = "windows")]
        self.inner.update_state(state);

        #[cfg(not(target_os = "windows"))]
        let _ = state;
    }

    pub fn show_context_menu_at(&self, x: i32, y: i32, anchor: PanelAnchor) {
        #[cfg(target_os = "windows")]
        self.inner.show_context_menu_at(x, y, anchor);

        #[cfg(not(target_os = "windows"))]
        let _ = (x, y, anchor);
    }

    pub fn show_notification(&self, title: String, body: String, severity: NotificationSeverity) {
        #[cfg(target_os = "windows")]
        self.inner.show_notification(title, body, severity);

        #[cfg(not(target_os = "windows"))]
        let _ = (title, body, severity);
    }

    pub fn shutdown(&self) {
        #[cfg(target_os = "windows")]
        self.inner.shutdown();
    }
}

pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    _inner: windows::autostart::SingleInstanceGuard,
}

impl SingleInstanceGuard {
    pub fn try_acquire() -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            windows::autostart::SingleInstanceGuard::try_acquire().map(|inner| Self { _inner: inner })
        }

        #[cfg(not(target_os = "windows"))]
        {
            Some(Self {})
        }
    }
}

pub fn locate_agy_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows::pty_sync::locate_agy_binary()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

pub fn sweep_stale_sync_temp_dirs() {
    #[cfg(target_os = "windows")]
    windows::pty_sync::sweep_stale_sync_temp_dirs();
}

pub fn run_silent_agy_sync(
    snapshot_path: &Path,
    user_settings_path: &Path,
    app_executable: &Path,
    timeout: Duration,
) -> SilentSyncOutcome {
    #[cfg(target_os = "windows")]
    {
        windows::pty_sync::run_silent_agy_sync(
            snapshot_path,
            user_settings_path,
            app_executable,
            timeout,
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (snapshot_path, user_settings_path, app_executable, timeout);
        SilentSyncOutcome::CliNotFound
    }
}

pub fn scan_live_processes() -> Vec<LiveProcessInfo> {
    #[cfg(target_os = "windows")]
    {
        windows::process_scan::scan_live_processes()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

pub fn terminate_live_process(pid: u32) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::process_scan::terminate_live_process(pid)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        Err("Not implemented on this OS".to_string())
    }
}

pub fn is_system_light_app_theme() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::theme::is_apps_light_theme()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

pub fn is_autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::autostart::is_autostart_enabled()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

pub fn set_autostart_enabled(enabled: bool, exe_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::autostart::set_autostart_enabled(enabled, exe_path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (enabled, exe_path);
        Ok(())
    }
}

pub fn pick_folder_dialog(title: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows::file_dialog::pick_folder_dialog(title)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = title;
        None
    }
}
