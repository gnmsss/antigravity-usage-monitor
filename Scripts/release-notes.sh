#!/usr/bin/env bash
# Generate bilingual GitHub Release notes (upstream attribution, goals, changelog,
# multi-platform install guide, and SHA-256 checksums).
# Usage: Scripts/release-notes.sh <version> [zip_sha256]
set -euo pipefail

VERSION="${1:?usage: Scripts/release-notes.sh <version> [zip_sha256]}"
VERSION="${VERSION#v}"
SHA="${2:-}"
cd "$(dirname "$0")/.."

extract_section() {
  local file="$1"
  [ -f "$file" ] || return 0
  awk -v v="$VERSION" '
    /^## / { if (found) exit; if (index($0, "## [" v "]") == 1) { found = 1; next } }
    found { print }
  ' "$file" | sed -e '/./,$!d'
}

zh_section="$(extract_section CHANGELOG.zh-CN.md)"
en_section="$(extract_section CHANGELOG.md)"

if [ -z "$zh_section" ] && [ -z "$en_section" ]; then
  echo "Neither CHANGELOG.md nor CHANGELOG.zh-CN.md has a section for $VERSION" >&2
  exit 1
fi

cat <<'ORIGIN'
## 项目来源与本分支目标 · Project Origin & Goals

### 中文说明

- **源仓库致谢**：本仓库（`gnmsss/antigravity-usage-monitor`）派生自优秀开源项目 **[cassianpan/antigravity-usage-monitor](https://github.com/cassianpan/antigravity-usage-monitor)**（原版 macOS 原生 Swift 6 菜单栏客户端与跨平台 Antigravity MCP 插件）。我们完整保留并致敬原作者的核心数据契约、Swift 原生客户端、MCP 插件以及严格的隐私红线（纯本地只读，绝不读取对话正文、绝不抓包或调用未公开接口、绝不伪造官方配额百分比）。
- **我们在此基础上做了什么**：在原版仅提供 macOS 原生客户端的基础上，新增了一套**纯 Rust + GPUI 原生跨平台桌面客户端**（覆盖 Windows 11/10、Linux X11/Wayland 与 macOS Apple Silicon / Intel），完整复刻并 100% 对齐原仓的定价表、协作拓扑与路由异常检测算法，并补齐了：
  - **Windows**：免 DLL 注入 Direct2D 任务栏双行嵌入条、系统托盘、桌面悬浮胶囊/悬浮球（贴边自动半隐藏 + 独立显隐开关）、ConPTY + Job Object 零残留静默配额同步、便携版 `.zip` 与免管理员权限 NSIS 安装包。
  - **Linux**：D-Bus `StatusNotifierItem`（`X-Ayatana-Label` 顶栏实时文字）、`--bar-json` 适配 Waybar / KDE Plasma 6、X11/Wayland 桌面悬浮层与 `.tar.gz` 便携包。
  - **macOS**：保留原版 Swift 6 客户端的同时，提供 Rust + GPUI 纯菜单栏版本（2x Retina CoreGraphics 离屏渲染，无桌面悬浮层，同时产出 `arm64` 与 `x64` 安装包）。
  - **体验与工程**：全界面深/浅双主题（弹窗 / 设置中心 / 全屏详情仪表盘）、进程内三端视觉截图模式及 GitHub Actions 三端自动构建发布流水线。
- **我们的目标**：让 **Windows、Linux 与 macOS** 全平台用户都能以**零第三方运行时、极低资源占用、原生系统集成**的方式，透明、安全地掌握 Antigravity 官方 5 小时 / 周配额安全配速线、估算 API 费用、缓存省钱与多代理协作消耗，并始终保持与上游数据格式及隐私原则 100% 兼容。

### English

- **Upstream Attribution**: This repository (`gnmsss/antigravity-usage-monitor`) is forked from and builds upon **[cassianpan/antigravity-usage-monitor](https://github.com/cassianpan/antigravity-usage-monitor)** (the original native macOS Swift 6 menu bar app and cross-platform Antigravity MCP plugin). We preserve full credit and strict compatibility with upstream's original Swift app, MCP plugin, shared data contracts, and privacy principles (100% local read-only; never reads conversation bodies, never sniffs traffic or calls private APIs, and never fabricates official quota percentages).
- **What We Built on Top**: Extending upstream's macOS-only native desktop experience to all major desktop operating systems through a **pure Rust + GPUI native desktop client** (Windows 11/10, Linux X11/Wayland, and macOS Apple Silicon & Intel) with 100% shared parity on pricing catalogs, collaboration topology merging, and routing-anomaly detection:
  - **Windows**: DLL-injection-free Direct2D dual-row taskbar dock, system tray, desktop floating capsule/ball (edge auto-tuck + explicit show/hide controls), ConPTY + Win32 Job Object zero-orphan silent quota sync, portable `.zip`, and per-user NSIS installer.
  - **Linux**: D-Bus `StatusNotifierItem` (`X-Ayatana-Label` live top-bar text), `--bar-json` output for Waybar & KDE Plasma 6, X11/Wayland floating widget, and `.tar.gz` bundle.
  - **macOS**: Keeps the original Swift 6 app intact alongside a pure menu-bar Rust + GPUI build (2x Retina CoreGraphics rendering, intentionally no desktop floating widget, shipped for both `arm64` and `x64`).
  - **UX & CI**: Complete Light/Dark themes across popup, Settings Center, and fullscreen analytics Dashboard, plus an in-process 3-OS visual screenshot mode and automated cross-platform CI/Release workflows.
- **Our Goal**: Deliver a **zero-runtime, lightweight, truly native** Antigravity usage monitor across **Windows, Linux, and macOS**—giving every user clear visibility into official 5h/weekly quota safe-pace lines, estimated API-equivalent spend, cache savings, and multi-agent collaboration—while staying 100% compatible with upstream's data formats and privacy standards.

---

ORIGIN

if [ -n "$zh_section" ]; then
  printf '## 更新内容\n\n%s\n' "$zh_section"
fi

if [ -n "$en_section" ]; then
  if [ -n "$zh_section" ]; then
    printf '\n---\n\n'
  fi
  printf '## What'\''s New\n\n%s\n' "$en_section"
fi

cat <<NOTES

---

## 下载与安装 · Download & Install

### 1. Windows x64（Rust + GPUI 原生客户端）

- **安装版（推荐，免管理员权限） / Per-User Installer**: \`AntigravityUsageMonitor-v${VERSION}-win64-setup.exe\`
  - 安装至当前用户目录，自动配置开始菜单快捷方式、可选开机自启，卸载时自动可逆还原 \`agy\` CLI \`statusLine\` 桥接配置。
- **便携版 / Portable ZIP**: \`AntigravityUsageMonitor-v${VERSION}-win64-portable.zip\`
  - 解压后双击 \`antigravity-usage-monitor.exe\` 即可运行，默认提供任务栏双行嵌入条、系统托盘与可随时隐藏的桌面悬浮层。

### 2. Linux x64（Rust + GPUI 原生客户端）

- **便携归档包 / Tarball**: \`AntigravityUsageMonitor-Rust-v${VERSION}-linux-x64.tar.gz\`
  - 解压后运行 \`./antigravity-usage-monitor\`（内置桌面 \`.desktop\` 文件、Waybar 配置模板与 KDE Plasma 6 Plasmoid；也支持 \`--bar-json\` 接入自定义状态栏）。

### 3. macOS 15+（Swift 原版 & Rust 跨平台版）

- **上游原版 Swift 6 菜单栏客户端 / Original Swift 6 App (Apple Silicon)**: \`AntigravityUsageMonitor-${VERSION}-macOS-arm64.dmg\` / \`.zip\`
- **Rust + GPUI 菜单栏客户端 / Rust + GPUI Menu Bar App**:
  - Apple Silicon: \`AntigravityUsageMonitor-Rust-v${VERSION}-macOS-arm64.dmg\` / \`.zip\`
  - Intel Mac: \`AntigravityUsageMonitor-Rust-v${VERSION}-macOS-x64.dmg\` / \`.zip\`

> 首次启动提示（macOS Gatekeeper）：由于安装包采用本地 ad-hoc 自签名（未经过 Apple 公证），如遇首次拦截，请在「系统设置 › 隐私与安全性」点击「仍要打开」，或执行：
> Because macOS archives are ad-hoc self-signed (not notarized by Apple), if Gatekeeper blocks first launch, choose **Open Anyway** in **System Settings › Privacy & Security**, or run:
>
> \`\`\`bash
> xattr -dr com.apple.quarantine "/Applications/Antigravity Usage Monitor.app"
> \`\`\`

### 4. Antigravity Plugin — MCP App（全平台 · Node.js 20+）

- 下载 \`AntigravityUsageMonitor-Plugin-${VERSION}.zip\` 解压至 / Extract to:
  - macOS / Linux: \`~/.gemini/config/plugins/antigravity-usage-monitor/\`
  - Windows: \`%USERPROFILE%\\.gemini\\config\\plugins\\antigravity-usage-monitor\\\`
NOTES

if [ -f "dist/SHA256SUMS.txt" ] && [ -s "dist/SHA256SUMS.txt" ]; then
  printf '\n### SHA-256 Checksums\n\n'
  while read -r sum file; do
    [ -n "${sum:-}" ] && [ -n "${file:-}" ] || continue
    printf -- '- `%s`: `%s`\n' "$file" "$sum"
  done < "dist/SHA256SUMS.txt"
elif [ -n "$SHA" ]; then
  printf '\n### SHA-256 Checksums\n\n'
  printf -- '- `AntigravityUsageMonitor-%s-macOS-arm64.zip`: `%s`\n' "$VERSION" "$SHA"
fi
