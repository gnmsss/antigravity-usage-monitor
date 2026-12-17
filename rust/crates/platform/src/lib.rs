use std::path::{Path, PathBuf};
use std::time::Duration;

use usage_core::{
    FloatingWidgetMode, LiveProcessInfo, NotificationSeverity, SilentSyncOutcome, TaskbarMetrics,
};

pub mod bar_json;
pub mod geometry;
pub mod hub_sync;
pub mod screenshot;
pub mod updater;

#[cfg(unix)]
pub mod unix_common;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "linux")]
pub mod linux;

pub use bar_json::{build_bar_json, build_runtime_status_json, format_compact_bar_label};

/// Runtime capability profile describing what native desktop entry surfaces are supported
/// on the current OS / display server (Windows, macOS, Linux X11, Wayland LayerShell, GNOME Wayland).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopCapabilities {
    pub has_taskbar_dock: bool,
    pub has_taskbar_offset: bool,
    pub supports_floating_widget: bool,
    pub floating_uses_layer_shell: bool,
    pub default_floating_enabled: bool,
    pub floating_unsupported_reason: Option<&'static str>,
    pub os_label: &'static str,
}

pub fn desktop_capabilities() -> DesktopCapabilities {
    #[cfg(target_os = "windows")]
    {
        DesktopCapabilities {
            has_taskbar_dock: true,
            has_taskbar_offset: true,
            supports_floating_widget: true,
            floating_uses_layer_shell: false,
            default_floating_enabled: true,
            floating_unsupported_reason: None,
            os_label: "Windows",
        }
    }

    #[cfg(target_os = "macos")]
    {
        DesktopCapabilities {
            has_taskbar_dock: true,
            has_taskbar_offset: false,
            supports_floating_widget: false,
            floating_uses_layer_shell: false,
            default_floating_enabled: false,
            floating_unsupported_reason: None,
            os_label: "macOS",
        }
    }

    #[cfg(target_os = "linux")]
    {
        linux::window_ext::LinuxDesktopEnv::detect().capabilities()
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        DesktopCapabilities {
            has_taskbar_dock: false,
            has_taskbar_offset: false,
            supports_floating_widget: false,
            floating_uses_layer_shell: false,
            default_floating_enabled: false,
            floating_unsupported_reason: Some("当前操作系统暂不支持桌面悬浮层"),
            os_label: "Unknown OS",
        }
    }
}

/// Preferred native sans-serif UI font family for GPUI views on each desktop platform.
pub const fn ui_font_family() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Segoe UI Variable Text"
    }
    #[cfg(target_os = "macos")]
    {
        ".AppleSystemUIFont"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "Sans"
    }
}

/// Screen-space rectangle in top-left screen coordinates (physical pixels on Windows/X11,
/// points on macOS).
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

/// Events emitted from native OS entry points (taskbar dock, menu bar, tray icon, context menus)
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

/// Snapshot of menu checkmarks, sync indicator, and dock configuration shared with the native host.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeHostState {
    pub metrics: TaskbarMetrics,
    pub taskbar_dock_enabled: bool,
    pub taskbar_offset_px: i32,
    pub floating_widget_enabled: bool,
    pub floating_mode: FloatingWidgetMode,
    pub floating_auto_hide: bool,
    pub panel_visible: bool,
    pub is_syncing: bool,
}

/// Cross-platform handle to the native taskbar / menu bar / tray host.
pub struct PlatformHost {
    #[cfg(target_os = "windows")]
    inner: Option<windows::WindowsPlatformHost>,
    #[cfg(target_os = "macos")]
    inner: Option<macos::MacPlatformHost>,
    #[cfg(target_os = "linux")]
    inner: Option<linux::LinuxPlatformHost>,
}

impl PlatformHost {
    /// No-op host used in headless `--screenshot-dir` capture mode so tray icons,
    /// D-Bus services, and taskbar hooks are not touched.
    pub fn noop() -> Self {
        Self {
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            inner: None,
        }
    }

    pub fn start(
        initial: NativeHostState,
        event_tx: async_channel::Sender<PlatformEvent>,
    ) -> anyhow::Result<Self> {
        #[cfg(target_os = "windows")]
        {
            let inner = windows::WindowsPlatformHost::start(initial, event_tx)?;
            Ok(Self { inner: Some(inner) })
        }

        #[cfg(target_os = "macos")]
        {
            let inner = macos::MacPlatformHost::start(initial, event_tx)?;
            Ok(Self { inner: Some(inner) })
        }

        #[cfg(target_os = "linux")]
        {
            let inner = linux::LinuxPlatformHost::start(initial, event_tx)?;
            Ok(Self { inner: Some(inner) })
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            let _ = (initial, event_tx);
            Ok(Self {})
        }
    }

    pub fn update_state(&self, state: NativeHostState) {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(ref inner) = self.inner {
            inner.update_state(state);
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        let _ = state;
    }

    pub fn show_context_menu_at(&self, x: i32, y: i32, anchor: PanelAnchor) {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(ref inner) = self.inner {
            inner.show_context_menu_at(x, y, anchor);
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        let _ = (x, y, anchor);
    }

    pub fn show_notification(&self, title: String, body: String, severity: NotificationSeverity) {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(ref inner) = self.inner {
            inner.show_notification(title, body, severity);
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        let _ = (title, body, severity);
    }

    pub fn shutdown(&self) {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        if let Some(ref inner) = self.inner {
            inner.shutdown();
        }
    }
}

pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    _inner: windows::autostart::SingleInstanceGuard,
    #[cfg(target_os = "macos")]
    _inner: macos::autostart::SingleInstanceGuard,
    #[cfg(target_os = "linux")]
    _inner: linux::autostart::SingleInstanceGuard,
}

impl SingleInstanceGuard {
    pub fn try_acquire() -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            windows::autostart::SingleInstanceGuard::try_acquire().map(|inner| Self { _inner: inner })
        }

        #[cfg(target_os = "macos")]
        {
            macos::autostart::SingleInstanceGuard::try_acquire().map(|inner| Self { _inner: inner })
        }

        #[cfg(target_os = "linux")]
        {
            linux::autostart::SingleInstanceGuard::try_acquire().map(|inner| Self { _inner: inner })
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            Some(Self {})
        }
    }
}

pub fn primary_work_area() -> ScreenRect {
    #[cfg(target_os = "windows")]
    {
        windows::theme::primary_monitor_work_area()
    }
    #[cfg(target_os = "macos")]
    {
        macos::panel_ext::primary_work_area()
    }
    #[cfg(target_os = "linux")]
    {
        linux::window_ext::primary_work_area()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        ScreenRect::new(0, 0, 1440, 900)
    }
}

pub fn locate_agy_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows::pty_sync::locate_agy_binary()
    }
    #[cfg(target_os = "macos")]
    {
        macos::pty_sync::locate_agy_binary()
    }
    #[cfg(target_os = "linux")]
    {
        linux::pty_sync::locate_agy_binary()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

pub fn sweep_stale_sync_temp_dirs() {
    #[cfg(target_os = "windows")]
    windows::pty_sync::sweep_stale_sync_temp_dirs();
    #[cfg(target_os = "macos")]
    macos::pty_sync::sweep_stale_sync_temp_dirs();
    #[cfg(target_os = "linux")]
    linux::pty_sync::sweep_stale_sync_temp_dirs();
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
    #[cfg(target_os = "macos")]
    {
        macos::pty_sync::run_silent_agy_sync(
            snapshot_path,
            user_settings_path,
            app_executable,
            timeout,
        )
    }
    #[cfg(target_os = "linux")]
    {
        linux::pty_sync::run_silent_agy_sync(
            snapshot_path,
            user_settings_path,
            app_executable,
            timeout,
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (snapshot_path, user_settings_path, app_executable, timeout);
        SilentSyncOutcome::CliNotFound
    }
}

/// Entry point for the self-hosted `--agy-sync-wrapper` watchdog subprocess on macOS & Linux.
pub fn run_agy_sync_wrapper(args: &[String]) -> i32 {
    #[cfg(target_os = "macos")]
    {
        macos::pty_sync::run_agy_sync_wrapper(args)
    }
    #[cfg(target_os = "linux")]
    {
        linux::pty_sync::run_agy_sync_wrapper(args)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = args;
        0
    }
}

pub fn scan_live_processes() -> Vec<LiveProcessInfo> {
    #[cfg(target_os = "windows")]
    {
        windows::process_scan::scan_live_processes()
    }
    #[cfg(target_os = "macos")]
    {
        macos::process_scan::scan_live_processes()
    }
    #[cfg(target_os = "linux")]
    {
        linux::process_scan::scan_live_processes()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Vec::new()
    }
}

pub fn terminate_live_process(pid: u32) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::process_scan::terminate_live_process(pid)
    }
    #[cfg(target_os = "macos")]
    {
        macos::process_scan::terminate_live_process(pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux::process_scan::terminate_live_process(pid)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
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
    #[cfg(target_os = "macos")]
    {
        macos::panel_ext::is_system_light_app_theme()
    }
    #[cfg(target_os = "linux")]
    {
        linux::window_ext::is_system_light_app_theme()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

pub fn is_autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::autostart::is_autostart_enabled()
    }
    #[cfg(target_os = "macos")]
    {
        macos::autostart::is_autostart_enabled()
    }
    #[cfg(target_os = "linux")]
    {
        linux::autostart::is_autostart_enabled()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

pub fn set_autostart_enabled(enabled: bool, exe_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::autostart::set_autostart_enabled(enabled, exe_path)
    }
    #[cfg(target_os = "macos")]
    {
        macos::autostart::set_autostart_enabled(enabled, exe_path)
    }
    #[cfg(target_os = "linux")]
    {
        linux::autostart::set_autostart_enabled(enabled, exe_path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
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
    #[cfg(target_os = "macos")]
    {
        macos::autostart::pick_folder_dialog(title)
    }
    #[cfg(target_os = "linux")]
    {
        linux::autostart::pick_folder_dialog(title)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = title;
        None
    }
}

/// Captures a live OS window via the native platform screenshot path (Win32 `PrintWindow`,
/// macOS own-process `NSView` bitmap snapshot, or Linux `x11rb::get_image`).
pub fn capture_native_window_png(
    raw: raw_window_handle::RawWindowHandle,
    path: &Path,
) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        windows::window_ext::capture_window_png(raw, path)
    }
    #[cfg(target_os = "macos")]
    {
        macos::panel_ext::capture_window_png(raw, path)
    }
    #[cfg(target_os = "linux")]
    {
        linux::window_ext::capture_x11_window_png(raw, path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (raw, path);
        anyhow::bail!("native window capture unsupported on this OS")
    }
}

/// Exports the platform's native top/bottom bar widget directly from its offscreen vector
/// renderer (`taskbar_dock_{dark,light}.png` on Windows, `menubar_{dark,light}.png` on macOS).
/// Returns `Ok(true)` if an image was exported, or `Ok(false)` on platforms without a native bar bitmap.
pub fn export_native_bar_png(
    path: &Path,
    metrics: &TaskbarMetrics,
    is_light: bool,
) -> anyhow::Result<bool> {
    #[cfg(target_os = "windows")]
    {
        windows::taskbar_dock::export_taskbar_dock_png(path, metrics, is_light)?;
        Ok(true)
    }
    #[cfg(target_os = "macos")]
    {
        macos::status_bar::export_menu_bar_png(path, metrics, is_light)?;
        Ok(true)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (path, metrics, is_light);
        Ok(false)
    }
}
