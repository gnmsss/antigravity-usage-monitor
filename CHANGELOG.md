# Changelog

[中文更新日志](CHANGELOG.zh-CN.md)

All notable changes to this project are documented in this file.
The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [0.8.0] - 2026-12-17

### Added

- **Optional Private Group Hub — Shared Pool (Family Group) & Independent Pool (Multi-Account / Multi-Device)**
  - Added zero-dependency `hub/` private backend sharing one unified `/api/v1` protocol and built-in responsive Light/Dark Web Dashboard + Admin Panel across two deployment targets:
    - **Cloudflare Workers + D1** (`hub/wrangler.jsonc`, `hub/src/worker.mjs`): $0 free tier (100k req/day + 5 GB D1), self-deployed per group.
    - **Docker / VPS / LAN NAS + SQLite WAL** (`hub/Dockerfile`, `hub/docker-compose.yml`, `hub/src/server.mjs`): zero npm dependencies, zero request limits.
  - Supports **three seamless modes in one single desktop client** (configured under **Settings › Group Sync**):
    - **Standalone Mode (default)**: 100% local-only, zero outbound sync requests.
    - **Shared Pool Mode**: aggregates family group usage into Gemini & 3P(Claude) pools, tracks per-member share % vs quota %, enforces monotonic high-watermark anti-deletion accounting, and auto-skips upload when switched to a non-bound personal account.
    - **Independent Pool Mode**: tracks independent 5h/weekly quotas across multiple accounts/devices and aggregates multi-device spend under each account.
  - Added one-click invite-code joining (`aum-hub://join?d=...`), manual Cloudflare/VPS URL + Token setup, local raw JSON privacy-audit viewer, single-POST bidirectional dirty-only sync (bypassing system proxy for localhost/LAN NAS), CLI subcommands (`--hub-join`, `--hub-sync-once`), and live Group Hub cards inside the main panel & fullscreen Dashboard.
- **Group Hub Multi-Channel Webhook Alerts & 0-Token `PreInvocation` Auto-Lock Guard**
  - Added multi-channel Webhook alerting in `hub/` (`hub/src/webhooks.mjs`) with automatic format detection for **Feishu / Lark, DingTalk, WeCom, Discord, Telegram (`telegram://<botToken>/<chatId>`), and Generic JSON**, HTTPS enforcement, 4-hour alert deduplication, one-click **Test Webhook** (`POST /api/v1/admin/groups/:id/test-webhook`), and an inline rules & audit-event panel in the Web Admin Dashboard.
  - Added optional **0-Token `PreInvocation` Guard Hook** (`--family-guard`) backed by Antigravity's official `~/.gemini/config/hooks.json` `PreInvocation` contract: blocks over-quota or admin-locked shared-pool members *before* the model call is invoked (0 tokens spent), enforces Gemini vs 3P(Claude) dual-pool isolation, automatically exempts group admins and non-bound personal accounts, live-refreshes via `POST /api/v1/guard` so admin unlocks take effect on the very next prompt, and strictly reads only `modelName` (never conversation prompts).
  - Added one-click reversible install/uninstall controls under **Settings › Group Sync** and automatic cleanup inside `--uninstall-bridge`.

## [0.7.1] - 2026-12-17

### Added

- **Cross-Platform In-App Online Self-Updater (Windows / macOS / Linux)**
  - Added fail-closed GitHub Releases update checker & installer across all three platforms in the Rust + GPUI desktop client (matching Swift 6 app parity): strict HTTPS host allowlist (`github.com` / `*.githubusercontent.com` across all redirect hops), mandatory `SHA256SUMS.txt` verification, system proxy auto-detection (env vars + Windows Registry Internet Settings + macOS `scutil --proxy`), real-time download progress bar, collapsible localized release notes, skip-version option, 4-hour background auto-check, native update notification, and panel footer update badge.
  - Supports atomic in-place upgrade & relaunch for Windows Portable ZIP / per-user NSIS / per-user MSI, macOS `.app` bundle (with symlink rejection, `CFBundleIdentifier` check & strict `codesign --verify --deep --strict`), Linux AppImage (`$APPIMAGE` single-file atomic swap), and user-writable Linux tarballs, while cleanly guiding read-only system `.deb`/`.rpm` installs.
  - Added `--check-update` headless CLI subcommand for scripted update verification.
- **Full Distribution Formats & Package Manager Channels**
  - Added native **Windows ARM64** (`win-arm64.msi`, `-setup.exe`, `-portable.zip`) and **Linux ARM64** (`linux-aarch64`) builds to the Release CI matrix.
  - Added **Linux `.deb`**, **Linux `.rpm`** (Fedora / RHEL / openSUSE), and universal **Linux `.AppImage`** builds for both `x86_64` and `aarch64`.
  - Added repository-hosted **macOS Homebrew Tap** (`Casks/antigravity-usage-monitor.rb` & `Casks/antigravity-usage-monitor-rust.rb`), **Windows Scoop Bucket** (`bucket/antigravity-usage-monitor.json`), **Windows Winget v1.6** multi-file manifests (`packaging/winget/`), **Arch Linux AUR** (`packaging/aur/PKGBUILD` & `.SRCINFO`), and automated manifest generator (`Scripts/update-package-manifests.sh`).

### Fixed

- **Swift macOS `UpdateChecker` Fork Alignment**
  - Updated Swift `UpdateChecker` default release endpoint to `gnmsss/antigravity-usage-monitor` and explicitly excluded `*-Rust-*` macOS archives so the Swift client always upgrades to the matching Swift macOS build.

## [0.7.0] - 2026-12-17

### Added

- **Pure Rust + GPUI native cross-platform desktop client (Windows / macOS / Linux)**
  - Introduces the zero-runtime `rust/` workspace (`usage-core`, `platform`, `app`) while keeping the original upstream [cassianpan/antigravity-usage-monitor](https://github.com/cassianpan/antigravity-usage-monitor) Swift 6 macOS app and Antigravity MCP plugin fully intact, sharing 100% parity on pricing catalogs, collaboration topology merging, routing-anomaly detection, and official quota safe-pace math.
  - Preserves strict data-source separation and privacy boundaries: official quota percentages come exclusively from the reversible `agy` CLI `statusLine` bridge snapshot (never fabricated), and local analytics perform read-only parsing of `transcript.jsonl`, `UsageLedger`, and SQLite metadata/enums without ever reading conversation content, sniffing traffic, or calling undocumented endpoints.
- **Native desktop integration across all three OSes**
  - **Windows 11/10**: DLL-injection-free Direct2D/DirectWrite dual-row taskbar dock (adaptive light/dark + horizontal offset adjustment), system tray icon, desktop floating capsule & ball (edge auto-tuck + explicit show/hide toggle), ConPTY + Win32 Job Object zero-orphan silent quota sync, portable `.zip`, and per-user NSIS installer (`-setup.exe`).
  - **macOS 15+ (Apple Silicon & Intel)**: Pure menu-bar client with 2x Retina CoreGraphics rendering (tilted 4-point star spin, breathing agent dot, dual-row metrics; desktop floating widget intentionally omitted on macOS), `openpty` + `kqueue` watchdog sync, `SMAppService`/LaunchAgent login items, `UNUserNotificationCenter` alerts, and both `arm64` & `x64` `.dmg`/`.zip` packages.
  - **Linux (X11 / Wayland)**: D-Bus `StatusNotifierItem` with `X-Ayatana-Label` live top-bar text, `--bar-json` CLI output for Waybar & KDE Plasma 6 Plasmoid, X11/Wayland floating widget (graceful top-bar fallback on GNOME Wayland), `openpty` + `PR_SET_PDEATHSIG` sync, and `.tar.gz` archive.
- **Light/Dark themes, explicit floating-widget toggle, and 3-OS visual CI screenshots**
  - Full Light & Dark theme support (plus follow-system) across the popup panel, Settings Center, fullscreen analytics Dashboard, and native window titlebars.
  - Dedicated show/hide controls for the desktop floating widget across Settings (`[ Show | Hide ]`), the main panel header pill, and native context menus.
  - Built-in `--screenshot-dir <dir>` and `--theme dark|light` visual capture mode with offline `index.html` comparison gallery, wired into 3-OS GitHub Actions CI & Release workflows.

## [0.6.4] - 2026-12-16

### Added

- **`agy` CLI runner source labeling and live menu bar running count (#30)**
  - Adds read-only process-tree caller classification across Swift (`CLIRunnerClassifier`) and Antigravity Plugin using a closed per-runtime flag allowlist and kernel `ps comm` path boundaries (never reading prompt payloads), tagging CLI processes and sessions with their invoking skill/script or host app (e.g., `CLI · task-review`, `Terminal`, `Antigravity`) and working directory.
  - Inspects open `presence/<uuid>.lock` and `conversations/<uuid>.db*` descriptors via Darwin `PROC_PIDLISTFDS` to match live `agy` CLI processes to exact conversations, includes active headless `agy` runners in the macOS menu bar running-agent count before SQLite flips to `RUNNING`, and renders unattributed multi-process DB sessions once at the source level instead of duplicating them across process rows.
- **Explicit `conversationId` pinning on `open_usage_dashboard` (#30)**
  - Accepts an optional `conversationId` argument on `open_usage_dashboard` to pin the plugin dashboard or side pane to a specific conversation across refreshes until the user clicks **Follow latest**.

### Fixed

- **Raise the minimum `streamingMs` threshold for routing-anomaly TPS baselines to `1000ms` (#29)**
  - Excludes sub-second streaming bursts (`streamingMs < 1000ms`) from 30-day personal output-speed baselines and drift checks across Swift, Antigravity Plugin, and shared parity fixtures, preventing short responses from inflating speed ratios.
- **Fix right side-pane default focus priority and honest focus labels (#30)**
  - Prioritizes Desktop conversations by default (running Desktop including subagents → Desktop active within 2 hours including subtree updates → other running sessions → snapshot → latest top-level), preventing background `agy` CLI runs from stealing Desktop side-pane focus; shows **Latest / Recent session / Selected session** unless explicitly pinned with `conversationId` (**Current / Current session**).
- **Fix missing conversation titles, mirrored CLI double-counting, and orphan `type-22` derived desktop trajectories (#30)**
  - Keeps empty titles empty until final display fallback so cross-DB merges no longer overwrite real Desktop titles with `shortId`; excludes `CORTEX_TRAJECTORY_SOURCE_CLI` mirror rows in the Desktop DB from Desktop running counts; raises SQLite read-only `busy_timeout` to `500ms`; adds `RunningAgentDetector.loadKnownTitles` in Swift for idle session title lookup.
  - Decodes `parent_references` (protobuf field 6 UUID) for `trajectory_type = 22` rows in `conversations/<id>.db` across Swift and Plugin, folding derived desktop child trajectories under their titled parent conversations and backfilling empty `parent_conversation_id` entries while preserving existing non-empty parents.

## [0.6.3] - 2026-12-15

### Fixed

- **Refine model anomaly copy, add lower-tier target model matching, and support click-to-mark-read across Swift and Plugin (#27)**
  - Rewrites anomaly badges, hover summaries, settings labels, and notifications in both the macOS menu bar app and Antigravity plugin into plain, direct copy without exposing internal DB or routing jargon.
  - Matches suspected downgrade windows against personal 30-day P10–P90 baselines of lower-tier models in the same family; labels the likely target model (e.g., `Gemini 4 Hydrogen`) only when metrics clearly fit with no contradiction or tie, collapsing cross-family effort tiers while leaving unmatched outliers silent.
  - Adds event-key read tracking anchored on confirmation turns (30-day TTL / 300-entry cap): clicking the macOS menu bar header badge clears read alerts from both the header and the 24h running-agent tooltip, while clicking the plugin badge expands anomalous request details and marks the session read (syncing read keys read-only from the macOS app and preserving full per-request details).

## [0.6.2] - 2026-12-14

### Fixed

- **Fix disappearing model collaboration source attribution ("Swarm / Teamwork / Subagent") and refactor topology caching across Swift and Plugin (#25 / #26)**
  - Persists privacy-safe collaboration topology (`parentConversationId`, `rootConversationId`, `nestingDepth`, 4-state `mode`, and `isBuiltinSubagent`) in standalone `usage-monitor-topology-v1.json` (`0600` atomic writes, future-version read-only, zero changes to `UsageLedger` v1 or `SourceAttributionStore` v1), so cold starts, SQLite lock contention, or DB history cleanup no longer erase model source breakdowns.
  - Verifies SQLite `SQLITE_DONE` completion and pre/post `(db, -wal, -shm, -journal)` file signatures with symlink refusal; caches raw SQLite rows only, falls back cleanly on `SQLITE_BUSY` without advancing signatures, removes the plugin `LIMIT 2000` cap, merges all Desktop DB candidates, and reconciles duplicate desktop running statuses by nanosecond timestamp precision.
  - Unifies Swift and Plugin topology resolution with ancestor-chain validation on reparenting, verified via shared parity fixtures (`shared/topology-merge-fixtures.json`).

## [0.6.1] - 2026-12-13

### Fixed

- **Suppress false routing-anomaly alerts on intentional Plan Mode and user-triggered short switches (#24)**
  - Extracts non-persisted `TurnSwitchSignal` markers (`USER_INPUT` / `USER_EXPLICIT`, `enter_plan_mode`, and `exit_plan_mode`, including tool-only transcript entries, ordered mode transitions, and `CHECKPOINT` accounting records) from `transcript.jsonl` without reading prompts or altering `UsageLedger` v1 or DB-only `evidenceByConversationId`.
  - Downgrades brief 1–2 turn `A → B → A` transitions (`transient_downgrade_dip`) to neutral `model_switch` when both entry and exit boundaries are explained intentionally, while keeping single-sided/silent downgrades, `model_field_mismatch`, `thinking_dropped`, and `telemetry_drift` intact across both Swift and Antigravity Plugin.

## [0.6.0] - 2026-12-13

### Added

- **Silent discovery & per-source controls for external isolated `agy` data directories (#21 / #22)**
  - Automatically discovers T3 Code (`~/.t3/userdata/providers/antigravity/*/antigravity-acp`) and running `agy` processes configured with `--gemini-dir` / `--app-data-dir`, silently registering discovered roots as enabled (with weekly quota calibration excluded by default) and migrating any legacy pending entries cleanly on load.
  - Reworks **Settings › Data › Data Sources** into a unified grouped list with one-click scanning, hidden-directory folder picker, bounded 4-depth / 300-directory preflight inspection, inline rename, per-source enable/remove switches (`ignoredPaths` suppresses automatic rediscovery), and per-source quota calibration toggles.
  - Disabling or removing an external source immediately excludes its sessions, spend, and calibration contribution from active views while preserving historical records in `UsageLedger` v1 and `usage-monitor-attribution-v1.json` (retaining legacy UUID source IDs and `retiredIdsByPath` so re-enabling or re-adding restores history cleanly).
  - Antigravity Plugin hot-reloads `usage-monitor-sources-v1.json` alongside `AUM_EXTRA_DATA_DIRS`, renders concrete source labels/filters, migrates archived aliases (`retiredIdsByPath`, env/config transitions, Darwin `/private/{var,tmp,etc}`), distinguishes safely missing directories from symlink replacements, and enforces symlink-free filesystem & SQLite access.
- **Dual-end model routing anomaly & suspected drift detection (#20 / #23)**
  - Implements deterministic hard-anomaly detection (same-turn model field conflicts, explicit zero thinking tokens on reasoning models, and brief 1–2 turn downgrade dips followed by recovery) and multi-turn personal-baseline drift detection (consecutive low-thinking turns with effective output speed or TTFT anomalies against a trailing 30-day same-model baseline) using read-only in-memory telemetry sidecars without altering `UsageLedger` v1.
  - Neutral mid-session manual model switches remain unflagged; the macOS menu bar stays clutter-free during normal usage and surfaces compact header pills, hover evidence, and deduplicated notifications for hard anomalies (toggleable in **Settings › General**).
  - Antigravity Plugin exposes per-turn routing tags, anomaly filters, and baseline comparison tooltips, bumping the MCP App resource URI to `dashboard-v13.html` (retaining `dashboard-v12.html` and earlier compatibility) with a `< 500 KB` bundle guard.

## [0.5.1] - 2026-12-13

### Fixed

- **Fixed unreadable white-on-white Billing Day dropdown on Windows in Antigravity Plugin**
  - Replaces the native `<select>` element in the plugin footer with a custom floating dropdown portal styled by dedicated light/dark surface tokens, eliminating Chromium's Windows popup compositing issue where translucent dark backgrounds turned opaque white with white text.
  - Supports upward/downward auto-flipping within viewport bounds, keyboard navigation (`Arrow`, `Home`/`End`, `PageUp`/`PageDown`, `Enter`/`Space`, `Escape`, and `Tab` focus restoration), outside-click and window-blur dismissal, and open/scroll state preservation across background silent refreshes.
  - Bumps the MCP App resource URI to `dashboard-v11.html` (preserving `dashboard-v10.html` and earlier compatibility).

## [0.5.0] - 2026-12-12

### Added

- **Dual-end collaboration source attribution & model-drift detection (#19)**
  - Reads local `conversation_summaries.db` (`conversation_id`, `parent_conversation_id`, `agent_name`, `nesting_depth` with `PRAGMA table_info` schema guard and symlink refusal) alongside `.system_generated/swarm/swarm.json` to classify conversations identically across Swift and Plugin into four buckets: **Solo**, **Swarm**, **Teamwork**, and **Subagent**.
  - Extracts enum-only `tool_calls[].name` during incremental `transcript.jsonl` parsing (never reads prompts, command arguments, or credentials; `UsageLedger` v1 schema remains unchanged) to compute each active session's latest tool action and trailing 1-hour coarse tool counts (edit / command / read).
  - Compares root session primary model against child dominant model to flag cross-tier **Model Drift** when subagents diverge from the parent model.
- **Zero-noise macOS menu bar hover transparency (unchanged main panel layout)**
  - **Model source attribution**: Hovering a model row or the "Other N models" popover appends source shares and subagent counts only when non-solo usage exists (e.g. `Source: Teamwork 93.7% (24 sub) · Subagent 6.3%`); solo-only models remain untouched.
  - **Running agent activity hover**: Hovering the running-agents badge displays current model, today's spend/turns, latest context size, latest tool name, trailing 1h edit/command/read counts, silence age, and child model-drift hints.
- **Antigravity Plugin Dashboard collaboration breakdown & grouped session tree**
  - Adds a compact 4-color **By Collaboration** strip below Model Breakdown (rendered only when multi-agent usage exists) and mirrors model source attribution in hover tooltips.
  - Adds a **Grouped / Flat** toggle to the wide Sessions table: grouped mode rolls multi-level subagents into their root session with subtree cost/tokens/recency ranking, `Teamwork / Swarm` & `Drift` badges, expandable child rows, and full child-session selection support (`outputSpeed`, `contextSummary`, `peakRequest`).
  - Bumps the MCP App resource URI to `dashboard-v10.html` (preserving `dashboard-v9.html` and earlier compatibility).

## [0.4.0] - 2026-12-11

### Added

- **Per-request breakdown & single-bar session context view in Antigravity Plugin (#18)**
  - Adds an on-demand app-only `app_get_session_requests` MCP tool derived strictly from local read-only transcripts and SQLite numeric telemetry (zero network calls, no prompt/message reading).
  - Adds a unified single-bar context indicator in both the wide dashboard and right sidebar showing current occupation against the model's context window (e.g. `1M`), a 4-segment breakdown (Historical cache / New input / Thinking / Reply), session peak marker, and detected compaction count with one-click filtering.
  - Adds a default-collapsed per-request breakdown panel styled with the project's native chevron headers: displays the session's single most expensive request cost on the collapsed bar (controllable via a new **Show peak request cost when collapsed** toggle in macOS App `Settings › General › Antigravity plugin`, synced live via `UserDefaults`), and expands into a bounded 6-column sortable table with a 1-line detail footer (wide) or Top 5 / Compactions list (sidebar).
  - Bumps the MCP App resource URI to `dashboard-v9.html` while keeping `dashboard-v8.html` backward compatibility.
- **Automatic plugin hot-reload via `agy plugin` CLI**
  - After installing or updating the bundled Antigravity plugin from the macOS app (manual click or startup auto-sync), runs `agy plugin disable/enable` in a timeout-guarded `PosixSpawn` process group with non-blocking pipe draining, preserving explicitly disabled user settings and gracefully falling back to manual reload hints when `agy` is unavailable.

## [0.3.5] - 2026-12-10

### Fixed & Improved

- **Fixed macOS background official quota sync delays and weekly estimate drift**
  - Tracks token growth against the last successful sync (`lastSyncedTotalTokens`) instead of overwriting every 30s local scan, triggers background sync after 60s when active (180s when idle), and widens the `agy` probe timeout to 22s to avoid silent timeouts on slow networks.
  - Opening the menu bar panel now forces a refresh immediately whenever the snapshot is missing or ≥ 60s old (with a 15s debounce), bypassing the routine background throttle.
  - Writes calibrated `savedFullWeekCostUSD` / `savedFullWeekTokens` even while `usedPriorOnly` is active so the plugin stays aligned with the macOS app's weekly projection.
- **Faster Antigravity plugin auto-refresh & deadlock protection**
  - Replaces the fixed 30s interval with dynamic silent polling (5s while active, 15s while idle) and triggers resume refreshes on `window.focus`, `pageshow`, and sidebar expansion from hidden width (3s cooldown).
  - Adds a 12s timeout around `app.callServerTool` so dropped host responses can never lock refresh flags permanently, and bumps the MCP App resource URI to `dashboard-v8.html` (retaining `dashboard-v7.html` compatibility) to bust stale UI caches.

## [0.3.4] - 2026-12-09

### Fixed & Improved

- **Corrected Monthly and Weekly spend projection & remaining calculations (macOS App + Plugin)**
  - Billing-cycle monthly projections now extrapolate strictly from actual cycle pace using exact elapsed time (with a trailing 7-day average stabilizer during the first 3 days) instead of multiplying weekly full capacity by `30 / 7`, preventing expired prior-week quota from inflating monthly remaining amounts.
  - Weekly remaining estimates now scale directly with the official remaining quota fraction `(1 − u) × fullWeek` (falling back to Gemini-only spend when the snapshot is stale or unavailable), eliminating distortion from third-party models or cross-device usage.
  - Expired `officialWeeklyResetTime` anchors now advance by 7-day multiples to determine the new week start instead of falling back to a rolling 7-day window while awaiting the next sync.
- **Hardened `QuotaEstimator` calibration & reset anomaly handling (v1 backward compatible)**
  - Blends Theil-Sen slope with weekly cumulative ratio weighted by sample span (falling back to pure slope on detected intercept offsets) and archives the blended estimate on rollover, preventing short-window model-mix shifts from overestimating full weekly capacity.
  - Adds a minimum-span gate and span-adaptive thresholds to Regime Shift detection, sharply reducing false regime shifts during heavy early-week usage.
  - Handles mid-cycle quota bounces with two-tier debouncing (including two-reading confirmation for `u == 0`), separates out-of-order stale snapshots from early resets and non-weekly anchor drifts using snapshot capture timestamps, resets priors cleanly on `plan_tier` changes, and applies exponential backoff for expired-reset background syncs.

## [0.3.3] - 2026-12-07

### Removed

- **Retired the temporary background safety-audit overhead monitor (#16)**
  - Following Antigravity's server-side shutdown of the background safety-audit pipeline (`agy_tool_safety` / `sir_flash_lite` / `severe_internal_risks_agy`), removes the temporary safety-audit log tailer, collapsible **Safety audit** section, menu bar `AUDIT` column, and density preferences from both the macOS app and the Antigravity plugin.
  - Renames the plugin MCP tool from `get_quota_and_audit` to `get_quota` (while retaining a silent handler alias for in-flight conversations) and bumps the MCP App resource URI to `dashboard-v7.html`.
  - **Optional leftover ledger cleanup**: Previous versions persisted numeric audit telemetry to `usage-monitor-safety-audit-v1.json`. This file is no longer read or written; you can safely delete it to reclaim disk space:
    - macOS App: `rm -f ~/Library/Application\ Support/AntigravityUsageMonitor/usage-monitor-safety-audit-v1.json`
    - Plugin (macOS / Linux): `rm -f ~/.gemini/antigravity/plugin_data/antigravity-usage-monitor/usage-monitor-safety-audit-v1.json ~/.gemini/antigravity/plugin-data/antigravity-usage-monitor/usage-monitor-safety-audit-v1.json`
    - Plugin (Windows PowerShell): `Remove-Item -ErrorAction SilentlyContinue "$env:USERPROFILE\.gemini\antigravity\plugin_data\antigravity-usage-monitor\usage-monitor-safety-audit-v1.json", "$env:USERPROFILE\.gemini\antigravity\plugin-data\antigravity-usage-monitor\usage-monitor-safety-audit-v1.json"`

## [0.3.2] - 2026-12-02

### Added & Improved

- **Desktop + `agy CLI` dual-source transcript scanning & session source tags (#14)**
  - Both the macOS app (`TranscriptIndex`) and the Antigravity plugin (`paths.ts` / `transcript.ts` / `engine.ts`) now scan `~/.gemini/antigravity/{brain,conversations}` alongside `~/.gemini/antigravity-cli/{brain,conversations}`, pairing each session with its same-source SQLite DB for exact streaming telemetry, thinking tokens, and model resolution while keeping custom `AUM_BRAIN_DIR` overrides isolated.
  - Existing `usage-monitor-ledger-v1.json` remains backward compatible and automatically backfills historical CLI sessions on first refresh.
  - The plugin dashboard surfaces compact `CLI` / `Desktop` source tags on the focused session, sessions table, narrow current session, and session switcher, and supports filtering sessions by source (`cli` / `desktop`).
- **Plugin output speed telemetry section & narrow dual-column layout fix**
  - Adds the per-session Output Speed section (recent tok/s, average TTFT, interactive sparkline/dot plot) to the Antigravity plugin sidebar and wide rail.
  - Fixes narrow two-column dashboard layout clipping in the Sessions section so the header stays single-line and numeric columns (`Tokens`, `Cache`, `Est. Cost`, `Updated`) never overlap.

## [0.3.1] - 2026-12-02

### Fixed & Improved

- **Fixed Swift 6 MainActor isolation crash on launch (#7)**
  - Moves the `UNUserNotificationCenter.getNotificationSettings` callback into a `nonisolated` helper so callbacks on UserNotifications' background queue no longer trigger `_dispatch_assert_queue_fail` (`SIGTRAP`).
- **Hardened Antigravity plugin upgrades, version-skew protection & silent sync**
  - Freezes the matching `app.html` and boot `plugin.json` version in memory at MCP server startup (preserving `AUM_PLUGIN_APP_HTML` dev hot-read) to eliminate old-server + new-UI skew, and surfaces a non-blocking top banner whenever the on-disk plugin version changes.
  - Uses macOS native single-syscall `RENAME_SWAP` in `AntigravityPluginInstaller.installOrUpdate()` (falling back to two-step backup swap on `ENOTSUP`) paired with a `500ms` confirmation re-check in `startUninstallWatchdog`.
  - Automatically syncs an already-installed plugin in the background when the macOS app launches with a newer bundled plugin (with downgrade protection and operation serialization).
- **Improved `fnm` / `mise` Node.js discovery, absolute path binding & Settings layout**
  - Expands `locateNodeBinary()` to cover `~/Library/Application Support/fnm`, `~/.local/share/fnm`, and `~/.local/share/mise`, sorts versioned installs by numeric SemVer descending while skipping ephemeral `fnm_multishells` paths, validates standalone execution (`>= 20`), injects the resolved stable Node path into the installed `mcp_config.json`, and flags broken configured paths in Settings.
  - Enables vertical scroll indicators and increases Settings window height to `520px` so warnings and plugin update feedback are never clipped.

## [0.3.0] - 2026-12-02

### Added

- **Read-only conversation DB telemetry enrichment (macOS App + Plugin, zero dependencies)**
  - Keeps `transcript.jsonl` + `UsageLedger` as the primary ledger while reading `~/.gemini/antigravity/conversations/<id>.db` (`gen_metadata`) strictly read-only (`immutable=1` for closed WAL DBs, `mode=ro` for active WALs, symlink refusal, ordered lookahead matching on `(inputTokens, cacheReadTokens, outputTokens)`, silent fallback on missing or malformed DBs).
  - **Exact streaming output speed & mean TTFT (macOS App)**: Switches from timestamp-diff approximation to exact streaming throughput (dropping the `~` prefix, numerator inclusive of thinking tokens) and displays mean time-to-first-token (`TTFT`) when at least 3 or ≥50% of replies in the last hour carry `streamingMs`; falls back to approximation otherwise.
  - **Thinking token breakdown (macOS App + Plugin)**: Extracts `thinkingTokens` (`0 < thinking <= output`) and surfaces count and share in macOS App total/output/model tooltips and Plugin model tooltips and focus session (hidden cleanly when zero).
  - **Orchestrator child-model split pricing (macOS App + Plugin)**: Adds a 27-entry `modelEnums` table to `shared/pricing-catalog.json` verified across Swift and TypeScript parity tests; resolves concrete child models strictly for `Orchestrator` family and `unknown` records via allowlisted `chat.modelName` or `modelEnum` with pricing protection, leaving non-Orchestrator model names unchanged and bare `Orchestrator` / unknown enums unpriced.
- **Monotonic v1 ledger compatibility & corruption hardening**
  - Keeps `usage-monitor-ledger-v1.json` at `version = 1` with optional `k/f/s` telemetry fields; invalid or out-of-range optional fields are dropped per-field without affecting base entries, and both runtimes enforce common-prefix monotonic merges, short-scan truncation guards, diverged legacy-sync protection, and 3-strike backoff on persistent DB read failures.

## [0.2.1] - 2026-12-01

### Fixed

- **Calibrated background safety-audit overhead estimation & pricing (Swift + Plugin)**
  - Updates `charsPerToken` from `3.8` to **`3.0`** (verified against observed trajectory truncation caps: `48K` chars / `16K` tokens for Stage 2, `300K` chars / `100K` tokens for Stage 3), accounts for Stage 2's **`12K`-token fixed rubric prompt** with **`17%` cache read** ratio, and adds explicit `MODEL_TIER_FLASH_LITE` (`$0.30/$0.03/$2.50`) and `MODEL_TIER_FLASH` (`$0.50/$0.05/$3.00`) rules to `shared/pricing-catalog.json` and `PricingCatalog.swift`, correcting the previous ~`1.6×` underestimate.
  - **Gemini-only visible denominator**: Computes safety-audit overhead share, burn multiplier, uncached input ratio, and the menu bar `AUDIT` column strictly against Gemini quota-family visible spend (excluding Claude / GPT 3P spend), and reports estimated quota drain as a range (Stage 3 lower bound vs. Stage 2 + Stage 3 upper bound).
- **Lossless historical safety-audit ledger deduplication**
  - Eliminates duplicate historical entries caused when ledger timestamps upgraded from millisecond to microsecond precision across log rescans: pairs legacy millisecond-aligned events (`±1ms` coarse key) and collapses microsecond flag variants (`variantKey`) in-place without merging distinct same-millisecond microsecond events, preserving `version = 1` compatibility.
- **Structured failure classification, unbilled rejections & concurrent fallback queue**
  - Parses failure kinds (`429` / `4xx` / `5xx` / `timeout` / `unmarshal` / `canceled` / `other`) exclusively from non-triggered structured error reasons—preventing false `429` flags from free-form `triggered=true` text and preferring explicit HTTP status codes over preceding `CODE_UNKNOWN` markers.
  - Excludes rejected `429`/`4xx`/`5xx` calls with zero output bytes from cost/token billing, excludes failed Stage 3 calls from false-positive rate calculations, and replaces the scalar parent-fallback tracker with a FIFO queue for concurrent sessions.
- **macOS App & Plugin UI parity**
  - Aligns severity thresholds, rounded percentages, `+$x` empty-visible & `≥10×` one-decimal multiplier formatting, zero-overhead calm row, failure breakdown alerts, zero-decimal char compaction, and hover breakdown rows across Swift and TypeScript UIs.

## [0.2.0] - 2026-12-01

### Added

- **Cross-platform Antigravity Plugin & MCP App (`plugin/`, macOS / Windows / Linux)**
  - Ships a zero-runtime-dependency bundle (`dist/server.mjs` + single-file CSP-clean `dist/app.html`) exposing three native Antigravity surfaces: **left-sidebar full-page dashboard (`global`)**, **right auxiliary pane (`aux_pane`)**, and **inline conversation cards + `usage-monitor` skill** (`open_usage_dashboard`, `get_usage_summary`, `get_session_usage`, `get_quota_and_audit`).
  - **Adaptive two-mode native layout & transparent host surface**: Blends transparently into Antigravity's native sidebar and tab backgrounds with frosted-glass sticky bars; pins **Current Session** (3-dot token & per-part cost breakdown + cache hit bar) at the top of narrow sidebars (`< 680px`), and pairs a **fixed `356px` left rail** with a **Focused Session inspector + multi-column sortable Sessions table** on wide screens (`>= 680px`), backed by 30-second silent auto-refresh.
  - **Top-level session resolution & bidirectional `conversationId` jump**: Prioritizes top-level sessions (`nestingDepth = 0`) over background subagents, supports one-click `shortId` copy, and accepts full UUIDs, 8-char prefixes, or `conversation://` links in both narrow and wide search boxes to lock focus immediately.
  - **Adaptive frosted-glass data hover tips**: Ports `TipBubble` timing (`140ms` enter delay, `600ms` instant warm switch, and viewport edge clamping) to four high-signal targets: **14-day daily bars**, **full `S1/S2/S3` safety-audit breakdown**, **per-model token/savings split**, and **projected full-quota basis**.
- **Live metric & preference parity with the macOS Menu Bar App**
  - Inherits live `UserDefaults` (`cfprefsd`) from the macOS app in read-only mode (billing day, system/explicit language, display currency, live ECB FX rate, active spend/audit tabs, and calibrated full-week quota capacity); aligns spend tabs to **`This month / This week / Today`**, groups models into **Top 2 + `Other`** summing to 100%, and matches rolling 30-day windows when `billingDay = 0`.
- **One-click offline installer, clean uninstall & third-party client contract**
  - Bundles the compiled plugin inside `Antigravity Usage Monitor.app/Contents/Resources/AntigravityPlugin/` with one-click atomic install, update, and clean uninstall (wiping `plugin_data` caches, terminating orphaned MCP server processes via an internal `plugin.json` watchdog, and surfacing `⌘R / View → Reload` guidance for Antigravity 2.0) in **Settings › General**.
  - Publishes standalone `AntigravityUsageMonitor-Plugin-<version>.zip` + `SHA256SUMS.txt` on GitHub Releases alongside a standardized integration spec in `plugin/README.md` for Windows and third-party clients.
- **Single-source pricing catalog with cross-runtime parity tests**
  - Introduces `shared/pricing-catalog.json` verified in CI against both Swift `PricingCatalog` and the TypeScript plugin engine across model rates, date cutoffs, and long-context tiers.

## [0.1.14] - 2026-11-30

### Security & Stability

- **Fail-closed in-app updater with atomic rollback**: Enforces HTTPS and trusted GitHub release hosts, requires a valid 64-hex SHA-256 checksum match before unpacking, verifies bundle symlinks, `CFBundleIdentifier`, and `codesign --verify --deep --strict`, and replaces the installed app via same-volume atomic swap with automatic `.bak` rollback on failure.
- **Swift 6 concurrency & POSIX hardening**: Migrates `UsageLedger`, `QuotaEstimator`, `SafetyAuditMonitor`, and `TranscriptIndex` from `@unchecked Sendable` + `NSLock` to Swift 6 `Synchronization.Mutex` with disk I/O moved outside state locks; introduces a shared symlink-safe `VersionedJSONFileStore` (`0600` atomic writes, future-version read-only guard, `.corrupt` backup); enables `ExistentialAny` across all targets; hardens POSIX FD lifecycle (`FD_CLOEXEC`, `dup2` collision remapping, `kqueue` signal/exit handling, and `DispatchSource` cancel handlers).

### Fixed & Improved

- **Light/dark menu bar rendering & low idle CPU**: Adds high-contrast light menu bar palette with appearance change tracking guarded against KVO redraw loops, configures status button attributes once at startup, and runs idle breathing animation at 10fps to cut steady-state CPU usage.
- **Full English localization & UI polish**: Threads language selection through countdowns, relative timestamps, quota bucket titles, tooltips, and system notifications; splits `PanelView` into focused section views with adaptive overflow scrolling, fixed process row height to eliminate hover scrollbar flicker, and macOS HIG / VoiceOver accessibility improvements.
- **Safety audit & local index edge cases**: Preserves multi-byte UTF-8 across 1MB log chunks, fixes cross-year glog date inference and `<256B` head-fingerprint growth resets, prunes stale CLI log cursors, upgrades Stage 1 deduplication to microsecond + reason precision, and adds `SQLITE_BUSY` fallback in `RunningAgentDetector`.
- **Homebrew Cask & build scripts**: Updates the Cask to `postflight_steps` with a `zap` stanza and aligns `build-app.sh` / `build-dmg.sh` version, architecture, and signing checks.

## [0.1.13] - 2026-11-30

### Added

- **Live background safety-audit overhead monitor (temporary feature)**: Addresses `google-antigravity/antigravity-cli#1886` with a strictly read-only incremental log tailer for Desktop (`language_server.log`) and CLI/ACP logs (zero packet capture, zero config/process modification). Adds a collapsible **Safety audit** section directly below **Limits** (shown only for Gemini 4 models or when audit telemetry exists) with `5h / Today / Week` switching: expanded view shows extra API-equivalent cost, share bar, burn multiplier, Stage 3 count/false-positive rate/average trajectory size, hidden uncached tokens, and red alerts on HTTP 429 / forced fallback escalations; collapsed view surfaces multiplier & count inline beside the window switcher; hovering reveals full breakdown and top Stage 1 triggers. Includes an optional `AUDIT` menu bar column (off by default) and Detailed / Simple / Hidden density control in **Settings › Panel**.
- **60-day numeric safety-audit ledger & aligned 5-hour window**: Persists deduplicated numeric-only telemetry to `~/Library/Application Support/AntigravityUsageMonitor/usage-monitor-safety-audit-v1.json` (`0600` permissions, symlink-safe, never stores commands or paths) so Desktop restarts truncating `language_server.log` never wipe today's or this week's counts, and aligns the local 5-hour window to the official reset timestamp. Once Google fixes the billing regression, this module will be cleanly removed and users will be prompted to delete the ledger file.

## [0.1.12] - 2026-11-28

### Added

- **Live running-agent breathing indicator in menu bar**: Reads local Antigravity desktop and CLI `conversation_summaries.db` in strict read-only SQLite mode (zero private APIs, zero third-party deps) to display currently running top-level agents between the 4-point star icon and quota columns as a brand-blue radial-bloom breathing dot paired with a synchronized blue count (automatically hidden when idle, respects macOS Reduce Motion, and stops its timer at zero wakeups when idle). Configurable via **Settings › Menu bar**.
- **Running-agent badges & session hover tooltips in Active Processes**: Displays a borderless `N running` indicator beside the Active Processes header and `Antigravity` / `agy CLI` rows; hovering lists active conversation titles, rolled-up subagent counts (`+N sub`), and relative active timestamps.

## [0.1.11] - 2026-11-28

### Fixed

- **Eliminated false-positive "agy CLI sign-in required" alerts during network/proxy hiccups or Mac wake**: Background silent sync probes now pass `--log-file <tempDir>/probe.log` to `agy` and inspect the flushed log before declaring `.authRequired`, distinguishing genuine server revocation (`invalid_grant` / missing keyring credential) from transient OAuth refresh network errors (`EOF` / timeout / TLS) or loaded keyring tokens waiting for network recovery.
- **System wake grace period & automatic silent self-healing**: Added `NSWorkspace.didWakeNotification` handling (5-second post-wake grace before syncing), two-step silent confirmation for previously signed-in accounts before surfacing a re-login banner, bounded automatic retry backoff (`30s → 60s → 120s`) on transient failures, and a 15-second boot-state guard in the panel header.
- **Zero probe log accumulation in `~/.gemini/antigravity-cli/log/`**: Ephemeral silent sync probes now write logs solely inside their auto-cleaned temporary directory instead of leaving a new log file on disk every 5 minutes.

## [0.1.10] - 2026-11-25

### Added

- **Deletion-proof local numeric usage ledger**: Persists per-conversation token & timestamp records (strictly numeric metadata—never prompts or content) to `~/Library/Application Support/AntigravityUsageMonitor/usage-monitor-ledger-v1.json` (`0600` permissions) so clearing or deleting Antigravity chat sessions no longer wipes monthly, weekly, or all-time API-equivalent totals. Includes atomic persistence with quit/`SIGTERM` flush, future-schema read-only guard, corrupt-file `.bak` preservation, and symlink exclusion.
- **Hybrid Theil-Sen + Empirical Bayes weekly quota calibration**: Replaces single-point `cost / used%` division with a cross-cycle calibration engine (`usage-monitor-quota-calibration-v1.json`) that combines monotonic active-cycle sampling, cross-device-resistant Theil-Sen median slope (`Δcost / Δu`), Empirical Bayes shrinkage across weekly resets, and multi-point regime-shift detection aligned to the official snapshot timestamp and Gemini quota family.
- **2026/2027 date-effective & long-context pricing catalog**: Adds exact pricing for Gemini 4 (`Carbon`, `Argon`, `Neon`, `Hydrogen`, `Orchestrator (Neon)`), Gemini 3.6–3.8 Flash (with `2026-12-01` and `2027-01-01` scheduled rate step-ups), Claude Opus 4.5/4.6 (`$5/$25`), Claude Opus 5.5 (`$4/$20`), Claude Haiku 5.5, GPT 5.4, explicit child-model matching (`gpt-4.1-mini/nano`, `gpt-5-mini/nano`, `o3-mini`), and automatic long-context tiered billing (`>100K` / `>200K` / `>272K`).

### Changed

- **Per-model MAD outlier quarantine for output speed**: Filters bursty timestamp glitches and instant tool-call responses using per-model Median Absolute Deviation (`> median + 4×MAD` or `> 8×median`) so the 5-minute output speed figure and sparkline stay smooth and realistic.
- **Hardened `statusLine` bridge & probe scripts**: Bridge and probe shell scripts now use `umask 077`, atomic `mktemp` staging (`0600`), pre-rename chained command execution (preventing cross-session races), and always exit `0` so host CLI terminals are never disrupted even on disk errors or non-zero chained commands.

### Fixed

- **Incremental model backfill & snapshot watcher precision**: Backfills leading `unknown` model entries across incremental transcript refreshes once the real model appears, filters directory watcher events by exact `lstat` snapshot signature (avoiding redundant refreshes on unrelated config files), and guarantees directory creation on first launch.

## [0.1.9] - 2026-11-24

### Added

- **One-click currency toggle (`$` ↔ `¥`) with live ECB exchange rate**: Click the main spend figure (or projected amount / Settings cumulative spend) to toggle between USD (`$`) and CNY (`¥`) with grouped thousands formatting (`$1,234.56`) and hourly Frankfurter ECB rate sync (falling back to `7.20` offline).
- **Rolling odometer number transitions & sliding period tabs**: Added SwiftUI `.contentTransition(.numericText(value:))` and `withAnimation(.smooth(duration: 0.5))` across spend figures, tokens, requests, cache hit rate, model costs, output speed, and quota percentages; added a sliding active pill on the spend period selector and lightweight 2.5s incremental refreshes while the panel is open.

### Fixed

- **Per-period model breakdown with exact 100% shares & exact total sum**: Aggregated model usage independently for Month, Week, and Today tabs (instead of always displaying Week models), sorted by cost descending, grouped models beyond the top 2 into **Other** (hover to inspect all merged models), and apportioned shares and amounts via the largest-remainder method so rows always sum exactly to `100%` and the period total.
- **Prevented Active Processes count flickering during background sync**: Excluded the monitor app's entire descendant process subtree (`--agy-sync-wrapper` and ephemeral `agy` probes) before process classification so the count never jumps from `1` to `2` while syncing.
- **Removed duplicate cache-savings line on the Today tab**: Replaced the repeated savings subline under Today's spend with a clean **Today** label (keeping savings once on the Cache Hit Rate row), and added a tooltip hint when weekly resets happen mid-day.

## [0.1.8] - 2026-11-24

### Added

- **Grouped Active Processes with detached indicator & hover-to-terminate**: Merges `Antigravity.app` and its helpers into a single row with summed RSS memory, excludes macOS XPC services and background `agy-silent-sync-*` probes, labels orphaned CLI sessions (`PPID=1, TTY=??`) with an amber **Detached** badge, and adds a hover **Stop** button that terminates the full process subtree with `proc_bsdinfo` start-time PID-reuse protection.

### Changed

- **Smooth output speed sparkline**: Upgraded the 5-minute output speed sparkline from piecewise-linear segments to a Steffen monotone cubic Hermite spline (matching `claude-usage-monitor`).

### Fixed

- **Eliminated `agy` CLI orphan processes across Terminal sign-in & background sync**: Added two headless POSIX supervisors built into the main executable (`--cli-login-helper` and `--agy-sync-wrapper`). Terminal sign-in now watches `STDIN` with `poll(POLLERR|POLLHUP)` so closing the Terminal window immediately terminates `agy`, and auto-syncs, exits `agy`, and closes the opened Terminal window once sign-in completes. Background silent sync runs under a `kqueue` anonymous pipe-EOF watchdog (immune to parent `SIGKILL`), synchronous `applicationWillTerminate` / `SIGTERM` cleanup, startup orphan probe sweeping, and non-destructive `settings.json` merging.

## [0.1.7] - 2026-11-24

### Added

- **All-time cumulative API usage in Settings › Data**: Added a cumulative summary card showing all-time API-equivalent spend, total cache savings, total tokens (input / output / cache read), requests, sessions, cache hit rate, and start date.
- **Persistent full-week spend basis & daily run-rate projection**: Learns and persists the full-week spend/token basis once a week reaches ≥ 10% usage so projections stay available right after a weekly reset; falls back to current-cycle daily run-rate before a historical basis exists.

### Changed

- **Cleaner panel header & refined `Ultra` badge**: Removed the top-right update pill so update notices appear only as a subtle blue dot on bottom-left **Settings…** (clicking opens **Settings › General** with release notes expanded). Updated the `Ultra` badge from dark text on flat blue to white text on a blue-indigo gradient (`#3B82F6 → #6366F1`) matching the brand star.

## [0.1.6] - 2026-11-24

### Changed

- **Rendered Markdown release notes with collapsible view**: Replaced raw Markdown text in **Settings › General › Software updates** with a native `AttributedString` + `MarkdownNotesView` renderer (headings, bullet lists, bold, inline code) that automatically shows only the current language's changelog section and strips trailing install boilerplate. Notes stay collapsed by default and expand/collapse when clicking the update status line (or auto-expand when opened from the panel's update pill).
- **Cleaner update actions & faster auto-check**: Removed redundant `GitHub` and `brew` buttons from the update row (keeping an unobtrusive **Open in browser** link inside expanded notes) and shortened background auto-check cadence to every 4 hours.

## [0.1.5] - 2026-11-24

### Fixed

- **5-hour safe line settling buffer (first 30 minutes)**: Added the same 10% (`30 min`) settling phase as `claude-usage-monitor` at the start of each 5-hour window. Using 1%–5% right after a window opens no longer turns the bar red or triggers false over-pace warnings; hovering shows **Settling** until the window passes 30 minutes.

## [0.1.4] - 2026-11-24

### Added

- **In-app one-click self-updater**: Click **Update** in **Settings › General › Software updates** to download the latest `.zip` with a live 0%–100% progress bar, verify integrity against `SHA256SUMS.txt` using native `CryptoKit`, unpack with `ditto`, replace the `.app` in place, clear `com.apple.quarantine`, and relaunch automatically.
- **Built-in release notes & skip version**: Displays GitHub Release notes directly inside Settings, supports skipping the current version (automatically re-notifying on the next release), and keeps quick actions for GitHub and copying the `brew upgrade` command.
- **Quiet multi-touch update reminders**: Automatically checks GitHub `releases/latest` every 12 hours; shows an unobtrusive `↑ vX.Y.Z` pill in the panel header, a small accent badge on **Settings…**, and sends a single macOS notification per new version.

## [0.1.3] - 2026-11-24

### Added

- **Built-in GitHub update checker**: Added `UpdateChecker` and semantic version comparison to silently check GitHub Releases via public read-only APIs without uploading any user data.
- **Model-grouped quota limits with auto-collapse**: Grouped limits into **Gemini** and **Third-Party** sections, placing 5-hour and Weekly bars side by side per model family. Unused Third-Party groups collapse into a single clickable summary row and auto-expand as soon as usage occurs.

### Changed

- **Top-pinned `CADisplayLink` lockstep disclosure animation**: Refactored panel sizing (`TopPinnedRootLayout` + `DisclosureRevealContainer` + native `CADisplayLink`) so expanding/collapsing groups or toggling the 1-hour speed dot chart keeps the top edge locked beneath the menu bar while resizing the window, frosted glass, and content in lockstep with zero press-state text flicker.
- **Refined labels & typography**: Changed plan badges from all-caps `ULTRA` / `PRO` to title-case `Ultra` / `Pro`, and simplified `Third-Party (3P)` to `Third-Party`.

### Fixed

- **Consistent quota percentage & headroom math**: Derived `Remaining = 100 - Used` and `Headroom = max(0, Safe Line - Used)` from displayed integer percentages so the panel never shows `0% used / 99% remaining` or flags `0%` as over pace.
- **Inactive Third-Party buckets no longer shown as "Reset"**: Filtered Unix epoch placeholder timestamps (`1970-01-01T00:00:00Z`) so unused windows display **Not used yet**.
- **Eliminated distorted full-quota spend projections at low usage**: Raised the minimum weekly usage sample threshold for spend projection from `1%` to `10%`.
- **Fixed false "agy CLI sign-in required" alerts during silent sync**: Transient `authenticating` startup frames from `agy` no longer immediately trigger a sign-in warning; only sessions stuck without quota/email for over 5 seconds prompt re-login.

## [0.1.2] - 2026-11-23

### Fixed

- **Fixed `CHECKPOINT` compaction steps showing as "Unknown / Unpriced"**: System context-compaction `CHECKPOINT` entries in `transcript.jsonl` omit the `model` field. `TranscriptParser` and `TranscriptIndex` now inherit the conversation's last known model (and backfill leading model-less entries), preserving accurate token counts without false unpriced warnings.

## [0.1.1] - 2026-11-23

### Added

- **`.dmg` installer & Homebrew Cask distribution**: Added `make dmg`, automated `.dmg` + `.zip` + `SHA256SUMS.txt` builds in GitHub Actions, and `Casks/antigravity-usage-monitor.rb` (with automatic quarantine removal on install).
- **Updated bilingual READMEs**: Added the app icon, sanitized English & Chinese UI screenshots, self-signing / Gatekeeper guidance, credits to `kittors/claude-usage-monitor`, and architecture notes for forking to other AI agents.

### Fixed

- **Fixed launch crash (`SIGTRAP`) on Xcode 16 / Swift 6 release builds**: Switched `NotificationManager.requestPermissionIfNeeded()` to Swift Concurrency's native `async` `UNUserNotificationCenter.requestAuthorization(options:)` API to prevent `@MainActor` executor assertion crashes on background XPC callbacks.
- **Fixed deprecated Homebrew Cask syntax warning**: Updated `depends_on macos: ">= :sequoia"` to `depends_on macos: :sequoia`.

## [0.1.0] - 2026-11-23

### Added

- **Initial open-source release**: Native macOS 15+ (Apple Silicon) menu bar app built with pure Swift 6 and SwiftPM, with zero third-party dependencies.
- **Silent official quota sync**: Fetches official 5-hour and weekly quotas, reset timers, safe pace lines, and plan tier through the official `agy` CLI `statusLine` contract inside an ephemeral background PTY — zero packet capture, zero undocumented APIs, zero Keychain access.
- **Incremental local transcript analytics**: Parses `~/.gemini/antigravity/brain/**/transcript.jsonl` incrementally for input / cache-read / output tokens, cache hit rate, cache savings, per-model breakdown, 14-day trend bars, optional estimated output speed, and USD / CNY conversion.
- **Frosted glass floating panel & settings**: Customizable menu bar columns (defaulting to the tilted four-point star icon + 5H percentage), Detailed / Simple / Hidden section densities, English / Chinese UI, billing day reminders, and usage alerts.
