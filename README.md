<div align="center">

<img src="docs/images/icon.png" width="112" alt="Antigravity Usage Monitor icon">

# Antigravity Usage Monitor

**Your exact Antigravity limits and local token spend — natively on Windows, Linux, and macOS.**

Official 5-hour and weekly quota from the `agy` CLI, paired with local transcript analytics<br>
for cache hit rate, model split, and API-equivalent spend. Pure Rust + GPUI cross-platform client & native Swift 6 macOS app, zero telemetry, zero packet capture.

[![Release](https://img.shields.io/github/v/release/gnmsss/antigravity-usage-monitor?style=flat-square&color=4F7BFF&label=release)](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest)
[![Platforms](https://img.shields.io/badge/Windows%20%7C%20Linux%20%7C%20macOS-native-2b2b2b?style=flat-square)](#install)
[![Rust + GPUI](https://img.shields.io/badge/Rust-GPUI-DEA584?style=flat-square&logo=rust&logoColor=white)](rust/Cargo.toml)
[![Swift 6](https://img.shields.io/badge/Swift-6-F05138?style=flat-square&logo=swift&logoColor=white)](Package.swift)
[![License: MIT](https://img.shields.io/badge/license-MIT-4a4a4a?style=flat-square)](LICENSE)

[**Download**](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest) · [中文说明](README.zh-CN.md) · [Changelog](CHANGELOG.md)

</div>

> [!IMPORTANT]
> **Project Origin & Goals** — This repository (`gnmsss/antigravity-usage-monitor`) is forked from and builds upon [**cassianpan/antigravity-usage-monitor**](https://github.com/cassianpan/antigravity-usage-monitor) (the original native macOS Swift 6 menu bar app & Antigravity MCP plugin).
>
> - **What we built on top:** Extending upstream's macOS-only native desktop client to **Windows 11/10, Linux (X11 / Wayland), and macOS (Apple Silicon & Intel)** via a zero-runtime **pure Rust + GPUI** native desktop client (`rust/`), sharing 100% parity with upstream's pricing catalog, collaboration topology, routing-anomaly detection, and strict privacy contracts — while keeping upstream's Swift 6 macOS app and MCP plugin intact.
> - **Our goal:** Deliver a fast, lightweight, truly native Antigravity usage monitor across **all three desktop operating systems** (Windows taskbar dock + toggleable floating capsule/ball, Linux SNI/Waybar/KDE + X11 floating widget, macOS pure menu bar, Light/Dark themes, and automated 3-OS CI builds) while staying 100% compatible with upstream's data formats and local-only privacy guarantees.

> [!NOTE]
> **Unofficial & Independent Open-Source Project** — Antigravity Usage Monitor is an independent, community-maintained utility and is **not affiliated with, endorsed by, or sponsored by Google**. All product names and trademarks belong to their respective owners.

## Highlights

<table>
<tr>
<td width="50%" valign="top">

**Official limits, never guessed**<br>
Reads official 5-hour and weekly buckets (`gemini-5h`, `gemini-weekly`, `3p-5h`, `3p-weekly`) through the official `agy` CLI `statusLine` contract — no packet capture, no private APIs, no credential access.

</td>
<td width="50%" valign="top">

**Native integration on Windows, Linux & macOS**<br>
Windows 11/10 DLL-injection-free Direct2D dual-row taskbar dock + toggleable floating capsule/ball; Linux D-Bus StatusNotifierItem (`X-Ayatana-Label`), Waybar/KDE `--bar-json`, and X11/Wayland floating widget; macOS pure 2x Retina menu bar client (both Rust + GPUI and upstream Swift 6).

</td>
</tr>
<tr>
<td valign="top">

**See a limit coming with Safe Line**<br>
Each quota bar includes a safe-pace tick showing how much you can spend by now and still last until reset. Usage past the pace line turns warm/red, and expired windows auto-zero locally.

</td>
<td valign="top">

**Silent background sync (zero orphan processes)**<br>
Syncs fresh official quota silently via an ephemeral `agy --settings` session in a background PTY — ConPTY + Win32 Job Object on Windows, `openpty` + `kqueue` on macOS, `openpty` + `PR_SET_PDEATHSIG` on Linux — without spending LLM tokens or altering your config.

</td>
</tr>
<tr>
<td valign="top">

**Spend, Thinking share, Routing anomalies & Collaboration**<br>
Incrementally parses local `transcript.jsonl` and reads conversation DB `gen_metadata` in read-only mode to compute API-equivalent spend (USD / CNY), cache savings, **Thinking token breakdown**, **Swarm / Teamwork / Subagent** attribution, and model routing-anomaly alerts.

</td>
<td valign="top">

**Light/Dark themes, Fullscreen Dashboard & Zero Runtime**<br>
Pure Rust + GPUI (`rust/`) and pure Swift 6 (`Sources/`) native binaries with zero Electron/Chromium runtime overhead, Light & Dark themes (including follow-system), quick overview panel, Settings Center, and fullscreen analytics dashboard.

</td>
</tr>
</table>

## Screenshots

### macOS Menu Bar App

<table>
<tr>
<td width="44%" align="center" valign="top">
<img src="docs/images/en/panel.png" alt="Antigravity Usage Monitor panel"><br>
<sub><b>The panel</b> · official limits with safe lines, output speed, spend & 14-day trend</sub>
</td>
<td width="56%" align="center" valign="top">
<img src="docs/images/en/settings.png" alt="Antigravity Usage Monitor settings"><br>
<sub><b>Settings › Menu Bar</b> · live preview and one-click column toggles</sub>
</td>
</tr>
</table>

### Antigravity Plugin (MCP App · Cross-Platform)

<table>
<tr>
<td width="34%" align="center" valign="top">
<img src="docs/images/en/plugin-sidebar.png" alt="Antigravity Plugin side pane"><br>
<sub><b>Auxiliary Side Pane (aux_pane)</b> · current session cost split, safe lines & frosted hover tips</sub>
</td>
<td width="66%" align="center" valign="top">
<img src="docs/images/en/plugin-dashboard.png" alt="Antigravity Plugin full-page dashboard"><br>
<sub><b>Full-Page Dashboard (global)</b> · fixed 356px rail + focused session inspector & sortable session table</sub>
</td>
</tr>
</table>

## Install

Download prebuilt installers and archives for **Windows, Linux, macOS, and the Antigravity MCP Plugin** from [**GitHub Releases**](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest).

### 1. Windows 11 / 10 (x64 & ARM64 · Rust + GPUI Native Client)

- **Scoop (One-command install, x64 & ARM64):**
  ```powershell
  scoop bucket add aum https://github.com/gnmsss/antigravity-usage-monitor
  scoop install aum/antigravity-usage-monitor
  ```
- **Windows MSI Installer (Recommended, per-user, no admin required):** Download `AntigravityUsageMonitor-v<version>-win64.msi` (or `win-arm64.msi` for Windows ARM64) and run it — standard Windows Installer supporting `msiexec /i` silent deployment and clean upgrades.
- **NSIS Per-User Installer (no admin required):** Download `AntigravityUsageMonitor-v<version>-win64-setup.exe` (or `win-arm64-setup.exe`) — includes optional launch-at-login and automatic reversible restoration of your `agy` CLI `statusLine` bridge on uninstall.
- **Portable Archive:** Download `AntigravityUsageMonitor-v<version>-win64-portable.zip` (or `win-arm64-portable.zip`), extract, and launch `antigravity-usage-monitor.exe`.
- **Winget Manifests:** Ready-to-use Winget v1.6 manifests (x64 & ARM64 MSI) live in [`packaging/winget/`](packaging/winget/) (`winget install --manifest packaging/winget`).
- Includes a DLL-injection-free taskbar dual-row dock, system tray, desktop floating capsule/ball (toggleable Show/Hide anytime), and **in-app SHA-256 verified online self-update** (**Settings › General › Software Update**).

### 2. Linux (x86_64 & ARM64 · Rust + GPUI Native Client)

- **Debian / Ubuntu Package (`.deb`):** Download `AntigravityUsageMonitor-v<version>-linux-x86_64.deb` (or `linux-aarch64.deb`) and install via `sudo apt install ./AntigravityUsageMonitor-*.deb`.
- **Fedora / RHEL / openSUSE Package (`.rpm`):** Download `AntigravityUsageMonitor-v<version>-linux-x86_64.rpm` (or `linux-aarch64.rpm`) and install via `sudo dnf install ./AntigravityUsageMonitor-*.rpm`.
- **Universal AppImage (`.AppImage`):** Download `AntigravityUsageMonitor-v<version>-linux-x86_64.AppImage` (or `linux-aarch64.AppImage`), `chmod +x`, and run — supports **atomic in-app self-update**.
- **Arch Linux (AUR):** Use [`packaging/aur/PKGBUILD`](packaging/aur/PKGBUILD) (`makepkg -si`).
- **Tarball Archive (`.tar.gz`):** Download `AntigravityUsageMonitor-v<version>-linux-x86_64.tar.gz` (or `linux-aarch64.tar.gz`), extract, and run `./antigravity-usage-monitor`.
- Includes `.desktop` entry, D-Bus `StatusNotifierItem` (`X-Ayatana-Label`), Waybar config template, KDE Plasma 6 Plasmoid, and `--bar-json` CLI mode.

### 3. macOS 15+ (Dual Native Options)

- **Homebrew Cask (Recommended — directly backed by this repository):**
  ```bash
  brew tap gnmsss/antigravity-usage-monitor https://github.com/gnmsss/antigravity-usage-monitor
  # Rust + GPUI (Apple Silicon & Intel):
  brew install --cask antigravity-usage-monitor-rust
  # Or original Swift 6 (Apple Silicon):
  brew install --cask antigravity-usage-monitor
  ```
- **Direct Download:** Grab `AntigravityUsageMonitor-Rust-v<version>-macOS-arm64.dmg` / `macOS-x64.dmg` (Rust + GPUI) or `AntigravityUsageMonitor-<version>-macOS-arm64.dmg` (Swift 6) from [GitHub Releases](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest). Both macOS clients support **SHA-256 + `codesign` verified in-app online upgrades**.

#### macOS Code Signing & First-Launch Gatekeeper Note

Release builds are **ad-hoc self-signed** (`codesign --force --deep --sign -`) rather than notarized with a paid Apple Developer ID. If macOS Gatekeeper blocks the first launch, choose **Open Anyway** in **System Settings › Privacy & Security**, or run:

```bash
xattr -dr com.apple.quarantine "/Applications/Antigravity Usage Monitor.app"
```

### 4. Optional Private Group Hub (Shared Pool & Independent Pool · Cloudflare / VPS)

The same desktop client defaults to **100% local Standalone Mode** (zero server required) and optionally connects under **Settings › Group Sync** to your own self-hosted [`hub/`](hub/README.md) instance:

- **Shared Pool Mode (Family Group):** Splits Gemini & 3P(Claude) usage shares across up to 6 members, preserves monotonic high-watermarks against local log deletion, auto-pauses upload when switched to a personal account, and supports **multi-channel Webhook alerts** (Feishu / DingTalk / WeCom / Discord / Telegram) plus an optional **0-Token `PreInvocation` guard hook** (`--family-guard`, reversible `~/.gemini/config/hooks.json` install).
- **Independent Pool Mode (Multi-Account / Multi-Device):** Tracks independent 5h/weekly quotas across your own multiple accounts or multiple computers in one view.
- **Zero-dependency Dual Deployment:** Deploy [`hub/`](hub/README.md) for free on **Cloudflare Workers + D1** or self-host on any **VPS / NAS via Docker Compose + SQLite (WAL)** with zero request limits. Join from the desktop app via one-click invite code (`aum-hub://join?d=...`) or manual URL + Token, and audit the exact pure-numeric JSON payload anytime.

### 5. Antigravity Plugin — MCP App (Cross-Platform, Node.js 20+)

Run the usage dashboard directly inside Antigravity (left sidebar full-page view, right auxiliary pane `+` menu, and inline chat cards):

- Download `AntigravityUsageMonitor-Plugin-<version>.zip` from [GitHub Releases](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest) and extract into:
  - macOS / Linux: `~/.gemini/config/plugins/antigravity-usage-monitor/`
  - Windows: `%USERPROFILE%\.gemini\config\plugins\antigravity-usage-monitor\`
- On macOS, the Swift menu bar app also supports one-click offline install under **Settings › General › Antigravity Plugin**. See [`plugin/README.md`](plugin/README.md) for details.

### Build from Source

**Rust + GPUI Cross-Platform Client (Windows / Linux / macOS):**

```bash
git clone https://github.com/gnmsss/antigravity-usage-monitor.git
cd antigravity-usage-monitor/rust
cargo test --workspace
cargo build --release --bin antigravity-usage-monitor
```

**Package Platform Installers & Archives:**

```powershell
# Windows: portable ZIP + NSIS (*-win64-setup.exe) + MSI (*-win64.msi, requires NSIS & WiX v5)
.\rust\packaging\windows\build-portable.ps1 -BuildInstaller -BuildMsi
```

```bash
# macOS: self-signed .app + .zip + .dmg
BUILD_DMG=1 ./rust/packaging/macos/build-app.sh

# Linux: .tar.gz with .desktop, Waybar config & KDE Plasma 6 Plasmoid
./rust/packaging/linux/build-tarball.sh
```

**macOS Swift 6 Client (macOS 15+ & Swift 6):**

```bash
git clone https://github.com/gnmsss/antigravity-usage-monitor.git
cd antigravity-usage-monitor
make test
make app
make dmg
```

## Privacy, Data Sources & Disclaimer

This project strictly separates official quota from local analytics and never touches credentials or private endpoints:

| Data | Source | Scope |
| :--- | :--- | :--- |
| **Official Quota & Plan** | Official `agy` CLI `statusLine` JSON | 5-hour / weekly limits, reset timestamps, plan tier, account email |
| **Local Usage Analytics** | `~/.gemini/antigravity/brain/**/transcript.jsonl`, CLI logs, & confirmed external sources | Input / cache-read / output tokens, cache hit rate, model split, API-equivalent cost |
| **Conversation Telemetry** | `<dataRoot>/conversations/<id>.db` (read-only `gen_metadata`) | Extracts numeric metrics and model enums only (`thinkingTokens`, `ttftMs`, `streamingMs`, child models); never reads prompts or message text; falls back cleanly to `transcript.jsonl` |
| **Running Agents** | Local SQLite `conversation_summaries.db` (read-only) | Active top-level agent count, session titles, external source labels, and nested subagent counts |
| **Network / Credentials** | **None** | Zero packet capture, zero undocumented HTTP endpoints, zero Keychain or OAuth token access |

**Disclaimer:** This is an unofficial, independent open-source utility provided "as is" under the MIT License. It does not extract, proxy, or reuse OAuth tokens, nor does it route any LLM requests on your behalf — official quota snapshots are produced locally by your own official `agy` CLI installation. Users remain responsible for complying with Google's Terms of Service when using any third-party utility alongside Antigravity.

## Architecture

- `rust/` — Pure Rust + GPUI cross-platform desktop client (`crates/usage-core`, `crates/platform`, `crates/app`) with native Windows/macOS/Linux platform layers and packaging scripts.
- `Sources/` — Upstream native Swift 6 + SwiftUI + AppKit macOS menu bar client (`UsageCore` & `AntigravityUsageMonitor`).
- `plugin/` — Cross-platform Antigravity MCP App plugin (`server` & single-file HTML UI).
- `shared/` — Shared parity fixtures (`pricing-catalog.json`, `topology-merge-fixtures.json`, `routing-anomaly-fixtures.json`) verified across Rust, Swift, and TypeScript.

## Credits & Acknowledgements

- [**cassianpan/antigravity-usage-monitor**](https://github.com/cassianpan/antigravity-usage-monitor) by [@cassianpan](https://github.com/cassianpan) — **Upstream source repository** that created Antigravity Usage Monitor, its native Swift 6 macOS app, Antigravity MCP plugin, shared pricing/topology/routing-anomaly specifications, and strict local-only privacy model. This fork builds directly on top of that foundation to bring native desktop support to Windows, Linux, and macOS.
- [**claude-usage-monitor**](https://github.com/kittors/claude-usage-monitor) by [@kittors](https://github.com/kittors) — Original inspiration for menu bar density, safe-pace line concept, and frosted glass panel aesthetics.
- [**cc-usage-monitor**](https://github.com/imhu/cc-usage-monitor) by [@imhu](https://github.com/imhu) — Independent Windows system-tray utility for Antigravity and Claude usage monitoring.

## License

[MIT](LICENSE)
