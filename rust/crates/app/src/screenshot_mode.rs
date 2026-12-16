use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    App, AppContext, Bounds, Entity, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, point, px, size,
};
use platform::{PanelAnchor, PlatformHost};
use raw_window_handle::HasWindowHandle;
use usage_core::{AppPreferences, FloatingWidgetMode, MonitorSnapshot, ThemePreference};

use crate::state::AppState;
use crate::ui::dashboard::{DASHBOARD_HEIGHT_DIP, DASHBOARD_WIDTH_DIP, DashboardWindowView};
use crate::ui::floating_widget::{FloatingWidgetView, floating_window_size_dip};
use crate::ui::panel::{MainPanelView, PANEL_HEIGHT_DIP, PANEL_WIDTH_DIP};
use crate::ui::settings::{SETTINGS_HEIGHT_DIP, SETTINGS_WIDTH_DIP, SettingsTab, SettingsWindowView};

#[derive(Debug, Clone)]
pub struct ScreenshotConfig {
    pub out_dir: PathBuf,
    pub themes: Vec<ThemePreference>,
}

/// Runs deterministic in-process visual screenshot capture for all GPUI windows + native bars,
/// writes an offline comparison gallery (`index.html`), and exits GPUI cleanly.
pub fn run_screenshot_session(
    config: ScreenshotConfig,
    initial_prefs: AppPreferences,
    snapshot: MonitorSnapshot,
    cx: &mut App,
) {
    if let Err(err) = fs::create_dir_all(&config.out_dir) {
        eprintln!(
            "Failed to create screenshot dir {}: {err}",
            config.out_dir.display()
        );
        cx.quit();
        return;
    }

    let host = Arc::new(PlatformHost::noop());
    let state_entity: Entity<AppState> = cx.new(|_| {
        let mut st = AppState::new(host, None, initial_prefs.clone(), snapshot.clone());
        st.settings_tab = SettingsTab::MenuBar;
        st.screenshot_mode = true;
        st
    });

    cx.spawn(async move |cx| {
        let mut captured: Vec<(String, String)> = Vec::new();
        let mut failures: Vec<String> = Vec::new();

        let settle_primary = if cfg!(target_os = "macos") {
            // Allow cold Metal shader / pipeline warm-up on the first macOS GPUI window.
            Duration::from_millis(650)
        } else if cfg!(target_os = "linux") {
            Duration::from_millis(550)
        } else {
            Duration::from_millis(280)
        };
        let settle_after_refresh = if cfg!(target_os = "linux") {
            Duration::from_millis(400)
        } else if cfg!(target_os = "macos") {
            Duration::from_millis(250)
        } else {
            Duration::from_millis(180)
        };

        // 1. Export native taskbar dock (Windows) / 2x Retina menu bar (macOS) directly from offscreen vector renderer.
        let metrics = snapshot.taskbar_metrics_with_prefs(&initial_prefs);
        for &theme in &config.themes {
            let is_light = matches!(theme, ThemePreference::Light);
            let suffix = if is_light { "light" } else { "dark" };
            let bar_file = if cfg!(target_os = "windows") {
                Some((
                    format!("taskbar_dock_{suffix}.png"),
                    format!("Windows 任务栏双行嵌入（{}）", if is_light { "浅色" } else { "深色" }),
                ))
            } else if cfg!(target_os = "macos") {
                Some((
                    format!("menubar_{suffix}.png"),
                    format!("macOS 2x Retina 菜单栏（{}）", if is_light { "浅色" } else { "深色" }),
                ))
            } else {
                None
            };

            if let Some((filename, title)) = bar_file {
                let path = config.out_dir.join(&filename);
                match platform::export_native_bar_png(&path, &metrics, is_light) {
                    Ok(true) => {
                        println!("[screenshot] captured {filename}");
                        captured.push((filename, title));
                    }
                    Ok(false) => {}
                    Err(err) => {
                        let msg = format!("{filename}: {err}");
                        eprintln!("[screenshot] failed {msg}");
                        failures.push(msg);
                    }
                }
            }
        }

        // Write an early gallery after native bar export so partial artifacts still include index.html
        // if a headless VM lacks GPU/Metal support for GPUI windows.
        if !captured.is_empty() {
            let _ = write_comparison_html(&config.out_dir, &captured);
        }

        // 2. Capture cross-platform GPUI windows (Panel, Settings, Dashboard) for each requested theme.
        for &theme in &config.themes {
            let is_light = matches!(theme, ThemePreference::Light);
            let suffix = if is_light { "light" } else { "dark" };
            let theme_zh = if is_light { "浅色" } else { "深色" };

            let _ = cx.update(|cx| {
                state_entity.update(cx, |s, cx| {
                    s.prefs.theme = theme;
                    s.settings_tab = SettingsTab::MenuBar;
                    cx.notify();
                });
            });

            // 2a. Main Popup Panel
            {
                let filename = format!("panel_{suffix}.png");
                let path = config.out_dir.join(&filename);
                let panel_h = PANEL_HEIGHT_DIP;
                let work = platform::primary_work_area();
                let anchor = PanelAnchor::TrayPoint {
                    x: (work.left + 460).min(work.right - 40),
                    y: if cfg!(target_os = "macos") {
                        work.top + 8
                    } else {
                        work.bottom - 16
                    },
                };
                let st_view = state_entity.clone();
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(64.0), px(48.0)),
                        size: size(px(PANEL_WIDTH_DIP), px(panel_h)),
                    })),
                    titlebar: None,
                    focus: true,
                    show: true,
                    kind: WindowKind::PopUp,
                    is_movable: false,
                    is_resizable: false,
                    is_minimizable: false,
                    window_background: WindowBackgroundAppearance::Opaque,
                    app_id: Some("antigravity-usage-monitor.screenshot".to_string()),
                    ..Default::default()
                };

                if let Ok(handle) = cx
                    .open_window(opts, move |window, cx| {
                        cx.new(|cx| MainPanelView::new(st_view, anchor, window, cx))
                    })
                    .await
                {
                    cx.background_executor().timer(settle_primary).await;
                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, _| {
                            window.refresh();
                        });
                    });
                    cx.background_executor().timer(settle_after_refresh).await;

                    let cap_res = cx.update(|cx| {
                        handle.update(cx, |_, window, _| capture_gpui_window(window, &path))
                    });
                    match cap_res {
                        Ok(Ok(())) => {
                            println!("[screenshot] captured {filename}");
                            captured.push((filename, format!("主概览弹窗（{theme_zh}）")));
                        }
                        Ok(Err(err)) | Err(err) => {
                            let msg = format!("{filename}: {err}");
                            eprintln!("[screenshot] failed {msg}");
                            failures.push(msg);
                        }
                    }

                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    });
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                } else {
                    failures.push(format!("{filename}: failed to open window"));
                }
            }

            // 2b. Settings Center
            {
                let filename = format!("settings_{suffix}.png");
                let path = config.out_dir.join(&filename);
                let st_view = state_entity.clone();
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(64.0), px(48.0)),
                        size: size(px(SETTINGS_WIDTH_DIP), px(SETTINGS_HEIGHT_DIP)),
                    })),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Antigravity Usage Monitor 设置中心".into()),
                        appears_transparent: false,
                        ..Default::default()
                    }),
                    focus: true,
                    show: true,
                    kind: WindowKind::Normal,
                    is_movable: true,
                    is_resizable: false,
                    is_minimizable: false,
                    window_background: WindowBackgroundAppearance::Opaque,
                    app_id: Some("antigravity-usage-monitor.settings".to_string()),
                    ..Default::default()
                };

                if let Ok(handle) = cx
                    .open_window(opts, move |window, cx| {
                        cx.new(|cx| SettingsWindowView::new(st_view, window, cx))
                    })
                    .await
                {
                    cx.background_executor().timer(settle_primary).await;
                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, _| window.refresh());
                    });
                    cx.background_executor().timer(settle_after_refresh).await;

                    let cap_res = cx.update(|cx| {
                        handle.update(cx, |_, window, _| capture_gpui_window(window, &path))
                    });
                    match cap_res {
                        Ok(Ok(())) => {
                            println!("[screenshot] captured {filename}");
                            captured.push((filename, format!("设置中心（{theme_zh}）")));
                        }
                        Ok(Err(err)) | Err(err) => {
                            let msg = format!("{filename}: {err}");
                            eprintln!("[screenshot] failed {msg}");
                            failures.push(msg);
                        }
                    }

                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    });
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                } else {
                    failures.push(format!("{filename}: failed to open window"));
                }
            }

            // 2c. Fullscreen Analytics Dashboard
            {
                let filename = format!("dashboard_{suffix}.png");
                let path = config.out_dir.join(&filename);
                let st_view = state_entity.clone();
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(32.0), px(28.0)),
                        size: size(px(DASHBOARD_WIDTH_DIP), px(DASHBOARD_HEIGHT_DIP)),
                    })),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Antigravity Usage Monitor · 详情仪表盘".into()),
                        appears_transparent: false,
                        ..Default::default()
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

                if let Ok(handle) = cx
                    .open_window(opts, move |window, cx| {
                        cx.new(|cx| DashboardWindowView::new(st_view, window, cx))
                    })
                    .await
                {
                    cx.background_executor().timer(settle_primary).await;
                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, _| window.refresh());
                    });
                    cx.background_executor().timer(settle_after_refresh).await;

                    let cap_res = cx.update(|cx| {
                        handle.update(cx, |_, window, _| capture_gpui_window(window, &path))
                    });
                    match cap_res {
                        Ok(Ok(())) => {
                            println!("[screenshot] captured {filename}");
                            captured.push((filename, format!("详情仪表盘（{theme_zh}）")));
                        }
                        Ok(Err(err)) | Err(err) => {
                            let msg = format!("{filename}: {err}");
                            eprintln!("[screenshot] failed {msg}");
                            failures.push(msg);
                        }
                    }

                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    });
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                } else {
                    failures.push(format!("{filename}: failed to open window"));
                }
            }
        }

        // 3. Desktop Floating Widgets (Windows & Linux only; macOS intentionally has no floating widget).
        if platform::desktop_capabilities().supports_floating_widget {
            for (mode, filename, label) in [
                (
                    FloatingWidgetMode::Capsule,
                    "floating_capsule.png",
                    "桌面悬浮胶囊",
                ),
                (FloatingWidgetMode::Ball, "floating_ball.png", "桌面悬浮球"),
            ] {
                let path = config.out_dir.join(filename);
                let _ = cx.update(|cx| {
                    state_entity.update(cx, |s, cx| {
                        s.prefs.floating_widget_enabled = true;
                        s.prefs.floating_mode = mode;
                        s.prefs.floating_auto_hide_on_edge = false;
                        cx.notify();
                    });
                });

                let (w_dip, h_dip) = floating_window_size_dip(mode, &metrics);
                let st_view = state_entity.clone();
                let opts = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(120.0), px(120.0)),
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

                if let Ok(handle) = cx
                    .open_window(opts, move |window, cx| {
                        cx.new(|cx| FloatingWidgetView::new(st_view, window, cx))
                    })
                    .await
                {
                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |view, window, cx| {
                            view.apply_post_open_window_style(window, cx);
                            window.refresh();
                        });
                    });
                    cx.background_executor().timer(settle_primary).await;
                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, _| window.refresh());
                    });
                    cx.background_executor().timer(settle_after_refresh).await;

                    let cap_res = cx.update(|cx| {
                        handle.update(cx, |_, window, _| capture_gpui_window(window, &path))
                    });
                    match cap_res {
                        Ok(Ok(())) => {
                            println!("[screenshot] captured {filename}");
                            captured.push((filename.to_string(), label.to_string()));
                        }
                        Ok(Err(err)) | Err(err) => {
                            let msg = format!("{filename}: {err}");
                            eprintln!("[screenshot] failed {msg}");
                            failures.push(msg);
                        }
                    }

                    let _ = cx.update(|cx| {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    });
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                } else {
                    failures.push(format!("{filename}: failed to open window"));
                }
            }
        }

        // 4. Generate offline HTML comparison page (`index.html`).
        if let Err(err) = write_comparison_html(&config.out_dir, &captured) {
            eprintln!("[screenshot] failed to write index.html: {err}");
        } else {
            println!(
                "[screenshot] wrote comparison gallery {}",
                config.out_dir.join("index.html").display()
            );
        }

        println!(
            "[screenshot] summary: {} captured, {} failed",
            captured.len(),
            failures.len()
        );

        let _ = cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Captures a live GPUI window into a PNG file via native OS window capture:
/// Win32 `PrintWindow(PW_RENDERFULLCONTENT)` on Windows, own-process `CGWindowListCreateImage` /
/// `NSView` snapshot on macOS (zero TCC), and `x11rb::get_image` on Linux Xvfb.
fn capture_gpui_window(window: &Window, path: &Path) -> anyhow::Result<()> {
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|e| anyhow::anyhow!("HasWindowHandle failed: {e}"))?;
    platform::capture_native_window_png(handle.as_raw(), path)
}

fn write_comparison_html(out_dir: &Path, items: &[(String, String)]) -> anyhow::Result<()> {
    let os_label = platform::desktop_capabilities().os_label;
    let mut cards = String::new();
    for (file, title) in items {
        cards.push_str(&format!(
            r#"<article class="card">
  <header><h3>{title}</h3><code>{file}</code></header>
  <div class="frame"><img src="{file}" alt="{title}" loading="lazy" /></div>
</article>
"#
        ));
    }

    let html = format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>Antigravity Usage Monitor — {os_label} 视觉截图对比</title>
<style>
  :root {{ color-scheme: dark; }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    padding: 28px;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI Variable Text", "Segoe UI", "Noto Sans CJK SC", sans-serif;
    background: #0e1117;
    color: #e6edf3;
  }}
  .top {{
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: 16px;
    margin-bottom: 24px;
    border-bottom: 1px solid rgba(255,255,255,0.1);
    padding-bottom: 14px;
  }}
  .top h1 {{ margin: 0; font-size: 20px; font-weight: 600; }}
  .badge {{
    padding: 4px 10px;
    border-radius: 999px;
    background: rgba(79, 140, 255, 0.2);
    border: 1px solid rgba(79, 140, 255, 0.45);
    color: #b7d3ff;
    font-size: 12px;
    font-weight: 600;
  }}
  .grid {{
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(460px, 1fr));
    gap: 20px;
  }}
  .card {{
    background: #161b22;
    border: 1px solid rgba(255,255,255,0.1);
    border-radius: 12px;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }}
  .card header {{
    padding: 12px 16px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    border-bottom: 1px solid rgba(255,255,255,0.08);
  }}
  .card h3 {{ margin: 0; font-size: 14px; font-weight: 600; }}
  .card code {{
    font-size: 11px;
    color: #8b949e;
    background: rgba(255,255,255,0.06);
    padding: 2px 7px;
    border-radius: 6px;
  }}
  .frame {{
    padding: 18px;
    display: flex;
    align-items: center;
    justify-content: center;
    background:
      linear-gradient(45deg, #1b2029 25%, transparent 25%),
      linear-gradient(-45deg, #1b2029 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, #1b2029 75%),
      linear-gradient(-45deg, transparent 75%, #1b2029 75%);
    background-size: 16px 16px;
    background-position: 0 0, 0 8px, 8px -8px, -8px 0;
    background-color: #131720;
    min-height: 120px;
  }}
  .frame img {{
    max-width: 100%;
    height: auto;
    border-radius: 8px;
    box-shadow: 0 10px 28px rgba(0, 0, 0, 0.45);
  }}
</style>
</head>
<body>
  <div class="top">
    <h1>✦ Antigravity Usage Monitor · 视觉截图对比</h1>
    <span class="badge">{os_label} · {} 张截图</span>
  </div>
  <main class="grid">
    {cards}
  </main>
</body>
</html>
"#,
        items.len()
    );

    fs::write(out_dir.join("index.html"), html)?;
    Ok(())
}
