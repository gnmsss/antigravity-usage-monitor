pub mod autostart;
pub mod bar_export;
pub mod process_scan;
pub mod pty_sync;
pub mod tray_dbus;
pub mod window_ext;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use usage_core::NotificationSeverity;

use crate::linux::bar_export::{remove_runtime_bar_state, write_runtime_bar_state};
use crate::linux::tray_dbus::{
    DBusMenuService, MENU_PATH, SNI_PATH, StatusNotifierItemService, emit_state_signals,
    register_with_watcher, send_dbus_notification,
};
use crate::linux::window_ext::LinuxDesktopEnv;
use crate::{NativeHostState, PanelAnchor, PlatformEvent};

enum HostCommand {
    UpdateState,
    ShowNotification {
        title: String,
        body: String,
        severity: NotificationSeverity,
    },
    Shutdown,
}

pub struct LinuxPlatformHost {
    shared_state: Arc<Mutex<NativeHostState>>,
    cmd_tx: async_channel::Sender<HostCommand>,
    event_tx: async_channel::Sender<PlatformEvent>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl LinuxPlatformHost {
    pub fn start(
        initial: NativeHostState,
        event_tx: async_channel::Sender<PlatformEvent>,
    ) -> anyhow::Result<Self> {
        write_runtime_bar_state(&initial);

        let shared_state = Arc::new(Mutex::new(initial));
        let (cmd_tx, cmd_rx) = async_channel::unbounded::<HostCommand>();
        let supports_floating = LinuxDesktopEnv::detect().capabilities().supports_floating_widget;

        let state_for_thread = Arc::clone(&shared_state);
        let event_tx_for_thread = event_tx.clone();
        let handle = thread::Builder::new()
            .name("linux-dbus-tray-host".to_string())
            .spawn(move || {
                run_linux_dbus_host(
                    state_for_thread,
                    event_tx_for_thread,
                    cmd_rx,
                    supports_floating,
                );
            })?;

        Ok(Self {
            shared_state,
            cmd_tx,
            event_tx,
            thread: Mutex::new(Some(handle)),
        })
    }

    pub fn update_state(&self, state: NativeHostState) {
        write_runtime_bar_state(&state);
        if let Ok(mut guard) = self.shared_state.lock() {
            *guard = state;
        }
        let _ = self.cmd_tx.try_send(HostCommand::UpdateState);
    }

    pub fn show_context_menu_at(&self, _x: i32, _y: i32, anchor: PanelAnchor) {
        // On Linux (especially Wayland), global popup menus outside SNI are compositor-controlled;
        // toggle the GPUI detail panel cleanly at the clicked anchor.
        let _ = self.event_tx.try_send(PlatformEvent::TogglePanel(anchor));
    }

    pub fn show_notification(&self, title: String, body: String, severity: NotificationSeverity) {
        let _ = self.cmd_tx.try_send(HostCommand::ShowNotification {
            title,
            body,
            severity,
        });
    }

    pub fn shutdown(&self) {
        let _ = self.cmd_tx.try_send(HostCommand::Shutdown);
        remove_runtime_bar_state();
        if let Ok(mut guard) = self.thread.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for LinuxPlatformHost {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_linux_dbus_host(
    shared_state: Arc<Mutex<NativeHostState>>,
    event_tx: async_channel::Sender<PlatformEvent>,
    cmd_rx: async_channel::Receiver<HostCommand>,
    supports_floating: bool,
) {
    zbus::block_on(async move {
        let revision = Arc::new(AtomicU32::new(1));
        let bus_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());

        let sni = StatusNotifierItemService::new(Arc::clone(&shared_state), event_tx.clone());
        let menu = DBusMenuService::new(
            Arc::clone(&shared_state),
            event_tx,
            Arc::clone(&revision),
            supports_floating,
        );

        let conn_res = zbus::connection::Builder::session()
            .name(bus_name.as_str())
            .serve_at(SNI_PATH, sni)
            .serve_at(MENU_PATH, menu)
            .build()
            .await;

        let conn = match conn_res {
            Ok(c) => {
                register_with_watcher(&c, &bus_name).await;
                Some(c)
            }
            Err(err) => {
                log::warn!(
                    "Linux session D-Bus unavailable ({err}); continuing without SNI tray host"
                );
                None
            }
        };

        while let Ok(cmd) = cmd_rx.recv().await {
            match cmd {
                HostCommand::UpdateState => {
                    let next_rev = revision.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                    if let Some(ref c) = conn {
                        if let Ok(st) = shared_state.lock().map(|g| g.clone()) {
                            emit_state_signals(c, &st, next_rev).await;
                        }
                    }
                }
                HostCommand::ShowNotification {
                    title,
                    body,
                    severity,
                } => {
                    if let Some(ref c) = conn {
                        send_dbus_notification(c, &title, &body, severity).await;
                    }
                }
                HostCommand::Shutdown => break,
            }
        }
    });
}
