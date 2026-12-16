pub mod autostart;
pub mod panel_ext;
pub mod process_scan;
pub mod pty_sync;
pub mod status_bar;

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
use usage_core::NotificationSeverity;

use crate::macos::status_bar::MacStatusBarHandler;
use crate::{NativeHostState, PanelAnchor, PlatformEvent};

unsafe extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(
        queue: *const c_void,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

thread_local! {
    static MAC_HANDLER: RefCell<Option<Retained<MacStatusBarHandler>>> = const { RefCell::new(None) };
}

fn dispatch_on_main<F: FnOnce(MainThreadMarker) + Send + 'static>(f: F) {
    if let Some(mtm) = MainThreadMarker::new() {
        f(mtm);
        return;
    }
    extern "C" fn trampoline<F: FnOnce(MainThreadMarker) + Send + 'static>(raw: *mut c_void) {
        let boxed = unsafe { Box::from_raw(raw.cast::<F>()) };
        if let Some(mtm) = MainThreadMarker::new() {
            boxed(mtm);
        }
    }
    let ptr = Box::into_raw(Box::new(f)).cast::<c_void>();
    unsafe {
        dispatch_async_f(&_dispatch_main_q as *const c_void, ptr, trampoline::<F>);
    }
}

pub struct MacPlatformHost {
    shared_state: Arc<Mutex<NativeHostState>>,
}

impl MacPlatformHost {
    pub fn start(
        initial: NativeHostState,
        event_tx: async_channel::Sender<PlatformEvent>,
    ) -> anyhow::Result<Self> {
        let shared_state = Arc::new(Mutex::new(initial));
        let state_for_main = Arc::clone(&shared_state);

        dispatch_on_main(move |mtm| {
            let app = NSApplication::sharedApplication(mtm);
            let _ = app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            autostart::request_notification_permission_if_needed();

            let handler = MacStatusBarHandler::new(mtm, state_for_main, event_tx);
            MAC_HANDLER.with(|slot| {
                if let Some(old) = slot.borrow_mut().replace(handler) {
                    old.shutdown_on_main();
                }
            });
        });

        Ok(Self { shared_state })
    }

    pub fn update_state(&self, state: NativeHostState) {
        if let Ok(mut guard) = self.shared_state.lock() {
            *guard = state;
        }
        dispatch_on_main(|mtm| {
            MAC_HANDLER.with(|slot| {
                if let Some(ref handler) = *slot.borrow() {
                    handler.sync_state_on_main(mtm);
                }
            });
        });
    }

    pub fn show_context_menu_at(&self, x: i32, y: i32, anchor: PanelAnchor) {
        dispatch_on_main(move |mtm| {
            MAC_HANDLER.with(|slot| {
                if let Some(ref handler) = *slot.borrow() {
                    handler.show_context_menu_at_on_main(mtm, x, y, anchor);
                }
            });
        });
    }

    pub fn show_notification(&self, title: String, body: String, severity: NotificationSeverity) {
        autostart::show_notification(&title, &body, severity);
    }

    pub fn shutdown(&self) {
        dispatch_on_main(|_mtm| {
            MAC_HANDLER.with(|slot| {
                if let Some(handler) = slot.borrow_mut().take() {
                    handler.shutdown_on_main();
                }
            });
        });
    }
}
