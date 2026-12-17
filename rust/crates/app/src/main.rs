#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod screenshot_mode;
mod state;
mod theme;
mod ui;
mod worker;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use gpui::{App, AppContext, QuitMode};
use gpui_platform::application;
use platform::{NativeHostState, PanelAnchor, PlatformEvent, PlatformHost, SingleInstanceGuard};
use usage_core::{
    CHAIN_FROM_META_FLAG, EngineOptions, FloatingWidgetMode, MonitorSnapshot, PathResolverOptions,
    PreferencesStore, STATUSLINE_BRIDGE_FLAG, SilentSyncOutcome, ThemePreference,
    UsageMonitorEngine, default_cli_config_dir, resolve_paths, run_statusline_bridge,
    to_monitor_snapshot,
};

use crate::screenshot_mode::{ScreenshotConfig, run_screenshot_session};

use crate::state::{
    AppState, check_for_updates, handle_platform_event, open_dashboard_window,
    open_floating_window, open_panel_window, open_settings_window,
};
use crate::ui::settings::SettingsTab;
use crate::worker::{EngineWorker, WorkerMessage};

fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
}

fn build_cli_engine_options(args: &[String]) -> EngineOptions {
    let mut env_overrides = HashMap::new();
    if let Some(extra) = arg_value(args, "--extra-data-dirs") {
        env_overrides.insert("AUM_EXTRA_DATA_DIRS".to_string(), extra);
    }
    EngineOptions {
        path_options: PathResolverOptions {
            home_dir: arg_value(args, "--home-dir").map(PathBuf::from),
            data_dir: arg_value(args, "--data-dir").map(PathBuf::from),
            env_overrides,
            use_plugin_data_dir: args.iter().any(|a| a == "--plugin-data-dir"),
        },
        enable_auto_discovery: !args.iter().any(|a| a == "--no-auto-discovery"),
        billing_day: arg_value(args, "--billing-day")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(0),
        session_limit: arg_value(args, "--session-limit")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(80),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // 0. Self-hosted `--agy-sync-wrapper` (macOS kqueue / Linux PR_SET_PDEATHSIG watchdog):
    //    zero GUI init, guarantees zero orphan `agy` processes on parent crash/SIGKILL.
    if args.iter().any(|a| a == "--agy-sync-wrapper") {
        let code = platform::run_agy_sync_wrapper(&args[1..]);
        std::process::exit(code);
    }

    // 0b. Self-hosted `--family-guard` (`PreInvocation` 0-Token over-quota guard hook):
    //     zero GUI init, NEVER reads user prompt text, ALWAYS exits 0 with strict protojson stdout.
    if args.iter().any(|a| a == usage_core::FAMILY_GUARD_FLAG) {
        use std::io::Read as _;
        let mut stdin_buf = String::new();
        let _ = std::io::stdin().take(256 * 1024).read_to_string(&mut stdin_buf);
        let requested_model = usage_core::extract_hook_model_name(&stdin_buf);

        let opts = build_cli_engine_options(&args);
        let paths = resolve_paths(&opts.path_options);
        let mut hub_store = usage_core::HubSettingsStore::new(paths.hub_settings_path);
        let hub_settings = hub_store.load();
        if !hub_settings.has_active_connections() {
            println!("{{}}");
            return;
        }

        let now_ms = Utc::now().timestamp_millis();
        let mut guard_store = usage_core::HubGuardCacheStore::new(paths.hub_guard_cache_path);
        let mut entries = guard_store.load();

        // Read local snapshot email & fallback model (read-only, zero prompt access).
        let (snap_email, snap_model) = std::fs::read_to_string(&paths.snapshot_path)
            .ok()
            .and_then(|txt| serde_json::from_str::<serde_json::Value>(&txt).ok())
            .map(|v| {
                let email = v
                    .get("email")
                    .and_then(|e| e.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let model = v
                    .get("model")
                    .and_then(|m| m.get("id").or_else(|| m.get("display_name")))
                    .and_then(|s| s.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                (email, model)
            })
            .unwrap_or((None, None));

        // If any active shared_pool entry is currently blocked or stale (> 15s), do a fast
        // 2.5s live refresh against `/api/v1/guard` so admin locks & unlocks take effect quickly.
        let mut updated_any = false;
        for conn in hub_settings
            .connections
            .iter()
            .filter(|c| c.enabled && c.pool_mode == usage_core::HubPoolMode::SharedPool)
        {
            if !usage_core::account_matches_bound_email(&conn.bound_email, snap_email.as_deref()) {
                continue;
            }
            let cached = entries.iter().find(|e| e.connection_id == conn.id);
            let needs_live = match cached {
                None => true,
                Some(e) => {
                    e.policy.locked
                        || e.policy.block_gemini
                        || e.policy.block_third_party
                        || (now_ms - e.updated_at_ms > 15_000)
                }
            };
            if needs_live {
                if let Ok(Some(fresh_policy)) = platform::hub_sync::fetch_hub_guard_policy(conn) {
                    let fresh_entry = usage_core::HubGuardCacheEntry {
                        connection_id: conn.id.clone(),
                        group_name: conn.group_name.clone(),
                        bound_email: conn.bound_email.clone(),
                        pool_mode: conn.pool_mode,
                        policy: fresh_policy,
                        updated_at_ms: now_ms,
                    };
                    if let Some(slot) = entries
                        .iter_mut()
                        .find(|e| e.connection_id == fresh_entry.connection_id)
                    {
                        *slot = fresh_entry;
                    } else {
                        entries.push(fresh_entry);
                    }
                    updated_any = true;
                }
            }
        }
        if updated_any {
            let _ = guard_store.save(&entries);
        }

        let decision = usage_core::evaluate_pre_invocation_guard(
            requested_model.as_deref(),
            snap_model.as_deref(),
            snap_email.as_deref(),
            &hub_settings,
            &entries,
            now_ms,
        );
        println!("{}", decision.to_protojson_stdout());
        return;
    }

    // 1. Self-hosted `--statusline-bridge` subcommand: zero GUI init, atomic write, ALWAYS exits 0.
    if args.iter().any(|a| a == STATUSLINE_BRIDGE_FLAG) {
        let paths = resolve_paths(&PathResolverOptions {
            home_dir: arg_value(&args, "--home-dir").map(PathBuf::from),
            ..Default::default()
        });
        let cli_dir = default_cli_config_dir(&paths.home_dir);
        let output_path = arg_value(&args, "--output")
            .map(PathBuf::from)
            .unwrap_or(paths.snapshot_path);
        let chain_from_meta = args.iter().any(|a| a == CHAIN_FROM_META_FLAG);
        let explicit_chain = arg_value(&args, "--chain");
        let code = run_statusline_bridge(
            &output_path,
            &cli_dir,
            chain_from_meta,
            explicit_chain.as_deref(),
        );
        std::process::exit(code);
    }

    // 1b. Clean reversible bridge & guard hook uninstall (invoked by Windows uninstaller or CLI).
    if args.iter().any(|a| a == "--uninstall-bridge") {
        let paths = resolve_paths(&PathResolverOptions {
            home_dir: arg_value(&args, "--home-dir").map(PathBuf::from),
            ..Default::default()
        });
        let cli_dir = default_cli_config_dir(&paths.home_dir);
        let app_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(&args[0]));
        let guard_installer =
            usage_core::FamilyGuardHookInstaller::new(&paths.home_dir, app_exe.clone());
        let _ = guard_installer.uninstall();
        let installer = usage_core::StatusLineBridgeInstaller::new(cli_dir, app_exe);
        match installer.uninstall() {
            Ok(()) => return,
            Err(err) => {
                eprintln!("UNINSTALL_BRIDGE_FAILED: {err}");
                std::process::exit(1);
            }
        }
    }

    // 2. CLI diagnostic: run a single silent ConPTY official quota sync and exit.
    if args.iter().any(|a| a == "--sync-quota-once") {
        let opts = build_cli_engine_options(&args);
        let paths = resolve_paths(&opts.path_options);
        let cli_dir = default_cli_config_dir(&paths.home_dir);
        let settings_path = cli_dir.join("settings.json");
        let app_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(&args[0]));
        let outcome = platform::run_silent_agy_sync(
            &paths.snapshot_path,
            &settings_path,
            &app_exe,
            Duration::from_secs(16),
        );
        match outcome {
            SilentSyncOutcome::Synced => {
                println!("SYNCED: {}", paths.snapshot_path.display());
            }
            SilentSyncOutcome::AuthRequired => {
                eprintln!("AUTH_REQUIRED: agy CLI is not logged in");
                std::process::exit(2);
            }
            SilentSyncOutcome::CliNotFound => {
                eprintln!("CLI_NOT_FOUND: agy binary not found");
                std::process::exit(3);
            }
            SilentSyncOutcome::Failed(err) => {
                eprintln!("FAILED: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    // 3. Parity JSON dump for automated cross-engine verification.
    if args.iter().any(|a| a == "--parity-json") {
        let opts = build_cli_engine_options(&args);
        let now_ms = arg_value(&args, "--now-ms")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or_else(|| Utc::now().timestamp_millis());
        let mut engine = UsageMonitorEngine::new(opts);
        let report = engine.refresh(now_ms, true);
        match serde_json::to_string_pretty(&report) {
            Ok(json) => println!("{json}"),
            Err(err) => {
                eprintln!("Failed to serialize parity report: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    // 4. Status bar JSON output (Waybar / Polybar / KDE Plasmoid / scripts).
    if args.iter().any(|a| a == "--bar-json") {
        let use_demo = args.iter().any(|a| a == "--demo");
        let opts = build_cli_engine_options(&args);
        let paths = resolve_paths(&opts.path_options);
        let mut prefs_store = PreferencesStore::new(paths.preferences_path);
        let prefs = prefs_store.load();
        let snapshot = if use_demo {
            MonitorSnapshot::demo_poc(0)
        } else {
            let mut engine = UsageMonitorEngine::new(opts);
            let report = engine.refresh_now(false);
            to_monitor_snapshot(&report, 1)
        };
        let payload = platform::build_bar_json(&snapshot, &prefs);
        println!("{payload}");
        return;
    }

    // 4b. CLI online update check (`--check-update`): zero GUI init, verifies GitHub latest release.
    if args.iter().any(|a| a == "--check-update") {
        match platform::updater::check_latest_release() {
            usage_core::UpdateCheckResult::UpToDate { current } => {
                println!("UP_TO_DATE: v{current}");
            }
            usage_core::UpdateCheckResult::UpdateAvailable(info) => {
                println!(
                    "UPDATE_AVAILABLE: v{} ({})",
                    info.version,
                    info.asset_name.as_deref().unwrap_or("manual")
                );
                println!("RELEASE_URL: {}", info.release_url);
            }
            usage_core::UpdateCheckResult::Failed(err) => {
                eprintln!("UPDATE_CHECK_FAILED: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    // 4c. CLI Group Hub join (`--hub-join <aum-hub://join?d=...>`)
    if let Some(invite_raw) = arg_value(&args, "--hub-join") {
        let opts = build_cli_engine_options(&args);
        let paths = resolve_paths(&opts.path_options);
        let invite = match usage_core::parse_invite_code(&invite_raw) {
            Ok(inv) => inv,
            Err(err) => {
                eprintln!("HUB_JOIN_FAILED: {err}");
                std::process::exit(1);
            }
        };
        let now_ms = Utc::now().timestamp_millis();
        let mut conn = invite.into_connection(now_ms);
        match platform::hub_sync::probe_hub_member(&conn.server_url, &conn.token) {
            Ok(probe) => {
                conn.group_name = probe.group.name;
                conn.pool_mode = probe.group.mode;
                conn.member_name = probe.member.name;
                conn.bound_email = probe.member.bound_email;
                conn.deploy_hint = probe.deploy_hint;
                let mut store = usage_core::HubSettingsStore::new(paths.hub_settings_path);
                let mut settings = store.load();
                settings.preferred_deploy = conn.deploy_hint;
                settings.upsert_connection(conn.clone());
                if !store.save(&settings) {
                    eprintln!("HUB_JOIN_FAILED: failed to save hub config");
                    std::process::exit(1);
                }
                println!(
                    "HUB_JOINED: {} ({}) via {}",
                    conn.group_name,
                    conn.pool_mode.label_zh(),
                    conn.server_url
                );
            }
            Err(err) => {
                eprintln!("HUB_JOIN_FAILED: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    // 4d. CLI Group Hub one-shot sync (`--hub-sync-once`)
    if args.iter().any(|a| a == "--hub-sync-once") {
        let opts = build_cli_engine_options(&args);
        let paths = resolve_paths(&opts.path_options);
        let mut store = usage_core::HubSettingsStore::new(paths.hub_settings_path);
        let settings = store.load();
        if !settings.has_active_connections() {
            println!("HUB_STANDALONE: no active group hub connections");
            return;
        }
        let mut engine = UsageMonitorEngine::new(opts);
        let now_ms = Utc::now().timestamp_millis();
        let report = engine.refresh(now_ms, false);
        let device_id = platform::hub_sync::stable_device_id();
        let req = usage_core::build_hub_sync_request(
            &report.hub_daily_buckets,
            &report.official_quota,
            &device_id,
            now_ms,
        );
        let mut exit_code = 0;
        for conn in settings.connections.iter().filter(|c| c.enabled) {
            if !usage_core::account_matches_bound_email(
                &conn.bound_email,
                report.official_quota.email.as_deref(),
            ) {
                println!("HUB_SKIPPED_EMAIL: {} ({})", conn.group_name, conn.bound_email);
                continue;
            }
            match platform::hub_sync::sync_hub_connection(conn, &req) {
                Ok((snap, _)) => {
                    if let Some(ref gp) = snap.guard_policy {
                        let mut guard_store =
                            usage_core::HubGuardCacheStore::new(paths.hub_guard_cache_path.clone());
                        let _ = guard_store.upsert_entry(usage_core::HubGuardCacheEntry {
                            connection_id: conn.id.clone(),
                            group_name: snap.group.name.clone(),
                            bound_email: conn.bound_email.clone(),
                            pool_mode: snap.group.mode,
                            policy: gp.clone(),
                            updated_at_ms: now_ms,
                        });
                    }
                    println!(
                        "HUB_SYNCED: {} ({}) members={} week_usd=${:.2}",
                        snap.group.name,
                        snap.group.mode.label_zh(),
                        snap.totals.member_count,
                        snap.totals.week_cost_usd
                    );
                }
                Err(err) => {
                    eprintln!("HUB_SYNC_FAILED ({}): {err}", conn.group_name);
                    exit_code = 1;
                }
            }
        }
        if exit_code != 0 {
            std::process::exit(exit_code);
        }
        return;
    }

    let screenshot_dir = arg_value(&args, "--screenshot-dir").map(PathBuf::from);
    let theme_override = arg_value(&args, "--theme").and_then(|v| match v.to_ascii_lowercase().as_str() {
        "dark" => Some(ThemePreference::Dark),
        "light" => Some(ThemePreference::Light),
        "system" => Some(ThemePreference::System),
        _ => None,
    });
    let demo_mode = args.iter().any(|a| a == "--demo") || screenshot_dir.is_some();
    let open_panel_on_start = args.iter().any(|a| a == "--open-panel");
    let open_dashboard_on_start = args.iter().any(|a| a == "--open-dashboard");
    let open_settings_on_start = args.iter().any(|a| a == "--open-settings");
    let initial_settings_tab = arg_value(&args, "--settings-tab");
    let auto_sync_allowed = !args.iter().any(|a| a == "--no-auto-sync");
    let start_as_ball = args
        .windows(2)
        .any(|pair| pair[0] == "--floating-mode" && pair[1].eq_ignore_ascii_case("ball"));
    let smoke_seconds = args
        .windows(2)
        .find(|pair| pair[0] == "--smoke-seconds")
        .and_then(|pair| pair[1].parse::<u64>().ok());
    let engine_options = build_cli_engine_options(&args);

    // 5. Headless / in-process visual screenshot capture mode (`--screenshot-dir <dir>`).
    if let Some(out_dir) = screenshot_dir {
        let themes = match theme_override {
            Some(ThemePreference::Dark) => vec![ThemePreference::Dark],
            Some(ThemePreference::Light) => vec![ThemePreference::Light],
            _ => vec![ThemePreference::Dark, ThemePreference::Light],
        };
        let mut prefs = usage_core::AppPreferences::default();
        prefs.floating_widget_enabled = platform::desktop_capabilities().supports_floating_widget;
        let snapshot = MonitorSnapshot::demo_poc(0);
        let cfg = ScreenshotConfig { out_dir, themes };

        application()
            .with_quit_mode(QuitMode::Explicit)
            .run(move |cx: &mut App| {
                #[cfg(target_os = "macos")]
                cx.set_activation_policy(gpui::ActivationPolicy::Accessory);
                run_screenshot_session(cfg, prefs, snapshot, cx);
            });
        return;
    }

    // Single-instance guard for interactive GUI launches (skip in bounded smoke tests).
    let _single_instance = if smoke_seconds.is_none() {
        match SingleInstanceGuard::try_acquire() {
            Some(guard) => Some(guard),
            None => {
                eprintln!("Antigravity Usage Monitor is already running.");
                return;
            }
        }
    } else {
        None
    };

    // Sweep any stale temporary ConPTY sync directories left over by crashed runs.
    platform::sweep_stale_sync_temp_dirs();

    // Load persisted user preferences before opening windows.
    let caps = platform::desktop_capabilities();
    let resolved_paths = resolve_paths(&engine_options.path_options);
    let prefs_existed = resolved_paths.preferences_path.exists();
    let mut prefs_store = PreferencesStore::new(resolved_paths.preferences_path);
    let mut initial_prefs = prefs_store.load();
    if !prefs_existed {
        initial_prefs.floating_widget_enabled = caps.default_floating_enabled;
    }
    if !caps.supports_floating_widget {
        initial_prefs.floating_widget_enabled = false;
    }
    initial_prefs.launch_at_login = platform::is_autostart_enabled();
    if start_as_ball {
        initial_prefs.floating_mode = FloatingWidgetMode::Ball;
    }
    if let Some(theme) = theme_override {
        initial_prefs.theme = theme;
    }

    application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            #[cfg(target_os = "macos")]
            cx.set_activation_policy(gpui::ActivationPolicy::Accessory);

            let (update_tx, update_rx) = async_channel::unbounded::<WorkerMessage>();
            let (initial_snapshot, worker) = if demo_mode {
                (MonitorSnapshot::demo_poc(0), None)
            } else {
                let w = EngineWorker::spawn(
                    engine_options.clone(),
                    initial_prefs.clone(),
                    auto_sync_allowed,
                    update_tx,
                );
                (
                    MonitorSnapshot::loading_placeholder(),
                    Some(Arc::new(Mutex::new(w))),
                )
            };

            let (event_tx, event_rx) = async_channel::unbounded::<PlatformEvent>();
            let initial_native = NativeHostState {
                metrics: initial_snapshot.taskbar_metrics_with_prefs(&initial_prefs),
                taskbar_dock_enabled: initial_prefs.taskbar_dock_enabled,
                taskbar_offset_px: initial_prefs.taskbar_offset_px,
                floating_widget_enabled: initial_prefs.floating_widget_enabled,
                floating_mode: initial_prefs.floating_mode,
                floating_auto_hide: initial_prefs.floating_auto_hide_on_edge,
                panel_visible: false,
                is_syncing: false,
            };

            let host = match PlatformHost::start(initial_native, event_tx) {
                Ok(h) => Arc::new(h),
                Err(err) => {
                    eprintln!("Failed to initialize native platform host: {err}");
                    cx.quit();
                    return;
                }
            };

            let state_entity = cx.new(|_| {
                let mut st = AppState::new(
                    Arc::clone(&host),
                    worker.clone(),
                    initial_prefs.clone(),
                    initial_snapshot,
                );
                if let Some(ref tab_name) = initial_settings_tab {
                    st.settings_tab = match tab_name.to_ascii_lowercase().as_str() {
                        "panel" => SettingsTab::Panel,
                        "data" | "cli" | "official" | "sources" => SettingsTab::Data,
                        "hub" | "group" | "family" | "sync" => SettingsTab::GroupHub,
                        "general" | "alerts" => SettingsTab::General,
                        _ => SettingsTab::MenuBar,
                    };
                }
                st
            });

            if initial_prefs.floating_widget_enabled && caps.supports_floating_widget {
                open_floating_window(&state_entity, cx);
            }

            if open_panel_on_start {
                let work = platform::primary_work_area();
                let anchor = if cfg!(target_os = "macos") {
                    PanelAnchor::TrayPoint {
                        x: work.right - 220,
                        y: work.top,
                    }
                } else {
                    PanelAnchor::TrayPoint {
                        x: work.right - 220,
                        y: work.bottom,
                    }
                };

                open_panel_window(&state_entity, anchor, cx);
            }

            if open_dashboard_on_start {
                open_dashboard_window(&state_entity, None, cx);
            }

            if open_settings_on_start {
                open_settings_window(&state_entity, cx);
            }

            // Receive live local updates + notifications emitted from the background worker.
            let state_for_updates = state_entity.clone();
            cx.spawn(async move |cx| {
                while let Ok(msg) = update_rx.recv().await {
                    let st = state_for_updates.clone();
                    let _ = cx.update(|cx| {
                        st.update(cx, |state, cx| {
                            state.apply_worker_message(msg, cx);
                        });
                    });
                }
            })
            .detach();

            // Receive events emitted from the Win32 taskbar dock, tray icon, and context menus.
            let state_for_loop = state_entity.clone();
            cx.spawn(async move |cx| {
                while let Ok(event) = event_rx.recv().await {
                    let st = state_for_loop.clone();
                    let _ = cx.update(|cx| {
                        handle_platform_event(&st, event, cx);
                    });
                }
            })
            .detach();

            // Optional bounded run mode for automated verification.
            if let Some(secs) = smoke_seconds {
                let state_for_smoke = state_entity.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_secs(secs))
                        .await;
                    let _ = cx.update(|cx| {
                        state_for_smoke.read(cx).shutdown_background_services();
                        cx.quit();
                    });
                })
                .detach();
            } else if !demo_mode {
                // Background auto-update check: 3s after startup, then every 4 hours (matching Swift).
                let state_for_update = state_entity.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_secs(3))
                        .await;
                    loop {
                        let should_check = cx
                            .update(|cx| state_for_update.read(cx).prefs.auto_check_updates);
                        if should_check {
                            let _ = cx.update(|cx| {
                                check_for_updates(&state_for_update, false, cx);
                            });
                        }
                        cx.background_executor()
                            .timer(Duration::from_secs(4 * 3600))
                            .await;
                    }
                })
                .detach();
            }
        });
}
