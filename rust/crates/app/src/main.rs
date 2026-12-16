#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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
    PreferencesStore, STATUSLINE_BRIDGE_FLAG, SilentSyncOutcome, UsageMonitorEngine,
    default_cli_config_dir, resolve_paths, run_statusline_bridge, to_monitor_snapshot,
};

use crate::state::{
    AppState, handle_platform_event, open_dashboard_window, open_floating_window,
    open_panel_window, open_settings_window,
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

    // 1b. Clean reversible bridge uninstall (invoked by Windows uninstaller or CLI).
    if args.iter().any(|a| a == "--uninstall-bridge") {
        let paths = resolve_paths(&PathResolverOptions {
            home_dir: arg_value(&args, "--home-dir").map(PathBuf::from),
            ..Default::default()
        });
        let cli_dir = default_cli_config_dir(&paths.home_dir);
        let app_exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(&args[0]));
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

    // 4. Status bar JSON output (Waybar / Polybar / scripts).
    if args.iter().any(|a| a == "--bar-json") {
        let use_demo = args.iter().any(|a| a == "--demo");
        let snapshot = if use_demo {
            MonitorSnapshot::demo_poc(0)
        } else {
            let mut engine = UsageMonitorEngine::new(build_cli_engine_options(&args));
            let report = engine.refresh_now(false);
            to_monitor_snapshot(&report, 1)
        };
        let metrics = snapshot.taskbar_metrics();
        let payload = serde_json::json!({
            "text": format!("{} {} · {} {} · {}", metrics.top_label, metrics.top_value, metrics.bottom_label, metrics.bottom_value, metrics.spend_value),
            "tooltip": metrics.tooltip,
            "todayUsd": snapshot.spend_day.estimated_cost_usd,
            "runningAgents": metrics.running_agents,
            "hasOfficialQuota": snapshot.quota.is_official_bridge_ready,
        });
        println!("{payload}");
        return;
    }

    let demo_mode = args.iter().any(|a| a == "--demo");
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
    let resolved_paths = resolve_paths(&engine_options.path_options);
    let mut prefs_store = PreferencesStore::new(resolved_paths.preferences_path);
    let mut initial_prefs = prefs_store.load();
    initial_prefs.launch_at_login = platform::is_autostart_enabled();
    if start_as_ball {
        initial_prefs.floating_mode = FloatingWidgetMode::Ball;
    }

    application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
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
                        "general" | "alerts" => SettingsTab::General,
                        _ => SettingsTab::MenuBar,
                    };
                }
                st
            });

            if initial_prefs.floating_widget_enabled {
                open_floating_window(&state_entity, cx);
            }

            if open_panel_on_start {
                #[cfg(target_os = "windows")]
                let anchor = {
                    let work = platform::windows::theme::primary_monitor_work_area();
                    PanelAnchor::TrayPoint {
                        x: work.right - 220,
                        y: work.bottom,
                    }
                };
                #[cfg(not(target_os = "windows"))]
                let anchor = PanelAnchor::TrayPoint { x: 800, y: 600 };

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
            }
        });
}
