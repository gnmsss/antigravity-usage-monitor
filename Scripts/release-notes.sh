#!/usr/bin/env bash
# Generate bilingual GitHub Release notes from CHANGELOG.zh-CN.md + CHANGELOG.md
# + multi-platform install guide + SHA-256 checksums.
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

### 1. Windows 11 / 10（x64 & ARM64 · Rust + GPUI 原生客户端）

- **MSI 安装包（推荐，免管理员权限） / Windows MSI Installer**: \`AntigravityUsageMonitor-v${VERSION}-win64.msi\` / \`win-arm64.msi\`
- **NSIS 安装包（免管理员权限） / Per-User NSIS Installer**: \`AntigravityUsageMonitor-v${VERSION}-win64-setup.exe\` / \`win-arm64-setup.exe\`
- **便携版 / Portable ZIP**: \`AntigravityUsageMonitor-v${VERSION}-win64-portable.zip\` / \`win-arm64-portable.zip\`
- **Scoop 一键安装**: \`scoop bucket add aum https://github.com/gnmsss/antigravity-usage-monitor && scoop install aum/antigravity-usage-monitor\`
- **Winget 清单**: 仓库 \`packaging/winget/\`（支持 \`winget install --manifest packaging/winget\`）

### 2. Linux（x86_64 & ARM64 · Rust + GPUI 原生客户端）

- **Debian / Ubuntu 安装包 / DEB Package**: \`AntigravityUsageMonitor-v${VERSION}-linux-x86_64.deb\` / \`linux-aarch64.deb\`
- **Fedora / RHEL / openSUSE 安装包 / RPM Package**: \`AntigravityUsageMonitor-v${VERSION}-linux-x86_64.rpm\` / \`linux-aarch64.rpm\`
- **通用单文件 AppImage（支持应用内自动升级）**: \`AntigravityUsageMonitor-v${VERSION}-linux-x86_64.AppImage\` / \`linux-aarch64.AppImage\`
- **通用便携归档包 / Tarball**: \`AntigravityUsageMonitor-v${VERSION}-linux-x86_64.tar.gz\` / \`linux-aarch64.tar.gz\`（内置 \`.desktop\`、Waybar 配置模板与 KDE Plasma 6 Plasmoid，支持 \`--bar-json\`）
- **Arch Linux (AUR)**: 仓库 \`packaging/aur/PKGBUILD\`（\`makepkg -si\`）

### 3. macOS 15+（Swift 原版 & Rust 跨平台版）

- **Homebrew Cask（推荐，直接可用）**:
  - Rust + GPUI（Apple Silicon & Intel）: \`brew tap gnmsss/antigravity-usage-monitor https://github.com/gnmsss/antigravity-usage-monitor && brew install --cask antigravity-usage-monitor-rust\`
  - 原版 Swift 6（Apple Silicon）: \`brew install --cask antigravity-usage-monitor\`
- **原版 Swift 6（Apple Silicon）**: \`AntigravityUsageMonitor-${VERSION}-macOS-arm64.dmg\` / \`.zip\`
- **Rust + GPUI（Apple Silicon / Intel）**: \`AntigravityUsageMonitor-Rust-v${VERSION}-macOS-arm64.dmg\` / \`macOS-x64.dmg\`

> 首次打开若遇 macOS Gatekeeper 拦截（ad-hoc 自签名），请在「系统设置 › 隐私与安全性」点击「仍要打开」，或运行 / If blocked on first launch, run:
> \`xattr -dr com.apple.quarantine "/Applications/Antigravity Usage Monitor.app"\`

### 4. Antigravity Plugin — MCP App（全平台 · Node.js 20+）

- 下载 \`AntigravityUsageMonitor-Plugin-${VERSION}.zip\` 解压至 \`~/.gemini/config/plugins/antigravity-usage-monitor/\`（Windows: \`%USERPROFILE%\\.gemini\\config\\plugins\\antigravity-usage-monitor\\\`）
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
