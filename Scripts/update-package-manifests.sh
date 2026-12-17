#!/usr/bin/env bash
set -euo pipefail

# Generates/updates all package manager manifests from a release version and SHA256SUMS.txt:
#   - Casks/antigravity-usage-monitor.rb            (Homebrew Cask — Swift macOS)
#   - Casks/antigravity-usage-monitor-rust.rb       (Homebrew Cask — Rust macOS arm64 & x64)
#   - bucket/antigravity-usage-monitor.json         (Scoop Bucket — Windows x64 & arm64)
#   - packaging/winget/gnmsss.AntigravityUsageMonitor*.yaml (Winget v1.6 — Windows x64 & arm64 MSI)
#   - packaging/aur/PKGBUILD & packaging/aur/.SRCINFO       (Arch Linux AUR — x86_64 & aarch64)
#
# Usage:
#   ./Scripts/update-package-manifests.sh <version> <path-to-SHA256SUMS.txt> [output-root]

VERSION="${1:?Usage: update-package-manifests.sh <version> <SHA256SUMS.txt> [output-root]}"
VERSION="${VERSION#v}"
SUMS_FILE="${2:?Usage: update-package-manifests.sh <version> <SHA256SUMS.txt> [output-root]}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
OUT_ROOT="${3:-$(cd "$SCRIPT_DIR/.." && pwd)}"

REPO="gnmsss/antigravity-usage-monitor"
BASE_URL="https://github.com/${REPO}/releases/download/v${VERSION}"
RELEASE_DATE="${RELEASE_DATE:-$(date -u +%Y-%m-%d)}"

lookup_sha() {
  local filename="$1"
  local sha
  sha="$(awk -v f="$filename" '$2 == f || $2 == ("*" f) { print tolower($1); exit }' "$SUMS_FILE")"
  if [ -z "$sha" ]; then
    echo "0000000000000000000000000000000000000000000000000000000000000000"
  else
    echo "$sha"
  fi
}

SHA_SWIFT_MAC_ARM64="$(lookup_sha "AntigravityUsageMonitor-${VERSION}-macOS-arm64.zip")"
SHA_RUST_MAC_ARM64="$(lookup_sha "AntigravityUsageMonitor-Rust-v${VERSION}-macOS-arm64.zip")"
SHA_RUST_MAC_X64="$(lookup_sha "AntigravityUsageMonitor-Rust-v${VERSION}-macOS-x64.zip")"
SHA_WIN64_ZIP="$(lookup_sha "AntigravityUsageMonitor-v${VERSION}-win64-portable.zip")"
SHA_WIN_ARM64_ZIP="$(lookup_sha "AntigravityUsageMonitor-v${VERSION}-win-arm64-portable.zip")"
SHA_WIN64_MSI="$(lookup_sha "AntigravityUsageMonitor-v${VERSION}-win64.msi")"
SHA_WIN_ARM64_MSI="$(lookup_sha "AntigravityUsageMonitor-v${VERSION}-win-arm64.msi")"
SHA_LINUX_X64_TAR="$(lookup_sha "AntigravityUsageMonitor-v${VERSION}-linux-x86_64.tar.gz")"
SHA_LINUX_ARM64_TAR="$(lookup_sha "AntigravityUsageMonitor-v${VERSION}-linux-aarch64.tar.gz")"

SHA_WIN64_MSI_UPPER="$(printf '%s' "$SHA_WIN64_MSI" | tr 'a-f' 'A-F')"
SHA_WIN_ARM64_MSI_UPPER="$(printf '%s' "$SHA_WIN_ARM64_MSI" | tr 'a-f' 'A-F')"

mkdir -p "$OUT_ROOT/Casks" \
         "$OUT_ROOT/bucket" \
         "$OUT_ROOT/packaging/winget" \
         "$OUT_ROOT/packaging/aur"

# 1. macOS Homebrew Cask — Original Swift 6 app (Apple Silicon)
cat > "$OUT_ROOT/Casks/antigravity-usage-monitor.rb" <<EOF
cask "antigravity-usage-monitor" do
  version "${VERSION}"
  sha256 "${SHA_SWIFT_MAC_ARM64}"

  url "https://github.com/${REPO}/releases/download/v#{version}/AntigravityUsageMonitor-#{version}-macOS-arm64.zip"
  name "Antigravity Usage Monitor"
  desc "Native Swift 6 macOS menu bar monitor for Antigravity official quota and local token usage"
  homepage "https://github.com/${REPO}"

  depends_on macos: ">= :sequoia"
  depends_on arch: :arm64

  app "Antigravity Usage Monitor.app"

  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/Antigravity Usage Monitor.app"],
                   must_succeed: false
  end

  zap trash: [
    "~/Library/Application Support/AntigravityUsageMonitor",
    "~/Library/Preferences/com.cassian.antigravity-usage-monitor.plist",
    "~/.gemini/config/plugins/antigravity-usage-monitor",
    "~/.gemini/antigravity/plugin_data/antigravity-usage-monitor",
    "~/.gemini/antigravity-cli/plugin_data/antigravity-usage-monitor",
  ]

  caveats <<~EOS
    This app is ad-hoc self-signed (not notarized by Apple).
    Homebrew automatically cleared the quarantine attribute during installation so you can open it directly.
  EOS
end
EOF

# 2. macOS Homebrew Cask — Rust + GPUI app (Apple Silicon & Intel)
cat > "$OUT_ROOT/Casks/antigravity-usage-monitor-rust.rb" <<EOF
cask "antigravity-usage-monitor-rust" do
  arch arm: "arm64", intel: "x64"

  version "${VERSION}"
  sha256 arm:   "${SHA_RUST_MAC_ARM64}",
         intel: "${SHA_RUST_MAC_X64}"

  url "https://github.com/${REPO}/releases/download/v#{version}/AntigravityUsageMonitor-Rust-v#{version}-macOS-#{arch}.zip"
  name "Antigravity Usage Monitor (Rust + GPUI)"
  desc "Pure Rust + GPUI macOS menu bar monitor for Antigravity official quota and local token usage"
  homepage "https://github.com/${REPO}"

  depends_on macos: ">= :sequoia"

  app "Antigravity Usage Monitor.app"

  postflight do
    system_command "/usr/bin/xattr",
                   args: ["-dr", "com.apple.quarantine", "#{appdir}/Antigravity Usage Monitor.app"],
                   must_succeed: false
  end

  zap trash: [
    "~/Library/Application Support/AntigravityUsageMonitor",
    "~/Library/Preferences/com.cassian.antigravity-usage-monitor.plist",
  ]

  caveats <<~EOS
    This app is ad-hoc self-signed (not notarized by Apple).
    Homebrew automatically cleared the quarantine attribute during installation so you can open it directly.
  EOS
end
EOF

# 3. Windows Scoop Bucket manifest (x64 & arm64)
cat > "$OUT_ROOT/bucket/antigravity-usage-monitor.json" <<EOF
{
    "version": "${VERSION}",
    "description": "Native Rust + GPUI desktop monitor for Antigravity official quota and local token usage (taskbar dock, floating capsule/ball, analytics dashboard).",
    "homepage": "https://github.com/${REPO}",
    "license": "MIT",
    "architecture": {
        "64bit": {
            "url": "${BASE_URL}/AntigravityUsageMonitor-v${VERSION}-win64-portable.zip",
            "hash": "${SHA_WIN64_ZIP}"
        },
        "arm64": {
            "url": "${BASE_URL}/AntigravityUsageMonitor-v${VERSION}-win-arm64-portable.zip",
            "hash": "${SHA_WIN_ARM64_ZIP}"
        }
    },
    "bin": "antigravity-usage-monitor.exe",
    "shortcuts": [
        [
            "antigravity-usage-monitor.exe",
            "Antigravity Usage Monitor"
        ]
    ],
    "pre_uninstall": [
        "Stop-Process -Name 'antigravity-usage-monitor' -Force -ErrorAction SilentlyContinue"
    ],
    "checkver": "github",
    "autoupdate": {
        "architecture": {
            "64bit": {
                "url": "https://github.com/${REPO}/releases/download/v\$version/AntigravityUsageMonitor-v\$version-win64-portable.zip"
            },
            "arm64": {
                "url": "https://github.com/${REPO}/releases/download/v\$version/AntigravityUsageMonitor-v\$version-win-arm64-portable.zip"
            }
        },
        "hash": {
            "url": "\$baseurl/SHA256SUMS.txt"
        }
    }
}
EOF

# 4. Windows Winget v1.6 multi-file manifests (x64 & arm64 MSI)
cat > "$OUT_ROOT/packaging/winget/gnmsss.AntigravityUsageMonitor.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.version.1.6.0.schema.json
PackageIdentifier: gnmsss.AntigravityUsageMonitor
PackageVersion: ${VERSION}
DefaultLocale: en-US
ManifestType: version
ManifestVersion: 1.6.0
EOF

cat > "$OUT_ROOT/packaging/winget/gnmsss.AntigravityUsageMonitor.locale.en-US.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.defaultLocale.1.6.0.schema.json
PackageIdentifier: gnmsss.AntigravityUsageMonitor
PackageVersion: ${VERSION}
PackageLocale: en-US
Publisher: Antigravity Usage Monitor
PublisherUrl: https://github.com/${REPO}
PublisherSupportUrl: https://github.com/${REPO}/issues
PackageName: Antigravity Usage Monitor
PackageUrl: https://github.com/${REPO}
License: MIT
LicenseUrl: https://github.com/${REPO}/blob/main/LICENSE
ShortDescription: Native Rust + GPUI desktop monitor for Antigravity official quota and local token usage
Description: >-
  Tracks official 5-hour and weekly Antigravity quota safe-pace lines from agy CLI
  statusLine snapshots, paired with local read-only transcript analytics, cache savings,
  and multi-agent collaboration breakdowns. Features a Direct2D taskbar dock, floating
  capsule/ball, Light/Dark themes, and SHA-256 verified in-app updates.
Moniker: antigravity-usage-monitor
Tags:
  - antigravity
  - agy
  - ai
  - usage-monitor
  - rust
  - gpui
ReleaseNotesUrl: https://github.com/${REPO}/releases/tag/v${VERSION}
ManifestType: defaultLocale
ManifestVersion: 1.6.0
EOF

cat > "$OUT_ROOT/packaging/winget/gnmsss.AntigravityUsageMonitor.locale.zh-CN.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.locale.1.6.0.schema.json
PackageIdentifier: gnmsss.AntigravityUsageMonitor
PackageVersion: ${VERSION}
PackageLocale: zh-CN
Publisher: Antigravity Usage Monitor
PublisherUrl: https://github.com/${REPO}
PublisherSupportUrl: https://github.com/${REPO}/issues
PackageName: Antigravity Usage Monitor
PackageUrl: https://github.com/${REPO}
License: MIT
LicenseUrl: https://github.com/${REPO}/blob/main/LICENSE
ShortDescription: 纯 Rust + GPUI 原生 Antigravity 官方配额与本地 Token 用量监控工具
Description: >-
  通过 agy CLI 官方 statusLine 快照实时跟踪 5 小时 / 周配额安全配速线，并结合纯本地只读
  日志分析缓存省钱、估算 API 费用与多代理协作消耗。提供 Direct2D 任务栏双行嵌入条、
  桌面悬浮胶囊/悬浮球、深浅双主题与 SHA-256 校验在线升级。
ReleaseNotesUrl: https://github.com/${REPO}/releases/tag/v${VERSION}
ManifestType: locale
ManifestVersion: 1.6.0
EOF

cat > "$OUT_ROOT/packaging/winget/gnmsss.AntigravityUsageMonitor.installer.yaml" <<EOF
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.installer.1.6.0.schema.json
PackageIdentifier: gnmsss.AntigravityUsageMonitor
PackageVersion: ${VERSION}
InstallerLocale: en-US
Platform:
  - Windows.Desktop
MinimumOSVersion: 10.0.19041.0
InstallerType: msi
Scope: user
InstallModes:
  - interactive
  - silent
  - silentWithProgress
UpgradeBehavior: install
ReleaseDate: ${RELEASE_DATE}
AppsAndFeaturesEntries:
  - DisplayName: Antigravity Usage Monitor
    Publisher: Antigravity Usage Monitor
    DisplayVersion: ${VERSION}
    UpgradeCode: '{8E3B1B8D-7A42-4D9A-9D5E-1A4C52E89B41}'
Installers:
  - Architecture: x64
    InstallerUrl: ${BASE_URL}/AntigravityUsageMonitor-v${VERSION}-win64.msi
    InstallerSha256: ${SHA_WIN64_MSI_UPPER}
  - Architecture: arm64
    InstallerUrl: ${BASE_URL}/AntigravityUsageMonitor-v${VERSION}-win-arm64.msi
    InstallerSha256: ${SHA_WIN_ARM64_MSI_UPPER}
ManifestType: installer
ManifestVersion: 1.6.0
EOF

# 5. Arch Linux AUR PKGBUILD + .SRCINFO (x86_64 & aarch64)
cat > "$OUT_ROOT/packaging/aur/PKGBUILD" <<EOF
# Maintainer: Antigravity Usage Monitor <noreply@users.noreply.github.com>
pkgname=antigravity-usage-monitor-bin
pkgver=${VERSION}
pkgrel=1
pkgdesc="Native Rust + GPUI desktop monitor for Antigravity official quota and local token usage"
arch=('x86_64' 'aarch64')
url="https://github.com/${REPO}"
license=('MIT')
depends=('fontconfig' 'freetype2' 'libxkbcommon' 'alsa-lib' 'vulkan-icd-loader' 'openssl')
optdepends=(
  'mesa: Vulkan / Lavapipe GPU rendering support'
  'waybar: Top-bar JSON integration via --bar-json'
)
provides=('antigravity-usage-monitor')
conflicts=('antigravity-usage-monitor')
source_x86_64=("${BASE_URL}/AntigravityUsageMonitor-v\${pkgver}-linux-x86_64.tar.gz")
source_aarch64=("${BASE_URL}/AntigravityUsageMonitor-v\${pkgver}-linux-aarch64.tar.gz")
sha256sums_x86_64=('${SHA_LINUX_X64_TAR}')
sha256sums_aarch64=('${SHA_LINUX_ARM64_TAR}')

package() {
  local stage="\${srcdir}/AntigravityUsageMonitor-v\${pkgver}-linux-\${CARCH}"
  install -Dm755 "\${stage}/antigravity-usage-monitor" "\${pkgdir}/usr/bin/antigravity-usage-monitor"
  install -Dm644 "\${stage}/antigravity-usage-monitor.desktop" "\${pkgdir}/usr/share/applications/antigravity-usage-monitor.desktop"
  install -Dm644 "\${stage}/antigravity-usage-monitor.svg" "\${pkgdir}/usr/share/icons/hicolor/scalable/apps/antigravity-usage-monitor.svg"
  install -Dm644 "\${stage}/waybar-example.jsonc" "\${pkgdir}/usr/share/antigravity-usage-monitor/waybar-example.jsonc"
  cp -R "\${stage}/kde-plasmoid" "\${pkgdir}/usr/share/antigravity-usage-monitor/kde-plasmoid"
  if [ -f "\${stage}/LICENSE" ]; then
    install -Dm644 "\${stage}/LICENSE" "\${pkgdir}/usr/share/licenses/\${pkgname}/LICENSE"
  fi
}
EOF

cat > "$OUT_ROOT/packaging/aur/.SRCINFO" <<EOF
pkgbase = antigravity-usage-monitor-bin
	pkgdesc = Native Rust + GPUI desktop monitor for Antigravity official quota and local token usage
	pkgver = ${VERSION}
	pkgrel = 1
	url = https://github.com/${REPO}
	arch = x86_64
	arch = aarch64
	license = MIT
	depends = fontconfig
	depends = freetype2
	depends = libxkbcommon
	depends = alsa-lib
	depends = vulkan-icd-loader
	depends = openssl
	optdepends = mesa: Vulkan / Lavapipe GPU rendering support
	optdepends = waybar: Top-bar JSON integration via --bar-json
	provides = antigravity-usage-monitor
	conflicts = antigravity-usage-monitor
	source_x86_64 = ${BASE_URL}/AntigravityUsageMonitor-v${VERSION}-linux-x86_64.tar.gz
	sha256sums_x86_64 = ${SHA_LINUX_X64_TAR}
	source_aarch64 = ${BASE_URL}/AntigravityUsageMonitor-v${VERSION}-linux-aarch64.tar.gz
	sha256sums_aarch64 = ${SHA_LINUX_ARM64_TAR}

pkgname = antigravity-usage-monitor-bin
EOF

echo "==> Updated package manager manifests for v${VERSION} under ${OUT_ROOT}:"
ls -la "$OUT_ROOT/Casks" "$OUT_ROOT/bucket" "$OUT_ROOT/packaging/winget" "$OUT_ROOT/packaging/aur"
