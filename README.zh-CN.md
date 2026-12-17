<div align="center">

<img src="docs/images/icon.png" width="112" alt="Antigravity Usage Monitor 图标">

# Antigravity Usage Monitor

**把 Antigravity 的官方配额与本地 Token 消耗，原生放进 Windows、Linux 与 macOS 桌面状态栏。**

通过官方 `agy` CLI 获取 5 小时 / 每周配额与安全配速线，结合本地对话日志统计缓存命中率、模型分布与 API 等效费用。<br>
纯 Rust + GPUI 原生跨平台客户端 + 原版 Swift 6 macOS 客户端，零第三方运行时，零抓包。

[![Release](https://img.shields.io/github/v/release/gnmsss/antigravity-usage-monitor?style=flat-square&color=4F7BFF&label=release)](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest)
[![全平台原生](https://img.shields.io/badge/Windows%20%7C%20Linux%20%7C%20macOS-%E5%8E%9F%E7%94%9F%E5%AE%A2%E6%88%B7%E7%AB%AF-2b2b2b?style=flat-square)](#安装方式)
[![Rust + GPUI](https://img.shields.io/badge/Rust-GPUI-DEA584?style=flat-square&logo=rust&logoColor=white)](rust/Cargo.toml)
[![Swift 6](https://img.shields.io/badge/Swift-6-F05138?style=flat-square&logo=swift&logoColor=white)](Package.swift)
[![License: MIT](https://img.shields.io/badge/license-MIT-4a4a4a?style=flat-square)](LICENSE)

[**下载最新版**](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest) · [English README](README.md) · [更新日志](CHANGELOG.zh-CN.md)

</div>

> [!IMPORTANT]
> **项目来源与本分支目标** — 本仓库（`gnmsss/antigravity-usage-monitor`）派生自优秀开源项目 [**cassianpan/antigravity-usage-monitor**](https://github.com/cassianpan/antigravity-usage-monitor)（原版 macOS 原生 Swift 6 菜单栏客户端与跨平台 Antigravity MCP 插件）。
>
> - **我们在此基础上做了什么**：在完整保留上游原版 Swift 6 macOS 客户端、Antigravity MCP 插件、共享数据契约及严格隐私红线的前提下，新增了一套**纯 Rust + GPUI 原生跨平台桌面客户端**（`rust/`），将原生桌面体验完整扩展至 **Windows 11/10、Linux（X11 / Wayland）与 macOS（Apple Silicon & Intel）**，与原仓 100% 对齐定价表、协作拓扑与路由异常检测算法。
> - **我们的目标**：让 **Windows、Linux 与 macOS** 全平台用户都能以**零 Electron/浏览器运行时、极低内存占用、原生系统集成**的方式（Windows 任务栏双行嵌入条 + 可开关悬浮胶囊/悬浮球、Linux SNI/Waybar/KDE + X11 悬浮层、macOS 纯净 2x Retina 菜单栏、深浅双主题与全屏详情仪表盘），安全透明地掌握 Antigravity 官方配额与本地 Token 消耗，并始终与上游数据格式及隐私原则保持 100% 兼容。

> [!NOTE]
> **非官方独立开源项目** — Antigravity Usage Monitor 是由社区独立开发与维护的工具，**与 Google 无任何关联，未获得 Google 的官方认可或赞助**。文中涉及的产品名称与商标均归其各自所有者所有。

## 核心特性

<table>
<tr>
<td width="50%" valign="top">

**官方配额，不做猜测**<br>
通过官方 `agy` CLI 的 `statusLine` 契约读取 5 小时与每周额度（`gemini-5h`、`gemini-weekly`、`3p-5h`、`3p-weekly`），绝不抓包、不调未公开接口、不触碰登录凭据。

</td>
<td width="50%" valign="top">

**三端原生系统集成**<br>
Windows 11/10 免 DLL 注入 Direct2D 任务栏双行嵌入条 + 可随时显隐的悬浮胶囊/悬浮球；Linux D-Bus `StatusNotifierItem`（`X-Ayatana-Label`）、Waybar/KDE `--bar-json` 与 X11/Wayland 悬浮层；macOS 纯净 2x Retina 菜单栏（提供 Rust + GPUI 与原版 Swift 6 双选择）。

</td>
</tr>
<tr>
<td valign="top">

**安全线提前预警节奏**<br>
每条配额进度条都带有安全配速线刻度，直观显示按当前时间进度消耗到哪里刚好撑到重置；超速即高亮预警，超过重置时间后本地自动归零。

</td>
<td valign="top">

**后台静默同步（退出零残留）**<br>
通过后台 PTY 以临时 `agy --settings` 会话静默拉取最新官方配额——Windows 采用 ConPTY + Job Object、macOS 采用 `openpty` + `kqueue`、Linux 采用 `openpty` + `PR_SET_PDEATHSIG`——不消耗任何模型 Token，也不会篡改你的配置。

</td>
</tr>
<tr>
<td valign="top">

**消耗、Thinking 占比、协作归因与路由异常**<br>
增量解析本地 `transcript.jsonl` 并只读关联会话 DB `gen_metadata`，统计本期/本周/今日 API 等效费用（USD / CNY）、缓存命中率与节省金额、**Thinking Token 占比**、**蜂群 / Teamwork / 子代理**来源拆分及模型路由异常告警。

</td>
<td valign="top">

**深浅双主题、全屏仪表盘与原生轻量**<br>
纯 Rust + GPUI（`rust/`）与纯 Swift 6（`Sources/`）原生编译，无任何 Electron/Chromium 运行时开销；支持深/浅双主题与跟随系统，提供概览弹窗、设置中心与全屏双栏详情仪表盘。

</td>
</tr>
</table>

## 界面预览

### macOS 菜单栏客户端

<table>
<tr>
<td width="44%" align="center" valign="top">
<img src="docs/images/zh/panel.png" alt="Antigravity Usage Monitor 主面板"><br>
<sub><b>主面板</b> · 官方配额与安全线、输出速度、消耗统计与 14 天趋势</sub>
</td>
<td width="56%" align="center" valign="top">
<img src="docs/images/zh/settings.png" alt="Antigravity Usage Monitor 设置窗口"><br>
<sub><b>设置 › 菜单栏</b> · 实时菜单栏预览与一键点击开关列</sub>
</td>
</tr>
</table>

### Antigravity 插件（MCP App · 跨平台）

<table>
<tr>
<td width="34%" align="center" valign="top">
<img src="docs/images/zh/plugin-sidebar.png" alt="Antigravity 插件右侧辅助面板"><br>
<sub><b>右侧辅助面板（aux_pane）</b> · 当前会话三项拆解、安全线与半透明毛玻璃气泡</sub>
</td>
<td width="66%" align="center" valign="top">
<img src="docs/images/zh/plugin-dashboard.png" alt="Antigravity 插件全屏双栏看板"><br>
<sub><b>全屏双栏看板（global）</b> · 左侧 356px 原生轨道 + 右侧焦点会话与可排序会话明细表</sub>
</td>
</tr>
</table>

## 安装方式

前往 [**GitHub Releases**](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest) 下载对应系统的预编译安装包或归档包：

### 1. Windows 11 / 10（x64 & ARM64 · Rust + GPUI 原生客户端）

- **Scoop 一键安装（支持 x64 & ARM64）**：
  ```powershell
  scoop bucket add aum https://github.com/gnmsss/antigravity-usage-monitor
  scoop install aum/antigravity-usage-monitor
  ```
- **MSI 安装包（推荐，免管理员权限）**：下载 `AntigravityUsageMonitor-v<version>-win64.msi`（ARM64 设备下载 `win-arm64.msi`）直接安装，标准 Windows Installer，支持 `msiexec` 静默部署与平滑覆盖升级。
- **NSIS 安装包（免管理员权限）**：下载 `AntigravityUsageMonitor-v<version>-win64-setup.exe`（或 `win-arm64-setup.exe`），支持可选开机自启，卸载时自动可逆还原 `agy` CLI 的 `statusLine` 桥接配置。
- **便携版 ZIP**：下载 `AntigravityUsageMonitor-v<version>-win64-portable.zip`（或 `win-arm64-portable.zip`）解压后双击 `antigravity-usage-monitor.exe` 即可运行。
- **Winget 清单**：仓库 [`packaging/winget/`](packaging/winget/) 提供标准 v1.6 清单（x64 & ARM64 MSI），支持 `winget install --manifest packaging/winget`。
- 提供任务栏双行嵌入条、系统托盘、可随时显隐的桌面悬浮胶囊/悬浮球，以及**应用内 SHA-256 严格校验在线自动升级**（**设置中心 › 通用与告警 › 软件更新**）。

### 2. Linux（x86_64 & ARM64 · Rust + GPUI 原生客户端）

- **Debian / Ubuntu 安装包（`.deb`）**：下载 `AntigravityUsageMonitor-v<version>-linux-x86_64.deb`（ARM64 设备下载 `linux-aarch64.deb`），执行 `sudo apt install ./AntigravityUsageMonitor-*.deb` 一键安装。
- **Fedora / RHEL / openSUSE 安装包（`.rpm`）**：下载 `AntigravityUsageMonitor-v<version>-linux-x86_64.rpm`（或 `linux-aarch64.rpm`），执行 `sudo dnf install ./AntigravityUsageMonitor-*.rpm` 一键安装。
- **通用单文件 AppImage（`.AppImage`）**：下载 `AntigravityUsageMonitor-v<version>-linux-x86_64.AppImage`（或 `linux-aarch64.AppImage`），赋予执行权限后直接运行，支持**应用内原子自更新**。
- **Arch Linux（AUR）**：使用仓库 [`packaging/aur/PKGBUILD`](packaging/aur/PKGBUILD) 执行 `makepkg -si`。
- **通用便携归档包（`.tar.gz`）**：下载 `AntigravityUsageMonitor-v<version>-linux-x86_64.tar.gz`（或 `linux-aarch64.tar.gz`）解压后运行 `./antigravity-usage-monitor`。
- 内置 `.desktop` 桌面入口、D-Bus `StatusNotifierItem`（`X-Ayatana-Label` 顶栏实时文字）、Waybar 配置模板与 KDE Plasma 6 Plasmoid，支持 `--bar-json` 接入任意状态栏。

### 3. macOS 15+（双原生客户端任选）

- **Homebrew Cask（推荐，直接指向本仓库）**：
  ```bash
  brew tap gnmsss/antigravity-usage-monitor https://github.com/gnmsss/antigravity-usage-monitor
  # Rust + GPUI 版（Apple Silicon & Intel）：
  brew install --cask antigravity-usage-monitor-rust
  # 或原版 Swift 6（Apple Silicon）：
  brew install --cask antigravity-usage-monitor
  ```
- **直接下载 DMG / ZIP**：前往 [GitHub Releases](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest) 下载 `AntigravityUsageMonitor-Rust-v<version>-macOS-arm64.dmg` / `macOS-x64.dmg`（Rust 版）或 `AntigravityUsageMonitor-<version>-macOS-arm64.dmg`（Swift 原版）；双端均支持**应用内 SHA-256 + `codesign` 校验在线升级**。

#### macOS 自签说明与首次打开放行

macOS 预编译包为开源 **ad-hoc 自签名**（`codesign --force --deep --sign -`），未经过付费 Apple Developer ID 公证。首次打开如遇 Gatekeeper 拦截，请在「系统设置 › 隐私与安全性」点击「仍要打开」，或在终端执行：

```bash
xattr -dr com.apple.quarantine "/Applications/Antigravity Usage Monitor.app"
```

### 4. 可选私有群组云同步 · Group Hub（单机 / 家庭共享池 / 多账号独立池）

同一套桌面客户端默认处于**纯本地单机模式**（无需任何服务器、零联网上报）；如需管理家庭拼车或汇总多账号/多设备，可在 **设置中心 › 群组云同步** 按需接入自己部署的 [`hub/`](hub/README.md)：

- **共享池模式（家庭组拼车）**：按 Gemini / 3P(Claude) 双池核算每位成员占共享池比例与约定份额，服务端高水位防删日志保护，切回个人号自动暂停上报防混算，并可选开启**多渠道 Webhook 告警**（飞书 / 钉钉 / 企业微信 / Discord / Telegram）与官方 **0-Token `PreInvocation` 超额拦截钩子**（`--family-guard`，一键可逆安装）。
- **独立池模式（多账号 / 多设备）**：集中查看多个独享账号各自的 5h/周余量，同一账号跨公司/家里多台设备自动归并统计。
- **Cloudflare 免费层 / VPS 自托管二选一**：[`hub/`](hub/README.md) 零第三方依赖，同一份代码支持 **Cloudflare Workers + D1（0 元免费）** 或 **VPS / NAS Docker + SQLite（无请求上限）**。桌面端粘贴邀请码（`aum-hub://join?d=...`）或手动填网址 + Token 即可秒连，并可随时自查上报的纯数值原始 JSON。

### 5. Antigravity 插件 · MCP App（macOS / Windows / Linux · Node.js 20+）

无需脱离 IDE，直接在 Antigravity 左侧栏全屏页、右侧辅助面板 `+` 菜单和对话内联卡片中查看配额与单会话开销：

- 前往 [GitHub Releases](https://github.com/gnmsss/antigravity-usage-monitor/releases/latest) 下载 `AntigravityUsageMonitor-Plugin-<version>.zip`，解压至：
  - macOS / Linux：`~/.gemini/config/plugins/antigravity-usage-monitor/`
  - Windows：`%USERPROFILE%\.gemini\config\plugins\antigravity-usage-monitor\`
- macOS 原版 Swift 客户端亦支持在「设置 › 通用 › Antigravity 插件」离线一键安装；详细说明见 [`plugin/README.md`](plugin/README.md)。

### 从源码构建

**Rust + GPUI 跨平台客户端（Windows / Linux / macOS）：**

```bash
git clone https://github.com/gnmsss/antigravity-usage-monitor.git
cd antigravity-usage-monitor/rust
cargo test --workspace
cargo build --release --bin antigravity-usage-monitor
```

**本地打包各平台安装包与归档：**

```powershell
# Windows：生成便携版 .zip + NSIS 安装包（*-win64-setup.exe）+ MSI 安装包（*-win64.msi，需安装 NSIS 与 WiX v5）
.\rust\packaging\windows\build-portable.ps1 -BuildInstaller -BuildMsi
```

```bash
# macOS：生成自签名 .app + .zip + .dmg
BUILD_DMG=1 ./rust/packaging/macos/build-app.sh

# Linux：生成 .tar.gz（内置 .desktop、Waybar 配置与 KDE Plasma 6 Plasmoid）
./rust/packaging/linux/build-tarball.sh
```

**macOS 原版 Swift 6 客户端（macOS 15+ 与 Swift 6）：**

```bash
git clone https://github.com/gnmsss/antigravity-usage-monitor.git
cd antigravity-usage-monitor
make test
make app
make dmg
```

## 隐私、数据来源与免责声明

本项目严格区分官方配额数据与本地统计数据，不触碰任何登录凭据或未公开接口：

| 数据类别 | 来源 | 说明 |
| :--- | :--- | :--- |
| **官方配额与订阅** | 官方 `agy` CLI `statusLine` JSON | 5 小时 / 每周额度、重置时间、订阅档位、账号邮箱 |
| **本地消耗统计** | `~/.gemini/antigravity/brain/**/transcript.jsonl`、默认 CLI 及已确认的外部目录 | 新增输入 / 缓存命中 / 输出 Token、缓存命中率、模型分布、API 等效估算费用 |
| **会话遥测增强** | `<数据目录>/conversations/<id>.db`（只读 `gen_metadata`） | 仅提取数值与模型枚举（`thinkingTokens`、`ttftMs`、`streamingMs`、真实子模型），绝不读取对话正文；缺失时静默回退 `transcript.jsonl` |
| **运行中 Agent** | 本地 SQLite `conversation_summaries.db`（只读） | 顶层运行中会话数、任务标题、外部工具来源标签与子 Agent 计数 |
| **抓包 / 凭据读取** | **无** | 零抓包、零未公开 HTTP 接口、零 Keychain 与 OAuth 凭据访问 |

**免责声明**：本项目为非官方独立开源工具，按 MIT 协议以“现状（AS IS）”提供，与 Google 无任何关联。本工具不提取、不代理、不复用任何 OAuth Token，也不代发任何模型推理请求，官方配额快照均由用户本机官方 `agy` CLI 通过 `statusLine` 机制生成。请在使用任何第三方伴生工具时自行遵守服务提供商的相关服务条款（ToS）。

## 项目结构

- `rust/`：纯 Rust + GPUI 原生跨平台客户端（`crates/usage-core`、`crates/platform`、`crates/app`），包含 Windows / macOS / Linux 原生平台层与三端打包脚本。
- `Sources/`：上游原版 Swift 6 + SwiftUI + AppKit macOS 菜单栏客户端（`UsageCore` 与 `AntigravityUsageMonitor`）。
- `plugin/`：跨平台 Antigravity MCP App 插件（服务端与单文件 HTML 界面）。
- `shared/`：Rust / Swift / TypeScript 三端共享一致性测试与定价契约（`pricing-catalog.json`、`topology-merge-fixtures.json`、`routing-anomaly-fixtures.json`）。

## 致谢

- [**cassianpan/antigravity-usage-monitor**](https://github.com/cassianpan/antigravity-usage-monitor)（[@cassianpan](https://github.com/cassianpan)）：**本仓库的上游源项目**，开创了 Antigravity Usage Monitor、原版 Swift 6 macOS 客户端、Antigravity MCP 插件、共享定价/协作拓扑/路由异常检测规范与严格的纯本地隐私设计。本分支在其坚实基础上扩展实现了 Windows / Linux / macOS 全平台原生桌面支持。
- [**claude-usage-monitor**](https://github.com/kittors/claude-usage-monitor)（[@kittors](https://github.com/kittors)）：原版在菜单栏信息密度、配额安全线与毛玻璃视觉理念上的重要灵感来源。
- [**cc-usage-monitor**](https://github.com/imhu/cc-usage-monitor)（[@imhu](https://github.com/imhu)）：由社区开发者独立维护的 Windows Antigravity / Claude 用量托盘工具。

## 开源协议

[MIT](LICENSE)
