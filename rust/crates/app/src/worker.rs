use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::Utc;
use usage_core::{
    AppPreferences, BridgeStatus, DashboardReport, EngineOptions, ExternalSourceRecord,
    ExternalSourceStore, FamilyGuardHookInstaller, FamilyGuardHookStatus, HubConnectionConfig,
    HubConnectionRuntimeState, HubDeployHint, HubGroupSnapshot, HubGuardCacheEntry,
    HubGuardCacheStore, HubRunMode, HubSettings, HubSettingsStore, LiveProcessInfo,
    MonitorSnapshot, NotificationEvaluator, NotificationEvent, PreferencesStore,
    SessionDetailsBuildResult, SilentSyncOutcome, StatusLineBridgeInstaller, UsageMonitorEngine,
    account_matches_bound_email, build_hub_sync_request, default_cli_config_dir,
    discover_known_sources, parse_invite_code, to_monitor_snapshot, validate_hub_server_url,
};
use usage_core::fs_safe::fnv1a64;

const AUTO_QUOTA_SYNC_COOLDOWN: Duration = Duration::from_secs(5 * 60);
const HUB_SYNC_MIN_DEBOUNCE: Duration = Duration::from_secs(60);
const HUB_SYNC_HEARTBEAT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone)]
pub enum WorkerMessage {
    FullUpdate(Box<WorkerUpdate>),
    SessionDetails {
        conversation_id: String,
        details: SessionDetailsBuildResult,
    },
    HubStateUpdated {
        settings: HubSettings,
        states: Vec<HubConnectionRuntimeState>,
        guard_hook_status: FamilyGuardHookStatus,
        status_message: Option<String>,
    },
}

#[derive(Debug, Clone)]
pub struct WorkerUpdate {
    pub snapshot: MonitorSnapshot,
    pub live_processes: Vec<LiveProcessInfo>,
    pub bridge_status: BridgeStatus,
    pub agy_binary_path: Option<PathBuf>,
    pub external_sources: Vec<ExternalSourceRecord>,
    pub sync_in_progress: bool,
    pub sync_status_message: Option<String>,
    pub source_status_message: Option<String>,
    pub notifications: Vec<NotificationEvent>,
}

#[derive(Debug)]
enum WorkerCommand {
    Refresh { force_rescan: bool },
    UpdatePreferences(AppPreferences),
    MarkRoutingAlertsRead { keys: Vec<String> },
    SyncOfficialQuotaNow,
    SyncCompleted { message: String },
    InstallBridge,
    UninstallBridge,
    ToggleExternalSource { id: String, enabled: bool },
    AddExternalSourceDir { path: PathBuf },
    RemoveExternalSource { id: String },
    RescanExternalSources,
    LoadSessionRequests { conversation_id: String },
    SetHubMode(HubRunMode),
    SetHubPreferredDeploy(HubDeployHint),
    JoinHubInvite { raw_invite: String },
    ConnectHubManual {
        server_url: String,
        token: String,
        deploy_hint: HubDeployHint,
        bound_email: String,
    },
    ToggleHubConnection { id: String, enabled: bool },
    RemoveHubConnection { id: String },
    SyncHubNow { connection_id: Option<String> },
    InstallFamilyGuardHook,
    UninstallFamilyGuardHook,
    HubSyncResult {
        connection_id: String,
        fingerprint: u64,
        result: Result<(HubGroupSnapshot, String), String>,
    },
    HubConnectResult {
        result: Result<(HubConnectionConfig, Option<HubGroupSnapshot>), String>,
    },
    Shutdown,
}

/// Owns `UsageMonitorEngine`, `PreferencesStore`, `ExternalSourceStore`, `NotificationEvaluator`,
/// and `StatusLineBridgeInstaller` on a dedicated background thread so disk/SQLite/ConPTY work
/// never blocks GPUI rendering.
pub struct EngineWorker {
    cmd_tx: Sender<WorkerCommand>,
    join: Option<JoinHandle<()>>,
}

impl EngineWorker {
    pub fn spawn(
        options: EngineOptions,
        initial_prefs: AppPreferences,
        auto_sync_allowed: bool,
        update_tx: async_channel::Sender<WorkerMessage>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
        let cmd_tx_internal = cmd_tx.clone();

        let join = thread::Builder::new()
            .name("usage-core-worker".to_string())
            .spawn(move || {
                let mut opts = options;
                opts.billing_day = initial_prefs.billing_day;
                let mut engine = UsageMonitorEngine::new(opts);
                let mut prefs = initial_prefs;
                let prefs_store = PreferencesStore::new(engine.paths.preferences_path.clone());
                let mut hub_store = HubSettingsStore::new(engine.paths.hub_settings_path.clone());
                let mut guard_store =
                    HubGuardCacheStore::new(engine.paths.hub_guard_cache_path.clone());
                let mut hub_settings = hub_store.load();
                let mut hub_states: HashMap<String, HubConnectionRuntimeState> = HashMap::new();
                let mut hub_sync_meta: HashMap<String, (u64, Instant)> = HashMap::new();
                let hub_sync_busy = Arc::new(AtomicBool::new(false));
                let device_id = platform::hub_sync::stable_device_id();
                let mut last_report_cache: Option<DashboardReport> = None;
                let mut last_hub_message: Option<String> = None;
                let mut ext_store = ExternalSourceStore::new(engine.paths.sources_path.clone());
                let mut notif_eval = NotificationEvaluator::default();

                let app_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("antigravity-usage-monitor.exe"));
                let cli_dir = default_cli_config_dir(&engine.paths.home_dir);
                let bridge_installer = StatusLineBridgeInstaller::new(cli_dir.clone(), app_exe.clone());
                let guard_installer =
                    FamilyGuardHookInstaller::new(&engine.paths.home_dir, app_exe.clone());

                let sync_running = Arc::new(AtomicBool::new(false));
                let mut last_auto_sync_at: Option<Instant> = None;
                let mut last_sync_message: Option<String> = None;
                let mut last_source_message: Option<String> = None;
                let mut revision: u64 = 0;

                // Seed discovered sources (e.g., T3 Code) into ExternalSourceStore once at startup
                // so the Settings UI displays them cleanly with enable/disable toggles.
                let register_discovered_into_store =
                    |engine: &UsageMonitorEngine, ext_store: &mut ExternalSourceStore, now_ms: i64| {
                        let mut excluded = Vec::new();
                        if let Some(p) = engine.paths.brain_dir.parent() {
                            excluded.push(p.to_path_buf());
                        }
                        if let Some(ref cli_b) = engine.paths.cli_brain_dir {
                            if let Some(p) = cli_b.parent() {
                                excluded.push(p.to_path_buf());
                            }
                        }
                        for found in discover_known_sources(&engine.paths.home_dir, &excluded) {
                            let _ = ext_store.register_discovered(
                                &found.root_path,
                                &found.label,
                                &found.discovered_by,
                                now_ms,
                            );
                        }
                    };

                let spawn_silent_sync = |sync_running: &Arc<AtomicBool>,
                                         snapshot_path: PathBuf,
                                         settings_path: PathBuf,
                                         exe: PathBuf,
                                         tx: Sender<WorkerCommand>|
                 -> bool {
                    if sync_running
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        return false;
                    }
                    let flag = Arc::clone(sync_running);
                    let _ = thread::Builder::new()
                        .name("agy-silent-sync".to_string())
                        .spawn(move || {
                            let outcome = platform::run_silent_agy_sync(
                                &snapshot_path,
                                &settings_path,
                                &exe,
                                Duration::from_secs(14),
                            );
                            flag.store(false, Ordering::SeqCst);
                            let msg = match outcome {
                                SilentSyncOutcome::Synced => "官方配额已完成后台静默同步".to_string(),
                                SilentSyncOutcome::AuthRequired => {
                                    "agy CLI 尚未登录，请在终端运行 agy login".to_string()
                                }
                                SilentSyncOutcome::CliNotFound => {
                                    "未检测到 agy CLI，请先安装 Antigravity CLI".to_string()
                                }
                                SilentSyncOutcome::Failed(reason) => reason,
                            };
                            let _ = tx.send(WorkerCommand::SyncCompleted { message: msg });
                        });
                    true
                };

                let emit_hub_state = |hub_settings: &HubSettings,
                                      hub_states: &mut HashMap<String, HubConnectionRuntimeState>,
                                      guard_installer: &FamilyGuardHookInstaller,
                                      last_hub_message: &Option<String>,
                                      update_tx: &async_channel::Sender<WorkerMessage>| {
                    let mut ordered = Vec::with_capacity(hub_settings.connections.len());
                    for conn in &hub_settings.connections {
                        let st = hub_states
                            .entry(conn.id.clone())
                            .or_insert_with(|| HubConnectionRuntimeState {
                                connection_id: conn.id.clone(),
                                group_name: conn.group_name.clone(),
                                server_url: conn.server_url.clone(),
                                deploy_hint: conn.deploy_hint,
                                pool_mode: conn.pool_mode,
                                member_name: conn.member_name.clone(),
                                bound_email: conn.bound_email.clone(),
                                enabled: conn.enabled,
                                last_sync_at_ms: None,
                                last_error: None,
                                email_mismatch_paused: false,
                                last_payload_json: None,
                                snapshot: None,
                            });
                        st.group_name = conn.group_name.clone();
                        st.server_url = conn.server_url.clone();
                        st.deploy_hint = conn.deploy_hint;
                        st.pool_mode = conn.pool_mode;
                        st.member_name = conn.member_name.clone();
                        st.bound_email = conn.bound_email.clone();
                        st.enabled = conn.enabled;
                        ordered.push(st.clone());
                    }
                    let valid_ids: std::collections::HashSet<&str> = hub_settings
                        .connections
                        .iter()
                        .map(|c| c.id.as_str())
                        .collect();
                    hub_states.retain(|id, _| valid_ids.contains(id.as_str()));
                    let _ = update_tx.send_blocking(WorkerMessage::HubStateUpdated {
                        settings: hub_settings.clone(),
                        states: ordered,
                        guard_hook_status: guard_installer.status(),
                        status_message: last_hub_message.clone(),
                    });
                };

                #[derive(Debug, Clone, Copy, PartialEq, Eq)]
                enum HubSyncDispatchOutcome {
                    Dispatched(usize),
                    Standalone,
                    NoReport,
                    NoEnabledConnections,
                    SkippedEmailMismatch,
                    Busy,
                    Debounced,
                }

                let maybe_dispatch_hub_sync = |hub_settings: &HubSettings,
                                               hub_states: &mut HashMap<String, HubConnectionRuntimeState>,
                                               hub_sync_meta: &HashMap<String, (u64, Instant)>,
                                               hub_sync_busy: &Arc<AtomicBool>,
                                               report: Option<&DashboardReport>,
                                               device_id: &str,
                                               force_target: Option<&str>,
                                               force_all: bool,
                                               tx: &Sender<WorkerCommand>|
                 -> HubSyncDispatchOutcome {
                    if hub_settings.mode != HubRunMode::Connected {
                        return HubSyncDispatchOutcome::Standalone;
                    }
                    let Some(report) = report else {
                        return HubSyncDispatchOutcome::NoReport;
                    };
                    let now_ms = Utc::now().timestamp_millis();
                    let req = build_hub_sync_request(
                        &report.hub_daily_buckets,
                        &report.official_quota,
                        device_id,
                        now_ms,
                    );
                    let fp = req.content_fingerprint();
                    let current_email = report.official_quota.email.as_deref();

                    let mut tasks: Vec<HubConnectionConfig> = Vec::new();
                    let mut matched_enabled = 0usize;
                    let mut skipped_mismatch = 0usize;
                    for conn in &hub_settings.connections {
                        if !conn.enabled {
                            continue;
                        }
                        if let Some(target_id) = force_target {
                            if conn.id != target_id {
                                continue;
                            }
                        }
                        matched_enabled += 1;
                        let email_ok = account_matches_bound_email(&conn.bound_email, current_email);
                        if let Some(st) = hub_states.get_mut(&conn.id) {
                            st.email_mismatch_paused = !email_ok;
                        }
                        if !email_ok {
                            skipped_mismatch += 1;
                            continue;
                        }
                        let forced = force_all || force_target.is_some();
                        if !forced {
                            if let Some(&(prev_fp, prev_at)) = hub_sync_meta.get(&conn.id) {
                                let elapsed = prev_at.elapsed();
                                if elapsed < HUB_SYNC_MIN_DEBOUNCE {
                                    continue;
                                }
                                if prev_fp == fp && elapsed < HUB_SYNC_HEARTBEAT {
                                    continue;
                                }
                            }
                        }
                        tasks.push(conn.clone());
                    }

                    if tasks.is_empty() {
                        if matched_enabled == 0 {
                            return HubSyncDispatchOutcome::NoEnabledConnections;
                        }
                        if skipped_mismatch == matched_enabled {
                            return HubSyncDispatchOutcome::SkippedEmailMismatch;
                        }
                        return HubSyncDispatchOutcome::Debounced;
                    }
                    if hub_sync_busy
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                    {
                        return HubSyncDispatchOutcome::Busy;
                    }
                    let task_count = tasks.len();
                    let busy_flag = Arc::clone(hub_sync_busy);
                    let tx_bg = tx.clone();
                    let _ = thread::Builder::new()
                        .name("aum-hub-sync".to_string())
                        .spawn(move || {
                            for conn in tasks {
                                let res = platform::hub_sync::sync_hub_connection(&conn, &req);
                                let _ = tx_bg.send(WorkerCommand::HubSyncResult {
                                    connection_id: conn.id,
                                    fingerprint: fp,
                                    result: res,
                                });
                            }
                            busy_flag.store(false, Ordering::SeqCst);
                        });
                    HubSyncDispatchOutcome::Dispatched(task_count)
                };

                let emit_snapshot = |engine: &mut UsageMonitorEngine,
                                     ext_store: &mut ExternalSourceStore,
                                     notif_eval: &mut NotificationEvaluator,
                                     prefs: &AppPreferences,
                                     bridge_installer: &StatusLineBridgeInstaller,
                                     sync_running: &Arc<AtomicBool>,
                                     last_sync_message: &Option<String>,
                                     last_source_message: &Option<String>,
                                     revision: &mut u64,
                                     force_rescan: bool,
                                     last_report_cache: &mut Option<DashboardReport>,
                                     update_tx: &async_channel::Sender<WorkerMessage>|
                 -> (bool, bool) {
                    *revision = revision.wrapping_add(1);
                    let now_ms = Utc::now().timestamp_millis();
                    let report = engine.refresh(now_ms, force_rescan);
                    let has_snap = report.official_quota.has_snapshot;
                    let is_stale = report.official_quota.is_stale;
                    let notifications = notif_eval.evaluate(&report, prefs);
                    let snapshot = to_monitor_snapshot(&report, *revision);
                    *last_report_cache = Some(report);
                    let live_processes = platform::scan_live_processes();
                    let bridge_status = bridge_installer.status();
                    let agy_binary_path = platform::locate_agy_binary();
                    let external_sources = ext_store.list(now_ms);

                    let _ = update_tx.send_blocking(WorkerMessage::FullUpdate(Box::new(
                        WorkerUpdate {
                            snapshot,
                            live_processes,
                            bridge_status,
                            agy_binary_path,
                            external_sources,
                            sync_in_progress: sync_running.load(Ordering::SeqCst),
                            sync_status_message: last_sync_message.clone(),
                            source_status_message: last_source_message.clone(),
                            notifications,
                        },
                    )));
                    (has_snap, is_stale)
                };

                let now_ms = Utc::now().timestamp_millis();
                register_discovered_into_store(&engine, &mut ext_store, now_ms);

                // Initial immediate scan
                let (has_snap, is_stale) = emit_snapshot(
                    &mut engine,
                    &mut ext_store,
                    &mut notif_eval,
                    &prefs,
                    &bridge_installer,
                    &sync_running,
                    &last_sync_message,
                    &last_source_message,
                    &mut revision,
                    false,
                    &mut last_report_cache,
                    &update_tx,
                );
                emit_hub_state(
                    &hub_settings,
                    &mut hub_states,
                    &guard_installer,
                    &last_hub_message,
                    &update_tx,
                );
                maybe_dispatch_hub_sync(
                    &hub_settings,
                    &mut hub_states,
                    &hub_sync_meta,
                    &hub_sync_busy,
                    last_report_cache.as_ref(),
                    &device_id,
                    None,
                    false,
                    &cmd_tx_internal,
                );

                // Trigger initial silent official quota sync if enabled & snapshot missing/stale.
                if auto_sync_allowed
                    && prefs.auto_sync_official_quota
                    && (!has_snap || is_stale)
                    && platform::locate_agy_binary().is_some()
                {
                    last_auto_sync_at = Some(Instant::now());
                    if spawn_silent_sync(
                        &sync_running,
                        engine.paths.snapshot_path.clone(),
                        bridge_installer.settings_path(),
                        app_exe.clone(),
                        cmd_tx_internal.clone(),
                    ) {
                        last_sync_message = Some("正在后台无感同步官方配额...".to_string());
                        let _ = emit_snapshot(
                            &mut engine,
                            &mut ext_store,
                            &mut notif_eval,
                            &prefs,
                            &bridge_installer,
                            &sync_running,
                            &last_sync_message,
                            &last_source_message,
                            &mut revision,
                            false,
                            &mut last_report_cache,
                            &update_tx,
                        );
                    }
                }

                loop {
                    let refresh_interval =
                        Duration::from_secs(prefs.refresh_interval_seconds.clamp(10, 300) as u64);
                    match cmd_rx.recv_timeout(refresh_interval) {
                        Ok(WorkerCommand::Refresh { force_rescan }) => {
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                force_rescan,
                                &mut last_report_cache,
                                &update_tx,
                            );
                            maybe_dispatch_hub_sync(
                                &hub_settings,
                                &mut hub_states,
                                &hub_sync_meta,
                                &hub_sync_busy,
                                last_report_cache.as_ref(),
                                &device_id,
                                None,
                                force_rescan,
                                &cmd_tx_internal,
                            );
                        }
                        Ok(WorkerCommand::UpdatePreferences(next_prefs)) => {
                            let billing_changed = prefs.billing_day != next_prefs.billing_day;
                            let autostart_changed =
                                prefs.launch_at_login != next_prefs.launch_at_login;
                            prefs = next_prefs;
                            let _ = prefs_store.save(&prefs);
                            if autostart_changed {
                                let _ = platform::set_autostart_enabled(
                                    prefs.launch_at_login,
                                    &app_exe,
                                );
                            }
                            if billing_changed {
                                engine.set_billing_day(prefs.billing_day);
                                let _ = emit_snapshot(
                                    &mut engine,
                                    &mut ext_store,
                                    &mut notif_eval,
                                    &prefs,
                                    &bridge_installer,
                                    &sync_running,
                                    &last_sync_message,
                                    &last_source_message,
                                    &mut revision,
                                    false,
                                    &mut last_report_cache,
                                    &update_tx,
                                );
                            }
                        }
                        Ok(WorkerCommand::MarkRoutingAlertsRead { keys }) => {
                            let now_ms = Utc::now().timestamp_millis();
                            engine.mark_routing_alerts_read(&keys, now_ms);
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                false,
                                &mut last_report_cache,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::SyncOfficialQuotaNow) => {
                            last_auto_sync_at = Some(Instant::now());
                            if spawn_silent_sync(
                                &sync_running,
                                engine.paths.snapshot_path.clone(),
                                bridge_installer.settings_path(),
                                app_exe.clone(),
                                cmd_tx_internal.clone(),
                            ) {
                                last_sync_message = Some("正在后台静默同步官方配额...".to_string());
                                let _ = emit_snapshot(
                                    &mut engine,
                                    &mut ext_store,
                                    &mut notif_eval,
                                    &prefs,
                                    &bridge_installer,
                                    &sync_running,
                                    &last_sync_message,
                                    &last_source_message,
                                    &mut revision,
                                    false,
                                    &mut last_report_cache,
                                    &update_tx,
                                );
                            }
                        }
                        Ok(WorkerCommand::SyncCompleted { message }) => {
                            last_sync_message = Some(message);
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                false,
                                &mut last_report_cache,
                                &update_tx,
                            );
                            maybe_dispatch_hub_sync(
                                &hub_settings,
                                &mut hub_states,
                                &hub_sync_meta,
                                &hub_sync_busy,
                                last_report_cache.as_ref(),
                                &device_id,
                                None,
                                false,
                                &cmd_tx_internal,
                            );
                        }
                        Ok(WorkerCommand::InstallBridge) => {
                            match bridge_installer.install() {
                                Ok(BridgeStatus::InstalledDirect) => {
                                    last_sync_message =
                                        Some("已安装官方 statusLine 桥接（已自动备份原配置）".to_string());
                                }
                                Ok(BridgeStatus::InstalledChained { .. }) => {
                                    last_sync_message =
                                        Some("已链式安装 statusLine 桥接（保留原自定义脚本）".to_string());
                                }
                                Ok(BridgeStatus::NotInstalled { .. }) => {}
                                Err(err) => {
                                    last_sync_message = Some(format!("桥接安装失败：{err}"));
                                }
                            }
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                false,
                                &mut last_report_cache,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::UninstallBridge) => {
                            match bridge_installer.uninstall() {
                                Ok(()) => {
                                    last_sync_message = Some("已安全还原原始 settings.json 配置".to_string());
                                }
                                Err(err) => {
                                    last_sync_message = Some(format!("桥接还原失败：{err}"));
                                }
                            }
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                false,
                                &mut last_report_cache,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::ToggleExternalSource { id, enabled }) => {
                            let now_ms = Utc::now().timestamp_millis();
                            let _ = ext_store.set_enabled(&id, enabled, now_ms);
                            last_source_message = Some(if enabled {
                                "已启用外部数据源并重新汇总统计".to_string()
                            } else {
                                "已停用外部数据源并重新汇总统计".to_string()
                            });
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                true,
                                &mut last_report_cache,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::AddExternalSourceDir { path }) => {
                            let now_ms = Utc::now().timestamp_millis();
                            match ext_store.add_manual_directory(&path, now_ms) {
                                Ok(added) => {
                                    last_source_message = Some(format!(
                                        "已添加 {} 个外部数据目录并完成只读扫描",
                                        added.len()
                                    ));
                                }
                                Err(err) => {
                                    last_source_message = Some(format!("添加目录失败：{err}"));
                                }
                            }
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                true,
                                &mut last_report_cache,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::RemoveExternalSource { id }) => {
                            let now_ms = Utc::now().timestamp_millis();
                            if ext_store.remove(&id, now_ms) {
                                last_source_message = Some("已移除该外部数据源并更新统计".to_string());
                            }
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                true,
                                &mut last_report_cache,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::RescanExternalSources) => {
                            let now_ms = Utc::now().timestamp_millis();
                            register_discovered_into_store(&engine, &mut ext_store, now_ms);
                            last_source_message = Some("已完成外部隔离数据源重新扫描".to_string());
                            let _ = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                true,
                                &mut last_report_cache,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::LoadSessionRequests { conversation_id }) => {
                            let now_ms = Utc::now().timestamp_millis();
                            let details =
                                engine.get_session_requests(&conversation_id, now_ms, false);
                            let _ = update_tx.send_blocking(WorkerMessage::SessionDetails {
                                conversation_id,
                                details,
                            });
                        }
                        Ok(WorkerCommand::SetHubMode(next_mode)) => {
                            hub_settings.mode = next_mode;
                            let _ = hub_store.save(&hub_settings);
                            last_hub_message = Some(match next_mode {
                                HubRunMode::Standalone => {
                                    "已切换为单机纯本地模式（零联网上报）".to_string()
                                }
                                HubRunMode::Connected => {
                                    "已启用群组云同步模式（Cloudflare / VPS）".to_string()
                                }
                            });
                            emit_hub_state(
                                &hub_settings,
                                &mut hub_states,
                                &guard_installer,
                                &last_hub_message,
                                &update_tx,
                            );
                            if next_mode == HubRunMode::Connected {
                                maybe_dispatch_hub_sync(
                                    &hub_settings,
                                    &mut hub_states,
                                    &hub_sync_meta,
                                    &hub_sync_busy,
                                    last_report_cache.as_ref(),
                                    &device_id,
                                    None,
                                    true,
                                    &cmd_tx_internal,
                                );
                            }
                        }
                        Ok(WorkerCommand::SetHubPreferredDeploy(deploy)) => {
                            hub_settings.preferred_deploy = deploy;
                            let _ = hub_store.save(&hub_settings);
                            emit_hub_state(
                                &hub_settings,
                                &mut hub_states,
                                &guard_installer,
                                &last_hub_message,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::JoinHubInvite { raw_invite }) => {
                            match parse_invite_code(&raw_invite) {
                                Ok(invite) => {
                                    last_hub_message = Some(format!(
                                        "正在验证并加入群组「{}」…",
                                        invite.group_name
                                    ));
                                    emit_hub_state(
                                        &hub_settings,
                                        &mut hub_states,
                                        &guard_installer,
                                        &last_hub_message,
                                        &update_tx,
                                    );
                                    let tx_bg = cmd_tx_internal.clone();
                                    let _ = thread::Builder::new()
                                        .name("aum-hub-join".to_string())
                                        .spawn(move || {
                                            let now_ms = Utc::now().timestamp_millis();
                                            let mut conn = invite.into_connection(now_ms);
                                            let res = platform::hub_sync::probe_hub_member(
                                                &conn.server_url,
                                                &conn.token,
                                            )
                                            .map(|probe| {
                                                conn.group_name = probe.group.name;
                                                conn.pool_mode = probe.group.mode;
                                                conn.member_name = probe.member.name;
                                                conn.bound_email = probe.member.bound_email;
                                                conn.deploy_hint = probe.deploy_hint;
                                                (conn, probe.snapshot)
                                            });
                                            let _ = tx_bg
                                                .send(WorkerCommand::HubConnectResult { result: res });
                                        });
                                }
                                Err(err) => {
                                    last_hub_message = Some(format!("邀请码无效：{err}"));
                                    emit_hub_state(
                                        &hub_settings,
                                        &mut hub_states,
                                        &guard_installer,
                                        &last_hub_message,
                                        &update_tx,
                                    );
                                }
                            }
                        }
                        Ok(WorkerCommand::ConnectHubManual {
                            server_url,
                            token,
                            deploy_hint: _deploy_hint,
                            bound_email,
                        }) => match validate_hub_server_url(&server_url) {
                            Ok(clean_url) => {
                                last_hub_message =
                                    Some(format!("正在测试连接 {} …", clean_url));
                                emit_hub_state(
                                    &hub_settings,
                                    &mut hub_states,
                                    &guard_installer,
                                    &last_hub_message,
                                    &update_tx,
                                );
                                let tx_bg = cmd_tx_internal.clone();
                                let _ = thread::Builder::new()
                                    .name("aum-hub-connect".to_string())
                                    .spawn(move || {
                                        let res = platform::hub_sync::probe_hub_member(
                                            &clean_url, &token,
                                        )
                                        .map(|probe| {
                                            let now_ms = Utc::now().timestamp_millis();
                                            let id = format!(
                                                "hub-{:016x}",
                                                fnv1a64(
                                                    format!(
                                                        "{clean_url}|{}|{}",
                                                        probe.group.id, probe.member.id
                                                    )
                                                    .as_bytes()
                                                )
                                            );
                                            let effective_email = if !bound_email.trim().is_empty()
                                            {
                                                bound_email.trim().to_ascii_lowercase()
                                            } else {
                                                probe.member.bound_email.trim().to_ascii_lowercase()
                                            };
                                            let conn = HubConnectionConfig {
                                                id,
                                                server_url: clean_url,
                                                deploy_hint: probe.deploy_hint,
                                                group_id: probe.group.id,
                                                group_name: probe.group.name,
                                                pool_mode: probe.group.mode,
                                                member_id: probe.member.id,
                                                member_name: probe.member.name,
                                                bound_email: effective_email,
                                                token: token.trim().to_string(),
                                                enabled: true,
                                                added_at_ms: now_ms,
                                            };
                                            (conn, probe.snapshot)
                                        });
                                        let _ = tx_bg
                                            .send(WorkerCommand::HubConnectResult { result: res });
                                    });
                            }
                            Err(err) => {
                                last_hub_message = Some(format!("连接配置无效：{err}"));
                                emit_hub_state(
                                    &hub_settings,
                                    &mut hub_states,
                                    &guard_installer,
                                    &last_hub_message,
                                    &update_tx,
                                );
                            }
                        },
                        Ok(WorkerCommand::HubConnectResult { result }) => match result {
                            Ok((conn, initial_snap)) => {
                                let conn_id = conn.id.clone();
                                let name = conn.group_name.clone();
                                let mode_lbl = conn.pool_mode.label_zh();
                                hub_settings.preferred_deploy = conn.deploy_hint;
                                hub_settings.upsert_connection(conn.clone());
                                let _ = hub_store.save(&hub_settings);
                                if let Some(ref snap) = initial_snap {
                                    if let Some(ref gp) = snap.guard_policy {
                                        let _ = guard_store.upsert_entry(HubGuardCacheEntry {
                                            connection_id: conn.id.clone(),
                                            group_name: snap.group.name.clone(),
                                            bound_email: conn.bound_email.clone(),
                                            pool_mode: snap.group.mode,
                                            policy: gp.clone(),
                                            updated_at_ms: Utc::now().timestamp_millis(),
                                        });
                                    }
                                }
                                hub_states.insert(
                                    conn_id.clone(),
                                    HubConnectionRuntimeState {
                                        connection_id: conn.id,
                                        group_name: conn.group_name,
                                        server_url: conn.server_url,
                                        deploy_hint: conn.deploy_hint,
                                        pool_mode: conn.pool_mode,
                                        member_name: conn.member_name,
                                        bound_email: conn.bound_email,
                                        enabled: conn.enabled,
                                        last_sync_at_ms: initial_snap
                                            .as_ref()
                                            .map(|_| Utc::now().timestamp_millis()),
                                        last_error: None,
                                        email_mismatch_paused: false,
                                        last_payload_json: None,
                                        snapshot: initial_snap,
                                    },
                                );
                                let dispatch_outcome = maybe_dispatch_hub_sync(
                                    &hub_settings,
                                    &mut hub_states,
                                    &hub_sync_meta,
                                    &hub_sync_busy,
                                    last_report_cache.as_ref(),
                                    &device_id,
                                    Some(conn_id.as_str()),
                                    false,
                                    &cmd_tx_internal,
                                );
                                last_hub_message = Some(match dispatch_outcome {
                                    HubSyncDispatchOutcome::Dispatched(_) => {
                                        format!("已成功加入「{name}」（{mode_lbl}），正在同步…")
                                    }
                                    HubSyncDispatchOutcome::SkippedEmailMismatch => {
                                        format!(
                                            "已加入「{name}」（{mode_lbl}），当前登录账号非绑定邮箱，已自动暂停上报防混算"
                                        )
                                    }
                                    HubSyncDispatchOutcome::Standalone => {
                                        format!(
                                            "已加入「{name}」（{mode_lbl}），切换至「云同步模式」后将自动同步"
                                        )
                                    }
                                    HubSyncDispatchOutcome::NoReport => {
                                        format!(
                                            "已加入「{name}」（{mode_lbl}），等待本地账本扫描完成后自动同步"
                                        )
                                    }
                                    HubSyncDispatchOutcome::Busy => {
                                        format!(
                                            "已加入「{name}」（{mode_lbl}），后台同步任务正在进行"
                                        )
                                    }
                                    _ => format!("已成功加入「{name}」（{mode_lbl}）"),
                                });
                                emit_hub_state(
                                    &hub_settings,
                                    &mut hub_states,
                                    &guard_installer,
                                    &last_hub_message,
                                    &update_tx,
                                );
                            }
                            Err(err) => {
                                last_hub_message = Some(format!("接入失败：{err}"));
                                emit_hub_state(
                                    &hub_settings,
                                    &mut hub_states,
                                    &guard_installer,
                                    &last_hub_message,
                                    &update_tx,
                                );
                            }
                        },
                        Ok(WorkerCommand::ToggleHubConnection { id, enabled }) => {
                            let toggled_name = hub_settings
                                .connections
                                .iter_mut()
                                .find(|c| c.id == id)
                                .map(|c| {
                                    c.enabled = enabled;
                                    c.group_name.clone()
                                });
                            if let Some(name) = toggled_name {
                                let _ = hub_store.save(&hub_settings);
                                last_hub_message = Some(if enabled {
                                    format!("已恢复群组「{name}」同步")
                                } else {
                                    format!("已暂停群组「{name}」同步")
                                });
                            }
                            emit_hub_state(
                                &hub_settings,
                                &mut hub_states,
                                &guard_installer,
                                &last_hub_message,
                                &update_tx,
                            );
                            if enabled {
                                let outcome = maybe_dispatch_hub_sync(
                                    &hub_settings,
                                    &mut hub_states,
                                    &hub_sync_meta,
                                    &hub_sync_busy,
                                    last_report_cache.as_ref(),
                                    &device_id,
                                    Some(id.as_str()),
                                    false,
                                    &cmd_tx_internal,
                                );
                                if outcome == HubSyncDispatchOutcome::SkippedEmailMismatch {
                                    last_hub_message = Some(
                                        "当前登录账号与绑定邮箱不一致，已自动暂停上报防混算"
                                            .to_string(),
                                    );
                                    emit_hub_state(
                                        &hub_settings,
                                        &mut hub_states,
                                        &guard_installer,
                                        &last_hub_message,
                                        &update_tx,
                                    );
                                }
                            }
                        }
                        Ok(WorkerCommand::RemoveHubConnection { id }) => {
                            if hub_settings.remove_connection(&id) {
                                hub_states.remove(&id);
                                hub_sync_meta.remove(&id);
                                let _ = guard_store.remove_entry(&id);
                                let _ = hub_store.save(&hub_settings);
                                last_hub_message = Some("已退出并移除该群组连接".to_string());
                                emit_hub_state(
                                    &hub_settings,
                                    &mut hub_states,
                                    &guard_installer,
                                    &last_hub_message,
                                    &update_tx,
                                );
                            }
                        }
                        Ok(WorkerCommand::InstallFamilyGuardHook) => {
                            match guard_installer.install() {
                                Ok(()) => {
                                    last_hub_message = Some(
                                        "已安装 0-Token 超额自动拦截钩子（~/.gemini/config/hooks.json）"
                                            .to_string(),
                                    );
                                }
                                Err(err) => {
                                    last_hub_message = Some(format!("拦截钩子安装失败：{err}"));
                                }
                            }
                            emit_hub_state(
                                &hub_settings,
                                &mut hub_states,
                                &guard_installer,
                                &last_hub_message,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::UninstallFamilyGuardHook) => {
                            match guard_installer.uninstall() {
                                Ok(()) => {
                                    last_hub_message = Some(
                                        "已安全移除 0-Token 拦截钩子（保留其他用户 Hook）"
                                            .to_string(),
                                    );
                                }
                                Err(err) => {
                                    last_hub_message = Some(format!("拦截钩子移除失败：{err}"));
                                }
                            }
                            emit_hub_state(
                                &hub_settings,
                                &mut hub_states,
                                &guard_installer,
                                &last_hub_message,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::SyncHubNow { connection_id }) => {
                            let outcome = maybe_dispatch_hub_sync(
                                &hub_settings,
                                &mut hub_states,
                                &hub_sync_meta,
                                &hub_sync_busy,
                                last_report_cache.as_ref(),
                                &device_id,
                                connection_id.as_deref(),
                                connection_id.is_none(),
                                &cmd_tx_internal,
                            );
                            last_hub_message = Some(match outcome {
                                HubSyncDispatchOutcome::Dispatched(n) => {
                                    format!("正在与 {n} 个私有 Hub 双向同步…")
                                }
                                HubSyncDispatchOutcome::Standalone => {
                                    "当前处于单机纯本地模式，请先切换为「云同步模式」再同步"
                                        .to_string()
                                }
                                HubSyncDispatchOutcome::NoReport => {
                                    "本地账本尚未完成首次扫描，请稍后再试".to_string()
                                }
                                HubSyncDispatchOutcome::NoEnabledConnections => {
                                    "没有处于启用状态的群组连接".to_string()
                                }
                                HubSyncDispatchOutcome::SkippedEmailMismatch => {
                                    "当前登录账号与群组绑定邮箱不一致，已自动暂停上报防混算"
                                        .to_string()
                                }
                                HubSyncDispatchOutcome::Busy => {
                                    "后台同步任务正在进行中，请稍候…".to_string()
                                }
                                HubSyncDispatchOutcome::Debounced => {
                                    "数据无变化，无需重复同步".to_string()
                                }
                            });
                            emit_hub_state(
                                &hub_settings,
                                &mut hub_states,
                                &guard_installer,
                                &last_hub_message,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::HubSyncResult {
                            connection_id,
                            fingerprint,
                            result,
                        }) => {
                            let now_ms = Utc::now().timestamp_millis();
                            match result {
                                Ok((snap, payload_json)) => {
                                    hub_sync_meta
                                        .insert(connection_id.clone(), (fingerprint, Instant::now()));
                                    let email_skipped = snap
                                        .sync_status
                                        .as_ref()
                                        .is_some_and(|s| s.email_skipped);
                                    if let Some(conn) = hub_settings
                                        .connections
                                        .iter_mut()
                                        .find(|c| c.id == connection_id)
                                    {
                                        conn.group_name = snap.group.name.clone();
                                        conn.pool_mode = snap.group.mode;
                                        let _ = hub_store.save(&hub_settings);
                                    }
                                    if let Some(ref gp) = snap.guard_policy {
                                        let bound_email = hub_states
                                            .get(&connection_id)
                                            .map(|s| s.bound_email.clone())
                                            .unwrap_or_default();
                                        let _ = guard_store.upsert_entry(HubGuardCacheEntry {
                                            connection_id: connection_id.clone(),
                                            group_name: snap.group.name.clone(),
                                            bound_email,
                                            pool_mode: snap.group.mode,
                                            policy: gp.clone(),
                                            updated_at_ms: now_ms,
                                        });
                                    }
                                    if let Some(st) = hub_states.get_mut(&connection_id) {
                                        st.last_sync_at_ms = Some(now_ms);
                                        st.last_error = None;
                                        st.email_mismatch_paused = email_skipped;
                                        st.last_payload_json = Some(payload_json);
                                        st.snapshot = Some(snap.clone());
                                    }
                                    last_hub_message = Some(if email_skipped {
                                        format!(
                                            "「{}」检测到非绑定邮箱，已跳过上报（防混算）",
                                            snap.group.name
                                        )
                                    } else {
                                        format!("「{}」同步完成（单次双向交换）", snap.group.name)
                                    });
                                }
                                Err(err) => {
                                    if let Some(st) = hub_states.get_mut(&connection_id) {
                                        st.last_error = Some(err.clone());
                                    }
                                    last_hub_message = Some(format!("群组同步失败：{err}"));
                                }
                            }
                            emit_hub_state(
                                &hub_settings,
                                &mut hub_states,
                                &guard_installer,
                                &last_hub_message,
                                &update_tx,
                            );
                        }
                        Ok(WorkerCommand::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {
                            let (has_snap, is_stale) = emit_snapshot(
                                &mut engine,
                                &mut ext_store,
                                &mut notif_eval,
                                &prefs,
                                &bridge_installer,
                                &sync_running,
                                &last_sync_message,
                                &last_source_message,
                                &mut revision,
                                false,
                                &mut last_report_cache,
                                &update_tx,
                            );
                            maybe_dispatch_hub_sync(
                                &hub_settings,
                                &mut hub_states,
                                &hub_sync_meta,
                                &hub_sync_busy,
                                last_report_cache.as_ref(),
                                &device_id,
                                None,
                                false,
                                &cmd_tx_internal,
                            );
                            let cooldown_elapsed = last_auto_sync_at
                                .is_none_or(|t| t.elapsed() >= AUTO_QUOTA_SYNC_COOLDOWN);
                            if auto_sync_allowed
                                && prefs.auto_sync_official_quota
                                && (!has_snap || is_stale)
                                && cooldown_elapsed
                                && platform::locate_agy_binary().is_some()
                            {
                                last_auto_sync_at = Some(Instant::now());
                                let _ = spawn_silent_sync(
                                    &sync_running,
                                    engine.paths.snapshot_path.clone(),
                                    bridge_installer.settings_path(),
                                    app_exe.clone(),
                                    cmd_tx_internal.clone(),
                                );
                            }
                        }
                    }
                }
            })
            .ok();

        Self { cmd_tx, join }
    }

    pub fn request_refresh(&self, force_rescan: bool) {
        let _ = self.cmd_tx.send(WorkerCommand::Refresh { force_rescan });
    }

    pub fn update_preferences(&self, prefs: AppPreferences) {
        let _ = self.cmd_tx.send(WorkerCommand::UpdatePreferences(prefs));
    }

    pub fn mark_routing_alerts_read(&self, keys: Vec<String>) {
        if !keys.is_empty() {
            let _ = self
                .cmd_tx
                .send(WorkerCommand::MarkRoutingAlertsRead { keys });
        }
    }

    pub fn sync_official_quota_now(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::SyncOfficialQuotaNow);
    }

    pub fn install_bridge(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::InstallBridge);
    }

    pub fn uninstall_bridge(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::UninstallBridge);
    }

    pub fn toggle_external_source(&self, id: String, enabled: bool) {
        let _ = self
            .cmd_tx
            .send(WorkerCommand::ToggleExternalSource { id, enabled });
    }

    pub fn add_external_source_dir(&self, path: PathBuf) {
        let _ = self
            .cmd_tx
            .send(WorkerCommand::AddExternalSourceDir { path });
    }

    pub fn remove_external_source(&self, id: String) {
        let _ = self
            .cmd_tx
            .send(WorkerCommand::RemoveExternalSource { id });
    }

    pub fn rescan_external_sources(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::RescanExternalSources);
    }

    pub fn load_session_requests(&self, conversation_id: String) {
        let _ = self
            .cmd_tx
            .send(WorkerCommand::LoadSessionRequests { conversation_id });
    }

    pub fn set_hub_mode(&self, mode: HubRunMode) {
        let _ = self.cmd_tx.send(WorkerCommand::SetHubMode(mode));
    }

    pub fn set_hub_preferred_deploy(&self, deploy: HubDeployHint) {
        let _ = self
            .cmd_tx
            .send(WorkerCommand::SetHubPreferredDeploy(deploy));
    }

    pub fn join_hub_invite(&self, raw_invite: String) {
        let _ = self
            .cmd_tx
            .send(WorkerCommand::JoinHubInvite { raw_invite });
    }

    pub fn connect_hub_manual(
        &self,
        server_url: String,
        token: String,
        deploy_hint: HubDeployHint,
        bound_email: String,
    ) {
        let _ = self.cmd_tx.send(WorkerCommand::ConnectHubManual {
            server_url,
            token,
            deploy_hint,
            bound_email,
        });
    }

    pub fn toggle_hub_connection(&self, id: String, enabled: bool) {
        let _ = self
            .cmd_tx
            .send(WorkerCommand::ToggleHubConnection { id, enabled });
    }

    pub fn remove_hub_connection(&self, id: String) {
        let _ = self.cmd_tx.send(WorkerCommand::RemoveHubConnection { id });
    }

    pub fn sync_hub_now(&self, connection_id: Option<String>) {
        let _ = self
            .cmd_tx
            .send(WorkerCommand::SyncHubNow { connection_id });
    }

    pub fn install_family_guard_hook(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::InstallFamilyGuardHook);
    }

    pub fn uninstall_family_guard_hook(&self) {
        let _ = self.cmd_tx.send(WorkerCommand::UninstallFamilyGuardHook);
    }

    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(WorkerCommand::Shutdown);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for EngineWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}
