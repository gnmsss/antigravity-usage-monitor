use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, Point, Size,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, point, px, size,
};
use platform::{NativeHostState, PanelAnchor, PlatformEvent, PlatformHost};
use usage_core::{
    AppPreferences, AppUpdateInfo, BridgeStatus, DEFAULT_RELEASES_PAGE_URL, ExternalSourceRecord,
    FamilyGuardHookStatus, FloatingWidgetMode, HubConnectionRuntimeState, HubDeployHint,
    HubRunMode, HubSettings, LiveProcessInfo, MonitorSnapshot, NotificationSeverity,
    SessionDetailsBuildResult, SpendPeriod, UpdateCheckResult, UpdatePhase,
};

use crate::ui::dashboard::{DASHBOARD_HEIGHT_DIP, DASHBOARD_WIDTH_DIP, DashboardWindowView};
use crate::ui::floating_widget::{FloatingWidgetView, floating_window_size_dip};
use crate::ui::panel::{
    MainPanelView, PANEL_EXPANDED_HEIGHT_DIP, PANEL_HEIGHT_DIP, PANEL_HUB_HEIGHT_DIP,
    PANEL_WIDTH_DIP,
};
use crate::ui::settings::{SETTINGS_HEIGHT_DIP, SETTINGS_WIDTH_DIP, SettingsTab, SettingsWindowView};
use crate::worker::{EngineWorker, WorkerMessage, WorkerUpdate};

/// Shared application state observed by the GPUI main panel, wide dashboard window,
/// floating widget, settings center window, and synchronized to the native Win32
/// taskbar dock + tray host.
pub struct AppState {
    pub snapshot: MonitorSnapshot,
    pub live_processes: Vec<LiveProcessInfo>,
    pub bridge_status: BridgeStatus,
    pub agy_binary_path: Option<PathBuf>,
    pub external_sources: Vec<ExternalSourceRecord>,
    pub sync_in_progress: bool,
    pub sync_status_message: Option<String>,
    pub source_status_message: Option<String>,
    pub dashboard_selected_session_id: Option<String>,
    pub loaded_session_details: Option<(String, SessionDetailsBuildResult)>,
    pub loading_session_id: Option<String>,
    pub prefs: AppPreferences,
    pub selected_period: SpendPeriod,
    pub settings_tab: SettingsTab,
    pub processes_expanded_override: Option<bool>,
    pub terminating_pids: HashSet<u32>,
    pub is_refreshing: bool,
    pub host: Arc<PlatformHost>,
    pub worker: Option<Arc<Mutex<EngineWorker>>>,
    pub panel_window: Option<AnyWindowHandle>,
    pub dashboard_window: Option<AnyWindowHandle>,
    pub floating_window: Option<AnyWindowHandle>,
    pub settings_window: Option<AnyWindowHandle>,
    pub last_panel_dismissed_at: Option<Instant>,
    pub panel_opening: bool,
    pub dashboard_opening: bool,
    pub floating_opening: bool,
    pub settings_opening: bool,
    pub screenshot_mode: bool,
    pub update_phase: UpdatePhase,
    pub available_update: Option<AppUpdateInfo>,
    pub update_status_text: Option<String>,
    pub update_notes_visible: bool,
    pub last_notified_update_version: Option<String>,
    pub hub_settings: HubSettings,
    pub hub_states: Vec<HubConnectionRuntimeState>,
    pub hub_guard_hook_status: FamilyGuardHookStatus,
    pub hub_status_message: Option<String>,
    pub hub_audit_open_id: Option<String>,
    pub hub_manual_url: String,
    pub hub_manual_token: String,
    pub hub_manual_email: String,
    pub hub_manual_expanded: bool,
}

impl AppState {
    pub fn new(
        host: Arc<PlatformHost>,
        worker: Option<Arc<Mutex<EngineWorker>>>,
        initial_prefs: AppPreferences,
        initial_snapshot: MonitorSnapshot,
    ) -> Self {
        Self {
            is_refreshing: worker.is_some() && initial_snapshot.revision == 0,
            snapshot: initial_snapshot,
            live_processes: Vec::new(),
            bridge_status: BridgeStatus::NotInstalled {
                existing_command: None,
            },
            agy_binary_path: platform::locate_agy_binary(),
            external_sources: Vec::new(),
            sync_in_progress: false,
            sync_status_message: None,
            source_status_message: None,
            dashboard_selected_session_id: None,
            loaded_session_details: None,
            loading_session_id: None,
            prefs: initial_prefs,
            selected_period: SpendPeriod::Week,
            settings_tab: SettingsTab::MenuBar,
            processes_expanded_override: None,
            terminating_pids: HashSet::new(),
            host,
            worker,
            panel_window: None,
            dashboard_window: None,
            floating_window: None,
            settings_window: None,
            last_panel_dismissed_at: None,
            panel_opening: false,
            dashboard_opening: false,
            floating_opening: false,
            settings_opening: false,
            screenshot_mode: false,
            update_phase: UpdatePhase::Idle,
            available_update: None,
            update_status_text: None,
            update_notes_visible: false,
            last_notified_update_version: None,
            hub_settings: HubSettings::default(),
            hub_states: Vec::new(),
            hub_guard_hook_status: FamilyGuardHookStatus::NotInstalled,
            hub_status_message: None,
            hub_audit_open_id: None,
            hub_manual_url: String::new(),
            hub_manual_token: String::new(),
            hub_manual_email: String::new(),
            hub_manual_expanded: false,
        }
    }

    pub fn native_host_state(&self) -> NativeHostState {
        NativeHostState {
            metrics: self.snapshot.taskbar_metrics_with_prefs(&self.prefs),
            taskbar_dock_enabled: self.prefs.taskbar_dock_enabled,
            taskbar_offset_px: self.prefs.taskbar_offset_px,
            floating_widget_enabled: self.prefs.floating_widget_enabled,
            floating_mode: self.prefs.floating_mode,
            floating_auto_hide: self.prefs.floating_auto_hide_on_edge,
            panel_visible: self.panel_window.is_some(),
            is_syncing: self.sync_in_progress || self.is_refreshing,
        }
    }

    pub fn sync_native_host(&self) {
        self.host.update_state(self.native_host_state());
    }

    pub fn persist_preferences(&self) {
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.update_preferences(self.prefs.clone());
            }
        }
    }

    pub fn apply_worker_message(&mut self, msg: WorkerMessage, cx: &mut Context<Self>) {
        match msg {
            WorkerMessage::FullUpdate(update) => self.apply_worker_update(*update, cx),
            WorkerMessage::SessionDetails {
                conversation_id,
                details,
            } => {
                if self.loading_session_id.as_deref() == Some(conversation_id.as_str()) {
                    self.loading_session_id = None;
                }
                self.loaded_session_details = Some((conversation_id, details));
                cx.notify();
            }
            WorkerMessage::HubStateUpdated {
                settings,
                states,
                guard_hook_status,
                status_message,
            } => {
                let prev_len = self.hub_states.len();
                self.hub_settings = settings;
                self.hub_states = states;
                if self.hub_states.len() > prev_len {
                    self.hub_manual_url.clear();
                    self.hub_manual_token.clear();
                    self.hub_manual_email.clear();
                    self.hub_manual_expanded = false;
                }
                self.hub_guard_hook_status = guard_hook_status;
                self.hub_status_message = status_message;
                cx.notify();
            }
        }
    }

    pub fn apply_worker_update(&mut self, update: WorkerUpdate, cx: &mut Context<Self>) {
        self.snapshot = update.snapshot;
        self.live_processes = update.live_processes;
        let live_set: HashSet<u32> = self.live_processes.iter().map(|p| p.pid).collect();
        self.terminating_pids.retain(|pid| live_set.contains(pid));
        self.bridge_status = update.bridge_status;
        self.agy_binary_path = update.agy_binary_path;
        self.external_sources = update.external_sources;
        self.sync_in_progress = update.sync_in_progress;
        self.sync_status_message = update.sync_status_message;
        self.source_status_message = update.source_status_message;
        self.is_refreshing = false;
        self.sync_native_host();

        for note in update.notifications {
            self.host
                .show_notification(note.title, note.body, note.severity);
        }

        cx.notify();
    }

    pub fn trigger_refresh(&mut self, force_rescan: bool, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            self.is_refreshing = true;
            if let Ok(guard) = worker.lock() {
                guard.request_refresh(force_rescan);
            }
            cx.notify();
        } else {
            let next_rev = self.snapshot.revision.wrapping_add(1);
            self.snapshot = MonitorSnapshot::demo_poc(next_rev);
            self.sync_native_host();
            cx.notify();
        }
    }

    pub fn trigger_official_quota_sync(&mut self, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            self.sync_in_progress = true;
            self.sync_status_message = Some("正在后台无感同步官方配额...".to_string());
            if let Ok(guard) = worker.lock() {
                guard.sync_official_quota_now();
            }
            cx.notify();
        }
    }

    pub fn install_statusline_bridge(&mut self, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.install_bridge();
            }
            cx.notify();
        }
    }

    pub fn uninstall_statusline_bridge(&mut self, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.uninstall_bridge();
            }
            cx.notify();
        }
    }

    pub fn toggle_external_source(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.toggle_external_source(id, enabled);
            }
            cx.notify();
        }
    }

    pub fn pick_and_add_external_source(&mut self, cx: &mut Context<Self>) {
        let Some(worker) = self.worker.clone() else {
            return;
        };
        self.source_status_message = Some("请在弹出的系统窗口中选择数据目录...".to_string());
        cx.notify();
        let _ = std::thread::Builder::new()
            .name("os-folder-picker".to_string())
            .spawn(move || {
                if let Some(path) =
                    platform::pick_folder_dialog("选择 Antigravity / 第三方客户端数据目录")
                {
                    if let Ok(guard) = worker.lock() {
                        guard.add_external_source_dir(path);
                    }
                }
            });
    }

    pub fn remove_external_source(&mut self, id: String, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.remove_external_source(id);
            }
            cx.notify();
        }
    }

    pub fn rescan_external_sources(&mut self, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.rescan_external_sources();
            }
            cx.notify();
        }
    }

    pub fn select_dashboard_session(
        &mut self,
        conversation_id: Option<String>,
        preload_requests: bool,
        cx: &mut Context<Self>,
    ) {
        self.dashboard_selected_session_id = conversation_id.clone();
        if preload_requests {
            if let Some(cid) = conversation_id {
                self.request_session_details(cid, cx);
                return;
            }
        }
        cx.notify();
    }

    pub fn request_session_details(&mut self, conversation_id: String, cx: &mut Context<Self>) {
        if conversation_id.trim().is_empty() {
            return;
        }
        let already_loaded = self
            .loaded_session_details
            .as_ref()
            .is_some_and(|(cid, _)| cid == &conversation_id);
        if !already_loaded {
            self.loading_session_id = Some(conversation_id.clone());
        }
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.load_session_requests(conversation_id);
            }
        }
        cx.notify();
    }

    pub fn terminate_process(&mut self, pid: u32, cx: &mut Context<Self>) {
        if !self.terminating_pids.insert(pid) {
            return;
        }
        let worker = self.worker.clone();
        let _ = std::thread::Builder::new()
            .name(format!("terminate-pid-{pid}"))
            .spawn(move || {
                let _ = platform::terminate_live_process(pid);
                std::thread::sleep(Duration::from_millis(250));
                if let Some(w) = worker {
                    if let Ok(guard) = w.lock() {
                        guard.request_refresh(false);
                    }
                }
            });
        cx.notify();
    }

    pub fn send_test_notification(&self) {
        let os_label = platform::desktop_capabilities().os_label;
        self.host.show_notification(
            "Antigravity Usage Monitor".to_string(),
            format!(
                "原生 {os_label} 通知通道正常，将在超安全线或检测到路由异常时提醒你。"
            ),
            NotificationSeverity::Info,
        );
    }

    pub fn mark_routing_alerts_read(&mut self, cx: &mut Context<Self>) {
        let keys = std::mem::take(&mut self.snapshot.routing_alerts.unread_event_keys);
        self.snapshot.routing_alerts.unread_hard_count = 0;
        self.snapshot.routing_alerts.unread_suspected_count = 0;
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.mark_routing_alerts_read(keys);
            }
        }
        cx.notify();
    }

    pub fn shutdown_background_services(&self) {
        if let Some(ref worker) = self.worker {
            if let Ok(mut guard) = worker.lock() {
                guard.shutdown();
            }
        }
        self.host.shutdown();
    }

    pub fn set_period(&mut self, period: SpendPeriod, cx: &mut Context<Self>) {
        if self.selected_period != period {
            self.selected_period = period;
            cx.notify();
        }
    }

    pub fn set_settings_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        if self.settings_tab != tab {
            self.settings_tab = tab;
            cx.notify();
        }
    }

    pub fn is_processes_expanded(&self) -> bool {
        self.processes_expanded_override
            .unwrap_or(self.prefs.processes_density == usage_core::SectionDensity::Detailed)
    }

    pub fn toggle_processes_expanded(&mut self, cx: &mut Context<Self>) -> bool {
        let next = !self.is_processes_expanded();
        self.processes_expanded_override = Some(next);
        cx.notify();
        next
    }

    pub fn mark_panel_closed(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        if self.panel_window == Some(handle) {
            self.panel_window = None;
            self.last_panel_dismissed_at = Some(Instant::now());
            self.sync_native_host();
            cx.notify();
        }
    }

    pub fn mark_floating_closed(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        if self.floating_window == Some(handle) {
            self.floating_window = None;
            cx.notify();
        }
    }

    pub fn mark_settings_closed(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        if self.settings_window == Some(handle) {
            self.settings_window = None;
            cx.notify();
        }
    }

    pub fn mark_dashboard_closed(&mut self, handle: AnyWindowHandle, cx: &mut Context<Self>) {
        if self.dashboard_window == Some(handle) {
            self.dashboard_window = None;
            cx.notify();
        }
    }

    pub fn is_update_dismissed(&self) -> bool {
        let Some(ref info) = self.available_update else {
            return false;
        };
        !self.prefs.dismissed_update_version.is_empty()
            && self.prefs.dismissed_update_version == info.version
    }

    pub fn visible_available_update(&self) -> Option<&AppUpdateInfo> {
        if self.is_update_dismissed() {
            None
        } else {
            self.available_update.as_ref()
        }
    }

    pub fn shows_settings_update_badge(&self) -> bool {
        self.visible_available_update().is_some()
    }

    pub fn toggle_update_notes(&mut self, cx: &mut Context<Self>) {
        self.update_notes_visible = !self.update_notes_visible;
        cx.notify();
    }

    pub fn dismiss_available_update(&mut self, cx: &mut Context<Self>) {
        if let Some(ref info) = self.available_update {
            let ver = info.version.clone();
            self.prefs.dismissed_update_version = ver.clone();
            self.update_status_text = Some(format!("已忽略 v{ver}，仍可随时更新"));
            self.persist_preferences();
            cx.notify();
        }
    }

    pub fn open_update_release_page(&self) {
        let url = self
            .available_update
            .as_ref()
            .map(|u| u.release_url.as_str())
            .unwrap_or(DEFAULT_RELEASES_PAGE_URL);
        let _ = platform::updater::open_url_in_browser(url);
    }

    pub fn toggle_hub_manual_expanded(&mut self, cx: &mut Context<Self>) {
        self.hub_manual_expanded = !self.hub_manual_expanded;
        cx.notify();
    }

    pub fn has_active_hub_cards(&self) -> bool {
        self.hub_settings.mode == HubRunMode::Connected
            && self
                .hub_states
                .iter()
                .any(|s| s.enabled && s.snapshot.is_some())
    }

    pub fn preferred_panel_height_dip(&self) -> f32 {
        if self.is_processes_expanded() {
            PANEL_EXPANDED_HEIGHT_DIP
        } else if self.has_active_hub_cards() {
            PANEL_HUB_HEIGHT_DIP
        } else {
            PANEL_HEIGHT_DIP
        }
    }

    pub fn set_hub_mode(&mut self, mode: HubRunMode, cx: &mut Context<Self>) {
        self.hub_settings.mode = mode;
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.set_hub_mode(mode);
            }
        } else {
            self.hub_status_message = Some(match mode {
                HubRunMode::Standalone => "已切换为单机纯本地模式（零联网上报）".to_string(),
                HubRunMode::Connected => "已切换为云同步模式（演示模式不发送网络请求）".to_string(),
            });
        }
        cx.notify();
    }

    pub fn set_hub_preferred_deploy(&mut self, deploy: HubDeployHint, cx: &mut Context<Self>) {
        self.hub_settings.preferred_deploy = deploy;
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.set_hub_preferred_deploy(deploy);
            }
        }
        cx.notify();
    }

    pub fn join_hub_invite(&mut self, raw_invite: String, cx: &mut Context<Self>) {
        let trimmed = raw_invite.trim().to_string();
        if trimmed.is_empty() {
            self.hub_status_message =
                Some("剪贴板为空，请先复制看板生成的邀请码（aum-hub://join?...）".to_string());
            cx.notify();
            return;
        }
        if let Some(ref worker) = self.worker {
            self.hub_status_message = Some("正在解析并验证邀请码…".to_string());
            if let Ok(guard) = worker.lock() {
                guard.join_hub_invite(trimmed);
            }
        } else {
            self.hub_status_message = Some("演示模式暂不连接真实 Hub 服务器".to_string());
        }
        cx.notify();
    }

    pub fn connect_hub_manual(&mut self, cx: &mut Context<Self>) {
        let url = self.hub_manual_url.trim().to_string();
        let token = self.hub_manual_token.trim().to_string();
        let email = self.hub_manual_email.trim().to_string();
        let deploy = self.hub_settings.preferred_deploy;
        if url.is_empty() || token.is_empty() {
            self.hub_status_message =
                Some("请先粘贴服务端网址（Cloudflare / VPS）和访问密钥 Token".to_string());
            cx.notify();
            return;
        }
        if let Some(ref worker) = self.worker {
            self.hub_status_message = Some(format!("正在测试连接 {url} …"));
            if let Ok(guard) = worker.lock() {
                guard.connect_hub_manual(url, token, deploy, email);
            }
        } else {
            self.hub_status_message = Some("演示模式暂不连接真实 Hub 服务器".to_string());
        }
        cx.notify();
    }

    pub fn toggle_hub_connection(&mut self, id: String, enabled: bool, cx: &mut Context<Self>) {
        if let Some(conn) = self.hub_settings.connections.iter_mut().find(|c| c.id == id) {
            conn.enabled = enabled;
        }
        if let Some(st) = self.hub_states.iter_mut().find(|s| s.connection_id == id) {
            st.enabled = enabled;
        }
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.toggle_hub_connection(id, enabled);
            }
        }
        cx.notify();
    }

    pub fn remove_hub_connection(&mut self, id: String, cx: &mut Context<Self>) {
        if self.hub_audit_open_id.as_deref() == Some(id.as_str()) {
            self.hub_audit_open_id = None;
        }
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.remove_hub_connection(id);
            }
        }
        cx.notify();
    }

    pub fn sync_hub_now(&mut self, connection_id: Option<String>, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            self.hub_status_message = Some("正在与私有 Hub 双向同步…".to_string());
            if let Ok(guard) = worker.lock() {
                guard.sync_hub_now(connection_id);
            }
        }
        cx.notify();
    }

    pub fn toggle_hub_audit_view(&mut self, connection_id: String, cx: &mut Context<Self>) {
        if self.hub_audit_open_id.as_deref() == Some(connection_id.as_str()) {
            self.hub_audit_open_id = None;
        } else {
            self.hub_audit_open_id = Some(connection_id);
        }
        cx.notify();
    }

    pub fn install_family_guard_hook(&mut self, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.install_family_guard_hook();
            }
        }
        cx.notify();
    }

    pub fn uninstall_family_guard_hook(&mut self, cx: &mut Context<Self>) {
        if let Some(ref worker) = self.worker {
            if let Ok(guard) = worker.lock() {
                guard.uninstall_family_guard_hook();
            }
        }
        cx.notify();
    }
}

pub fn handle_platform_event(state_entity: &Entity<AppState>, event: PlatformEvent, cx: &mut App) {
    match event {
        PlatformEvent::TogglePanel(anchor) => {
            toggle_panel_window(state_entity, anchor, cx);
        }
        PlatformEvent::RefreshNow => {
            state_entity.update(cx, |state, cx| {
                state.trigger_refresh(true, cx);
            });
        }
        PlatformEvent::SyncOfficialQuotaNow => {
            state_entity.update(cx, |state, cx| {
                state.trigger_official_quota_sync(cx);
            });
        }
        PlatformEvent::OpenDashboard => {
            open_dashboard_window(state_entity, None, cx);
        }
        PlatformEvent::OpenSettings => {
            open_settings_window(state_entity, cx);
        }
        PlatformEvent::ToggleTaskbarDock => {
            state_entity.update(cx, |state, cx| {
                state.prefs.taskbar_dock_enabled = !state.prefs.taskbar_dock_enabled;
                state.sync_native_host();
                state.persist_preferences();
                cx.notify();
            });
        }
        PlatformEvent::AdjustTaskbarOffset(delta) => {
            state_entity.update(cx, |state, cx| {
                state.prefs.adjust_taskbar_offset(delta);
                state.sync_native_host();
                state.persist_preferences();
                cx.notify();
            });
        }
        PlatformEvent::ResetTaskbarOffset => {
            state_entity.update(cx, |state, cx| {
                state.prefs.taskbar_offset_px = 0;
                state.sync_native_host();
                state.persist_preferences();
                cx.notify();
            });
        }
        PlatformEvent::ToggleFloatingWidget => {
            if !platform::desktop_capabilities().supports_floating_widget {
                return;
            }
            let now_enabled = state_entity.update(cx, |state, cx| {
                state.prefs.floating_widget_enabled = !state.prefs.floating_widget_enabled;
                state.sync_native_host();
                state.persist_preferences();
                cx.notify();
                state.prefs.floating_widget_enabled
            });
            sync_floating_window(state_entity, now_enabled, cx);
        }
        PlatformEvent::SetFloatingMode(mode) => {
            if !platform::desktop_capabilities().supports_floating_widget {
                return;
            }
            let changed = state_entity.update(cx, |state, cx| {
                let was_enabled = state.prefs.floating_widget_enabled;
                let changed = state.prefs.floating_mode != mode || !was_enabled;
                state.prefs.floating_mode = mode;
                state.prefs.floating_widget_enabled = true;
                state.sync_native_host();
                state.persist_preferences();
                cx.notify();
                changed
            });
            if changed {
                reconcile_floating_window_mode(state_entity, mode, cx);
            }
        }
        PlatformEvent::ToggleFloatingAutoHide => {
            state_entity.update(cx, |state, cx| {
                state.prefs.floating_auto_hide_on_edge = !state.prefs.floating_auto_hide_on_edge;
                state.sync_native_host();
                state.persist_preferences();
                cx.notify();
            });
        }
        PlatformEvent::QuitApp => {
            state_entity.read(cx).shutdown_background_services();
            cx.quit();
        }
    }
}

pub fn toggle_panel_window(state_entity: &Entity<AppState>, anchor: PanelAnchor, cx: &mut App) {
    let existing = state_entity.read(cx).panel_window;
    if let Some(handle) = existing {
        close_panel_window(state_entity, handle, cx);
        return;
    }

    if let Some(dismissed) = state_entity.read(cx).last_panel_dismissed_at {
        if dismissed.elapsed() < Duration::from_millis(350) {
            return;
        }
    }

    if state_entity.read(cx).panel_opening {
        return;
    }

    open_panel_window(state_entity, anchor, cx);
}

pub fn close_panel_window(state_entity: &Entity<AppState>, handle: AnyWindowHandle, cx: &mut App) {
    state_entity.update(cx, |state, cx| {
        state.mark_panel_closed(handle, cx);
    });
    if handle
        .update(cx, |_, window, _| {
            window.remove_window();
        })
        .is_err()
    {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, _| {
                window.remove_window();
            });
        });
    }
}

/// Closes the currently-borrowed GPUI panel window directly without triggering a re-entrant
/// `handle.update(...)` failure (used by blur-dismiss, Escape key, and the Hide button).
pub fn dismiss_current_panel_window(
    state_entity: &Entity<AppState>,
    window: &mut gpui::Window,
    cx: &mut App,
) {
    let handle = window.window_handle();
    state_entity.update(cx, |state, cx| {
        state.mark_panel_closed(handle, cx);
    });
    window.remove_window();
}

pub fn open_panel_window(state_entity: &Entity<AppState>, anchor: PanelAnchor, cx: &mut App) {
    let initial_height = state_entity.update(cx, |s, _| {
        s.panel_opening = true;
        s.preferred_panel_height_dip()
    });

    let state_for_view = state_entity.clone();
    let state_for_done = state_entity.clone();

    let make_popup_options = move || WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: Point::new(px(0.0), px(0.0)),
            size: Size::new(px(PANEL_WIDTH_DIP), px(initial_height)),
        })),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        app_id: Some("antigravity-usage-monitor".to_string()),
        ..Default::default()
    };

    #[cfg(target_os = "linux")]
    let options = if platform::desktop_capabilities().floating_uses_layer_shell {
        let mut opts = make_popup_options();
        opts.kind = WindowKind::LayerShell(gpui::layer_shell::LayerShellOptions {
            namespace: "antigravity-usage-monitor-panel".to_string(),
            layer: gpui::layer_shell::Layer::Overlay,
            anchor: gpui::layer_shell::Anchor::TOP | gpui::layer_shell::Anchor::RIGHT,
            exclusive_zone: None,
            exclusive_edge: None,
            margin: Some((px(10.0), px(14.0), px(0.0), px(0.0))),
            keyboard_interactivity: gpui::layer_shell::KeyboardInteractivity::OnDemand,
        });
        opts
    } else {
        make_popup_options()
    };
    #[cfg(not(target_os = "linux"))]
    let options = make_popup_options();

    cx.spawn(async move |cx| {
        #[cfg(target_os = "linux")]
        let open_res = {
            let st_first = state_for_view.clone();
            let first = cx
                .open_window(options, move |window, cx| {
                    cx.new(|cx| MainPanelView::new(st_first, anchor, window, cx))
                })
                .await;
            if first.is_ok() {
                first
            } else {
                cx.open_window(make_popup_options(), move |window, cx| {
                    cx.new(|cx| MainPanelView::new(state_for_view, anchor, window, cx))
                })
                .await
            }
        };
        #[cfg(not(target_os = "linux"))]
        let open_res = cx
            .open_window(options, move |window, cx| {
                cx.new(|cx| MainPanelView::new(state_for_view, anchor, window, cx))
            })
            .await;

        let _ = cx.update(|cx| {
            if let Ok(handle) = open_res {
                let panel_hwnd_raw = handle
                    .update(cx, |view, window, cx| {
                        let hwnd = view.apply_post_open_activation(window, cx);
                        window.activate_window();
                        hwnd
                    })
                    .ok()
                    .flatten();
                let any_handle: AnyWindowHandle = handle.into();
                state_for_done.update(cx, |state, cx| {
                    state.panel_opening = false;
                    state.panel_window = Some(any_handle);
                    state.sync_native_host();
                    cx.notify();
                });

                #[cfg(target_os = "windows")]
                if let Some(hwnd_raw) = panel_hwnd_raw {
                    spawn_windows_panel_blur_watcher(state_for_done.clone(), any_handle, hwnd_raw, cx);
                }
                #[cfg(not(target_os = "windows"))]
                let _ = panel_hwnd_raw;
            } else {
                state_for_done.update(cx, |state, cx| {
                    state.panel_opening = false;
                    cx.notify();
                });
            }
        });
    })
    .detach();
}

#[cfg(target_os = "windows")]
fn spawn_windows_panel_blur_watcher(
    state_entity: Entity<AppState>,
    panel_handle: AnyWindowHandle,
    hwnd_raw: isize,
    cx: &mut App,
) {
    use platform::windows::window_ext::{ForegroundState, window_foreground_state};

    cx.spawn(async move |cx| {
        let opened_at = Instant::now();
        let mut saw_foreground = false;
        let mut no_fg_ticks: u8 = 0;

        loop {
            cx.background_executor()
                .timer(Duration::from_millis(75))
                .await;

            let still_open =
                cx.update(|cx| state_entity.read(cx).panel_window == Some(panel_handle));
            if !still_open {
                break;
            }

            match window_foreground_state(hwnd_raw) {
                ForegroundState::ThisWindow => {
                    saw_foreground = true;
                    no_fg_ticks = 0;
                }
                ForegroundState::OtherWindow => {
                    no_fg_ticks = 0;
                    if saw_foreground || opened_at.elapsed() >= Duration::from_millis(350) {
                        cx.update(|cx| {
                            close_panel_window(&state_entity, panel_handle, cx);
                        });
                        break;
                    }
                }
                ForegroundState::NoForeground => {
                    no_fg_ticks = no_fg_ticks.saturating_add(1);
                    if (saw_foreground && no_fg_ticks >= 2)
                        || opened_at.elapsed() >= Duration::from_millis(500)
                    {
                        cx.update(|cx| {
                            close_panel_window(&state_entity, panel_handle, cx);
                        });
                        break;
                    }
                }
            }
        }
    })
    .detach();
}

pub fn open_dashboard_window(
    state_entity: &Entity<AppState>,
    focus_session_id: Option<String>,
    cx: &mut App,
) {
    if let Some(cid) = focus_session_id {
        state_entity.update(cx, |state, cx| {
            state.select_dashboard_session(Some(cid), true, cx);
        });
    }

    if let Some(existing) = state_entity.read(cx).dashboard_window {
        let _ = existing.update(cx, |_, window, _| {
            window.activate_window();
        });
        return;
    }
    if state_entity.read(cx).dashboard_opening {
        return;
    }

    state_entity.update(cx, |s, _| {
        s.dashboard_opening = true;
    });

    let state_for_view = state_entity.clone();
    let state_for_done = state_entity.clone();

    let bounds = Bounds::centered(
        None,
        size(px(DASHBOARD_WIDTH_DIP), px(DASHBOARD_HEIGHT_DIP)),
        cx,
    );

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("Antigravity Usage Monitor — 详情仪表盘".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        focus: true,
        show: true,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Opaque,
        app_id: Some("antigravity-usage-monitor.dashboard".to_string()),
        ..Default::default()
    };

    cx.spawn(async move |cx| {
        let open_res = cx
            .open_window(options, move |window, cx| {
                cx.new(|cx| DashboardWindowView::new(state_for_view, window, cx))
            })
            .await;

        let _ = cx.update(|cx| {
            state_for_done.update(cx, |state, cx| {
                state.dashboard_opening = false;
                if let Ok(handle) = open_res {
                    state.dashboard_window = Some(handle.into());
                }
                cx.notify();
            });
        });
    })
    .detach();
}

pub fn open_settings_window(state_entity: &Entity<AppState>, cx: &mut App) {
    if let Some(existing) = state_entity.read(cx).settings_window {
        let _ = existing.update(cx, |_, window, _| {
            window.activate_window();
        });
        return;
    }
    if state_entity.read(cx).settings_opening {
        return;
    }

    state_entity.update(cx, |s, _| {
        s.settings_opening = true;
    });

    let state_for_view = state_entity.clone();
    let state_for_done = state_entity.clone();

    let bounds = Bounds::centered(
        None,
        size(px(SETTINGS_WIDTH_DIP), px(SETTINGS_HEIGHT_DIP)),
        cx,
    );

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("Antigravity Usage Monitor — 设置".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        focus: true,
        show: true,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: false,
        is_minimizable: true,
        window_background: WindowBackgroundAppearance::Opaque,
        app_id: Some("antigravity-usage-monitor.settings".to_string()),
        ..Default::default()
    };

    cx.spawn(async move |cx| {
        let open_res = cx
            .open_window(options, move |window, cx| {
                cx.new(|cx| SettingsWindowView::new(state_for_view, window, cx))
            })
            .await;

        let _ = cx.update(|cx| {
            state_for_done.update(cx, |state, cx| {
                state.settings_opening = false;
                if let Ok(handle) = open_res {
                    state.settings_window = Some(handle.into());
                }
                cx.notify();
            });
        });
    })
    .detach();
}

pub fn sync_floating_window(state_entity: &Entity<AppState>, enabled: bool, cx: &mut App) {
    if !enabled {
        let existing = state_entity.read(cx).floating_window;
        if let Some(handle) = existing {
            state_entity.update(cx, |s, cx| s.mark_floating_closed(handle, cx));
            let _ = handle.update(cx, |_, window, _| {
                window.remove_window();
            });
        }
        return;
    }

    if state_entity.read(cx).floating_window.is_none()
        && !state_entity.read(cx).floating_opening
    {
        open_floating_window(state_entity, cx);
    }
}

pub fn reconcile_floating_window_mode(
    state_entity: &Entity<AppState>,
    mode: FloatingWidgetMode,
    cx: &mut App,
) {
    let (existing, metrics) = {
        let s = state_entity.read(cx);
        (
            s.floating_window,
            s.snapshot.taskbar_metrics_with_prefs(&s.prefs),
        )
    };
    if let Some(handle) = existing {
        let (w_dip, h_dip) = floating_window_size_dip(mode, &metrics);
        let _ = handle.update(cx, |_, window, _| {
            window.resize(size(px(w_dip), px(h_dip)));
            crate::ui::floating_widget::reposition_after_mode_switch(window, w_dip, h_dip);
        });
    } else if state_entity.read(cx).prefs.floating_widget_enabled {
        sync_floating_window(state_entity, true, cx);
    }
}

pub fn open_floating_window(state_entity: &Entity<AppState>, cx: &mut App) {
    let caps = platform::desktop_capabilities();
    if !caps.supports_floating_widget {
        return;
    }

    let (mode, metrics, snap_edge) = {
        let s = state_entity.read(cx);
        (
            s.prefs.floating_mode,
            s.snapshot.taskbar_metrics_with_prefs(&s.prefs),
            s.prefs.floating_snap_edge,
        )
    };
    let (w_dip, h_dip) = floating_window_size_dip(mode, &metrics);

    state_entity.update(cx, |s, _| {
        s.floating_opening = true;
    });

    let state_for_view = state_entity.clone();
    let state_for_done = state_entity.clone();

    let make_popup_options = move || WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(w_dip), px(h_dip)),
        })),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("antigravity-usage-monitor.floating".to_string()),
        ..Default::default()
    };

    #[cfg(target_os = "linux")]
    let options = if caps.floating_uses_layer_shell {
        let anchor = match snap_edge {
            usage_core::SnapEdge::Left => gpui::layer_shell::Anchor::LEFT,
            usage_core::SnapEdge::Top => gpui::layer_shell::Anchor::TOP,
            usage_core::SnapEdge::Right | usage_core::SnapEdge::None => {
                gpui::layer_shell::Anchor::RIGHT
            }
        };
        let mut opts = make_popup_options();
        opts.kind = WindowKind::LayerShell(gpui::layer_shell::LayerShellOptions {
            namespace: "antigravity-usage-monitor-floating".to_string(),
            layer: gpui::layer_shell::Layer::Overlay,
            anchor,
            exclusive_zone: None,
            exclusive_edge: None,
            margin: Some((px(12.0), px(12.0), px(12.0), px(12.0))),
            keyboard_interactivity: gpui::layer_shell::KeyboardInteractivity::None,
        });
        opts
    } else {
        make_popup_options()
    };
    #[cfg(not(target_os = "linux"))]
    let options = {
        let _ = snap_edge;
        make_popup_options()
    };

    cx.spawn(async move |cx| {
        #[cfg(target_os = "linux")]
        let open_res = {
            let st_first = state_for_view.clone();
            let first = cx
                .open_window(options, move |window, cx| {
                    cx.new(|cx| FloatingWidgetView::new(st_first, window, cx))
                })
                .await;
            if first.is_ok() {
                first
            } else {
                cx.open_window(make_popup_options(), move |window, cx| {
                    cx.new(|cx| FloatingWidgetView::new(state_for_view, window, cx))
                })
                .await
            }
        };
        #[cfg(not(target_os = "linux"))]
        let open_res = cx
            .open_window(options, move |window, cx| {
                cx.new(|cx| FloatingWidgetView::new(state_for_view, window, cx))
            })
            .await;

        let _ = cx.update(|cx| {
            if let Ok(handle) = open_res {
                let still_enabled = state_for_done.read(cx).prefs.floating_widget_enabled;
                if !still_enabled {
                    let _ = handle.update(cx, |_, window, _| {
                        window.remove_window();
                    });
                    state_for_done.update(cx, |state, cx| {
                        state.floating_opening = false;
                        cx.notify();
                    });
                    return;
                }
                let _ = handle.update(cx, |view, window, cx| {
                    view.apply_post_open_window_style(window, cx);
                    window.refresh();
                });
                let any_handle: AnyWindowHandle = handle.into();
                state_for_done.update(cx, |state, cx| {
                    state.floating_opening = false;
                    state.floating_window = Some(any_handle);
                    cx.notify();
                });
            } else {
                state_for_done.update(cx, |state, cx| {
                    state.floating_opening = false;
                    cx.notify();
                });
            }
        });
    })
    .detach();
}

enum UpdateInstallStreamEvent {
    Progress(f32),
    Installing,
    ReadyToQuit,
    Failed(String),
}

pub fn check_for_updates(state_entity: &Entity<AppState>, manual: bool, cx: &mut App) {
    let can_start = state_entity.update(cx, |s, cx| {
        if s.update_phase.is_busy() {
            return false;
        }
        if manual || matches!(s.update_phase, UpdatePhase::Idle) {
            s.update_phase = UpdatePhase::Checking;
        }
        if manual {
            s.update_status_text = Some("正在检查 GitHub 最新版本…".to_string());
        }
        cx.notify();
        true
    });
    if !can_start {
        return;
    }

    let state_for_done = state_entity.clone();
    let (tx, rx) = async_channel::bounded::<UpdateCheckResult>(1);
    let _ = std::thread::Builder::new()
        .name("aum-update-check".to_string())
        .spawn(move || {
            let res = platform::updater::check_latest_release();
            let _ = tx.send_blocking(res);
        });

    cx.spawn(async move |cx| {
        let Ok(result) = rx.recv().await else {
            return;
        };
        let _ = cx.update(|cx| {
            state_for_done.update(cx, |s, cx| {
                match result {
                    UpdateCheckResult::UpdateAvailable(info) => {
                        let ver = info.version.clone();
                        if manual && !s.prefs.dismissed_update_version.is_empty() {
                            s.prefs.dismissed_update_version.clear();
                            s.persist_preferences();
                        }
                        s.available_update = Some(info.clone());
                        s.update_phase = UpdatePhase::Available(info);
                        let dismissed = s.is_update_dismissed();
                        s.update_status_text = Some(if dismissed {
                            format!("已忽略 v{ver}，仍可随时更新")
                        } else {
                            format!("发现新版本 v{ver}")
                        });
                        if !dismissed
                            && s.last_notified_update_version.as_deref() != Some(ver.as_str())
                        {
                            s.last_notified_update_version = Some(ver.clone());
                            s.host.show_notification(
                                "发现新版本可用".to_string(),
                                format!(
                                    "Antigravity Usage Monitor v{ver} 已发布，可在设置中心一键更新。"
                                ),
                                NotificationSeverity::Info,
                            );
                        }
                    }
                    UpdateCheckResult::UpToDate { current } => {
                        s.available_update = None;
                        s.update_phase = UpdatePhase::UpToDate {
                            current: current.clone(),
                        };
                        if manual {
                            s.update_status_text = Some(format!("已是最新版本 (v{current})"));
                        }
                    }
                    UpdateCheckResult::Failed(reason) => {
                        if manual {
                            s.update_phase = UpdatePhase::Failed(reason.clone());
                            s.update_status_text = Some(format!("检查失败：{reason}"));
                        } else if s.available_update.is_none() {
                            s.update_phase = UpdatePhase::Idle;
                        }
                    }
                }
                cx.notify();
            });
        });
    })
    .detach();
}

pub fn install_available_update(state_entity: &Entity<AppState>, cx: &mut App) {
    let maybe_info = state_entity.update(cx, |s, cx| {
        if s.update_phase.is_busy() {
            return None;
        }
        let info = s.available_update.clone()?;
        if !info.install_kind.supports_in_place_install() || info.download_url.is_none() {
            let msg = match &info.install_kind {
                usage_core::UpdateInstallKind::ExternalManaged { hint_zh, .. } => hint_zh.clone(),
                _ => "当前构建不支持原地自动安装，已在浏览器打开发布页面".to_string(),
            };
            s.update_phase = UpdatePhase::Failed(msg.clone());
            s.update_status_text = Some(msg);
            s.open_update_release_page();
            cx.notify();
            return None;
        }
        let ver = info.version.clone();
        s.update_phase = UpdatePhase::Downloading {
            version: ver.clone(),
            progress: 0.0,
        };
        s.update_status_text = Some(format!("正在下载 v{ver}…"));
        cx.notify();
        Some(info)
    });

    let Some(info) = maybe_info else {
        return;
    };

    let version = info.version.clone();
    let (tx, rx) = async_channel::unbounded::<UpdateInstallStreamEvent>();
    let _ = std::thread::Builder::new()
        .name("aum-update-install".to_string())
        .spawn(move || {
            let tx_prog = tx.clone();
            let tx_inst = tx.clone();
            let result = platform::updater::download_verify_and_launch_update(
                &info,
                move |frac| {
                    let _ = tx_prog.send_blocking(UpdateInstallStreamEvent::Progress(frac));
                },
                move || {
                    let _ = tx_inst.send_blocking(UpdateInstallStreamEvent::Installing);
                },
            );
            match result {
                Ok(()) => {
                    let _ = tx.send_blocking(UpdateInstallStreamEvent::ReadyToQuit);
                }
                Err(err) => {
                    let _ = tx.send_blocking(UpdateInstallStreamEvent::Failed(err));
                }
            }
        });

    let state_for_stream = state_entity.clone();
    cx.spawn(async move |cx| {
        while let Ok(ev) = rx.recv().await {
            let should_quit = cx
                .update(|cx| match ev {
                    UpdateInstallStreamEvent::Progress(frac) => {
                        let clamped = frac.clamp(0.0, 1.0);
                        let pct = (clamped * 100.0).round() as i32;
                        state_for_stream.update(cx, |s, cx| {
                            s.update_phase = UpdatePhase::Downloading {
                                version: version.clone(),
                                progress: clamped,
                            };
                            s.update_status_text =
                                Some(format!("正在下载 v{version} ({pct}%)"));
                            cx.notify();
                        });
                        false
                    }
                    UpdateInstallStreamEvent::Installing => {
                        state_for_stream.update(cx, |s, cx| {
                            s.update_phase = UpdatePhase::Installing {
                                version: version.clone(),
                            };
                            s.update_status_text =
                                Some(format!("SHA-256 校验通过，正在安装 v{version} 并重启…"));
                            cx.notify();
                        });
                        false
                    }
                    UpdateInstallStreamEvent::ReadyToQuit => {
                        state_for_stream.read(cx).shutdown_background_services();
                        cx.quit();
                        true
                    }
                    UpdateInstallStreamEvent::Failed(err) => {
                        state_for_stream.update(cx, |s, cx| {
                            s.update_phase = UpdatePhase::Failed(err.clone());
                            s.update_status_text = Some(format!("更新失败：{err}"));
                            cx.notify();
                        });
                        false
                    }
                });
            if should_quit {
                break;
            }
        }
    })
    .detach();
}
