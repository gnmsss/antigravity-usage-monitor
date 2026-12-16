use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use block2::RcBlock;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNNotificationSound, UNUserNotificationCenter,
};
use usage_core::NotificationSeverity;

use crate::unix_common::UnixSingleInstanceGuard;

const LAUNCH_AGENT_LABEL: &str = "com.cassian.antigravity-usage-monitor";
static NOTIF_COUNTER: AtomicU64 = AtomicU64::new(1);

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_sync_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

pub struct SingleInstanceGuard {
    _inner: UnixSingleInstanceGuard,
}

impl SingleInstanceGuard {
    pub fn try_acquire() -> Option<Self> {
        let lock_path = lock_file_path();
        UnixSingleInstanceGuard::try_acquire(&lock_path).map(|inner| Self { _inner: inner })
    }
}

fn lock_file_path() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        let caches = PathBuf::from(home).join("Library/Caches");
        if caches.is_dir() {
            return caches.join("com.cassian.antigravity-usage-monitor.lock");
        }
    }
    std::env::temp_dir().join("com.cassian.antigravity-usage-monitor.lock")
}

fn launch_agent_plist_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(
        PathBuf::from(home)
            .join("Library/LaunchAgents")
            .join(format!("{LAUNCH_AGENT_LABEL}.plist")),
    )
}

fn is_running_in_app_bundle() -> bool {
    let bundle = NSBundle::mainBundle();
    bundle.bundleIdentifier().is_some()
}

/// Checks `SMAppService.mainAppService.status` when running inside a macOS `.app` bundle
/// (`1 = enabled`, `2 = requiresApproval`), with fallback to LaunchAgent plist for unbundled runs.
pub fn is_autostart_enabled() -> bool {
    if is_running_in_app_bundle() {
        if let Some(cls) = AnyClass::get(c"SMAppService") {
            unsafe {
                let svc: *mut AnyObject = msg_send![cls, mainAppService];
                if !svc.is_null() {
                    let status: isize = msg_send![svc, status];
                    if status == 1 || status == 2 {
                        return true;
                    }
                }
            }
        }
    }
    launch_agent_plist_path().is_some_and(|p| p.is_file())
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Registers or unregisters launch-at-login via `SMAppService.mainApp` when inside a `.app`
/// bundle, falling back to `~/Library/LaunchAgents/com.cassian.antigravity-usage-monitor.plist`
/// for standalone binaries or dev builds.
pub fn set_autostart_enabled(enabled: bool, exe_path: &Path) -> Result<(), String> {
    if is_running_in_app_bundle() {
        if let Some(cls) = AnyClass::get(c"SMAppService") {
            unsafe {
                let svc: *mut AnyObject = msg_send![cls, mainAppService];
                if !svc.is_null() {
                    let mut err_ptr: *mut NSError = std::ptr::null_mut();
                    let err_out: *mut *mut NSError = &mut err_ptr;
                    let ok: Bool = if enabled {
                        msg_send![svc, registerAndReturnError: err_out]
                    } else {
                        msg_send![svc, unregisterAndReturnError: err_out]
                    };
                    if ok.as_bool() {
                        // Also clean any legacy LaunchAgent plist when disabling.
                        if !enabled {
                            if let Some(plist) = launch_agent_plist_path() {
                                let _ = fs::remove_file(plist);
                            }
                        }
                        return Ok(());
                    }
                    // Fall through to LaunchAgent plist if SMAppService rejected un-installed / ad-hoc bundle.
                }
            }
        }
    }

    let Some(plist_path) = launch_agent_plist_path() else {
        return Err("无法解析用户 LaunchAgents 目录".to_string());
    };
    if enabled {
        if let Some(parent) = plist_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("无法创建 LaunchAgents 目录：{e}"))?;
        }
        let exe_escaped = escape_xml(&exe_path.to_string_lossy());
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{LAUNCH_AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe_escaped}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <false/>
</dict>
</plist>
"#
        );
        fs::write(&plist_path, plist).map_err(|e| format!("写入 LaunchAgent 失败：{e}"))?;
        Ok(())
    } else {
        if plist_path.exists() {
            fs::remove_file(&plist_path).map_err(|e| format!("移除 LaunchAgent 失败：{e}"))?;
        }
        Ok(())
    }
}

/// Requests macOS UserNotifications authorization once if running inside a `.app` bundle.
pub fn request_notification_permission_if_needed() {
    if !is_running_in_app_bundle() {
        return;
    }
    let center = UNUserNotificationCenter::currentNotificationCenter();
    let opts = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound;
    let block = RcBlock::new(|_granted: Bool, _err: *mut NSError| {});
    center.requestAuthorizationWithOptions_completionHandler(opts, &block);
}

/// Delivers a native macOS notification via `UNUserNotificationCenter` when bundled,
/// or safely via `osascript` argv parameters when running as an unbundled CLI binary.
pub fn show_notification(title: &str, body: &str, _severity: NotificationSeverity) {
    if is_running_in_app_bundle() {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let content = UNMutableNotificationContent::new();
        let ns_title = NSString::from_str(title);
        let ns_body = NSString::from_str(body);
        content.setTitle(&ns_title);
        content.setBody(&ns_body);
        let sound = UNNotificationSound::defaultSound();
        content.setSound(Some(&sound));

        let id = format!(
            "aum-notif-{}",
            NOTIF_COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let ns_id = NSString::from_str(&id);
        let request =
            UNNotificationRequest::requestWithIdentifier_content_trigger(&ns_id, &content, None);
        center.addNotificationRequest_withCompletionHandler(&request, None);
        return;
    }

    // Fallback for unbundled `cargo run`: pass title/body via argv (zero script injection).
    let _ = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv\ndisplay notification (item 2 of argv) with title (item 1 of argv)\nend run",
            "--",
            title,
            body,
        ])
        .status();
}

/// Opens a native macOS `NSOpenPanel` folder picker. Safe to call from any thread
/// (automatically hops onto the AppKit main thread via `dispatch_sync_f`).
pub fn pick_folder_dialog(title: &str) -> Option<PathBuf> {
    if let Some(mtm) = MainThreadMarker::new() {
        return run_open_panel_on_main(mtm, title);
    }

    struct Ctx {
        title: String,
        result: Option<PathBuf>,
    }
    extern "C" fn work(raw: *mut c_void) {
        let ctx = unsafe { &mut *(raw as *mut Ctx) };
        if let Some(mtm) = MainThreadMarker::new() {
            ctx.result = run_open_panel_on_main(mtm, &ctx.title);
        }
    }

    let mut ctx = Ctx {
        title: title.to_string(),
        result: None,
    };
    unsafe {
        dispatch_sync_f(
            &_dispatch_main_q as *const c_void,
            (&mut ctx as *mut Ctx).cast::<c_void>(),
            work,
        );
    }
    ctx.result
}

fn run_open_panel_on_main(mtm: MainThreadMarker, title: &str) -> Option<PathBuf> {
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    let msg = NSString::from_str(title);
    panel.setMessage(Some(&msg));

    if panel.runModal() == NSModalResponseOK {
        panel
            .URL()
            .and_then(|url| url.path())
            .map(|p| PathBuf::from(p.to_string()))
    } else {
        None
    }
}
