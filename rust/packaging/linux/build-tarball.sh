#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
RUST_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
REPO_ROOT="$(cd "$RUST_ROOT/.." && pwd)"

EXEC_NAME="antigravity-usage-monitor"
SKIP_TESTS="${SKIP_TESTS:-0}"
BUILD_DEB="${BUILD_DEB:-1}"
CARGO_TARGET="${CARGO_TARGET:-}"

if [ -n "${APP_VERSION:-}" ]; then
  VERSION="${APP_VERSION#v}"
else
  VERSION="$(awk -F'"' '/^[[:space:]]*version[[:space:]]*=/{print $2; exit}' "$RUST_ROOT/Cargo.toml")"
  VERSION="${VERSION:-0.7.0}"
fi

if [ -n "$CARGO_TARGET" ]; then
  ARCH="${CARGO_TARGET%%-*}"
else
  ARCH="$(uname -m)"
fi

echo "==> Building Antigravity Usage Monitor v${VERSION} (Linux ${ARCH})"

pushd "$RUST_ROOT" >/dev/null
if [ "$SKIP_TESTS" != "1" ]; then
  echo "==> Running cargo test --workspace..."
  cargo test --workspace
fi

echo "==> Compiling release binary (Wayland + X11 + Vulkan GPUI)..."
if [ -n "$CARGO_TARGET" ]; then
  cargo build --release --target "$CARGO_TARGET" --bin "$EXEC_NAME"
  BIN_PATH="$RUST_ROOT/target/$CARGO_TARGET/release/$EXEC_NAME"
else
  cargo build --release --bin "$EXEC_NAME"
  BIN_PATH="$RUST_ROOT/target/release/$EXEC_NAME"
fi
popd >/dev/null

if [ ! -f "$BIN_PATH" ]; then
  echo "Error: compiled binary not found at $BIN_PATH" >&2
  exit 1
fi

DIST_ROOT="$RUST_ROOT/dist"
STAGE_NAME="AntigravityUsageMonitor-v${VERSION}-linux-${ARCH}"
STAGE_DIR="$DIST_ROOT/$STAGE_NAME"
TAR_NAME="${STAGE_NAME}.tar.gz"
TAR_PATH="$DIST_ROOT/$TAR_NAME"
CHECKSUM_PATH="$DIST_ROOT/SHA256SUMS-linux.txt"

mkdir -p "$DIST_ROOT"
rm -rf "$STAGE_DIR" "$TAR_PATH"
mkdir -p "$STAGE_DIR"

cp "$BIN_PATH" "$STAGE_DIR/$EXEC_NAME"
chmod +x "$STAGE_DIR/$EXEC_NAME"
cp "$SCRIPT_DIR/antigravity-usage-monitor.desktop" "$STAGE_DIR/"
cp "$SCRIPT_DIR/antigravity-usage-monitor.svg" "$STAGE_DIR/"
cp "$SCRIPT_DIR/waybar-example.jsonc" "$STAGE_DIR/"
cp -R "$SCRIPT_DIR/plasmoid" "$STAGE_DIR/kde-plasmoid"

if [ -f "$REPO_ROOT/LICENSE" ]; then
  cp "$REPO_ROOT/LICENSE" "$STAGE_DIR/LICENSE"
fi

cat > "$STAGE_DIR/README-Linux.txt" <<README
Antigravity Usage Monitor v${VERSION} (Linux ${ARCH})
======================================================

Pure Rust + GPUI native desktop client (Wayland + X11, zero Electron / WebView).

Quick Install (User-Local)
--------------------------
1. Install binary to PATH:
   install -Dm755 antigravity-usage-monitor ~/.local/bin/antigravity-usage-monitor
2. Install desktop entry & icon:
   install -Dm644 antigravity-usage-monitor.desktop ~/.local/share/applications/antigravity-usage-monitor.desktop
   install -Dm644 antigravity-usage-monitor.svg ~/.local/share/icons/hicolor/scalable/apps/antigravity-usage-monitor.svg

Desktop Environment Integrations
--------------------------------
- GNOME (Wayland & X11):
  Exports D-Bus org.kde.StatusNotifierItem with live X-Ayatana-Label top-bar text
  (works out of the box with Ubuntu AppIndicators / AppIndicator GNOME extension).
- KDE Plasma 6:
  Provides native SNI tray + DBusMenu, plus optional read-only QML Plasmoid in
  ./kde-plasmoid/ reading \$XDG_RUNTIME_DIR/antigravity-usage-monitor/status.json:
    kpackagetool6 --type Plasma/Applet --install ./kde-plasmoid
- Hyprland / Sway / wlroots Wayland:
  Supports native wlr-layer-shell floating capsule/ball overlay AND Waybar JSON:
    See ./waybar-example.jsonc (uses \`antigravity-usage-monitor --bar-json\`).
- X11 (XFCE / i3 / Cinnamon / GNOME Xorg):
  Supports draggable always-on-top floating ball/capsule with edge auto-hide.

Headless / Software Vulkan Fallback
-----------------------------------
- CLI modes (\`--bar-json\`, \`--statusline-bridge\`, \`--sync-quota-once\`, \`--parity-json\`)
  require zero GPU or display server.
- On older VMs without a hardware Vulkan GPU, install Mesa software Vulkan (\`mesa-vulkan-drivers\`)
  and launch with:
    VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.${ARCH}.json antigravity-usage-monitor
README

echo "==> Packaging tarball: ${TAR_PATH}"
tar -C "$DIST_ROOT" -czf "$TAR_PATH" "$STAGE_NAME"

DEB_NAME=""
if [ "$BUILD_DEB" = "1" ] && command -v dpkg-deb >/dev/null 2>&1; then
  case "$ARCH" in
    x86_64|amd64)   DEB_ARCH="amd64" ;;
    aarch64|arm64)  DEB_ARCH="arm64" ;;
    *)              DEB_ARCH="$ARCH" ;;
  esac
  DEB_NAME="AntigravityUsageMonitor-v${VERSION}-linux-${ARCH}.deb"
  DEB_PATH="$DIST_ROOT/$DEB_NAME"
  DEB_STAGE="$(mktemp -d "${TMPDIR:-/tmp}/aum-deb.XXXXXX")"
  trap 'rm -rf "$DEB_STAGE"' EXIT

  mkdir -p "$DEB_STAGE/DEBIAN" \
           "$DEB_STAGE/usr/bin" \
           "$DEB_STAGE/usr/share/applications" \
           "$DEB_STAGE/usr/share/icons/hicolor/scalable/apps" \
           "$DEB_STAGE/usr/share/antigravity-usage-monitor"

  install -m755 "$BIN_PATH" "$DEB_STAGE/usr/bin/$EXEC_NAME"
  install -m644 "$SCRIPT_DIR/antigravity-usage-monitor.desktop" "$DEB_STAGE/usr/share/applications/antigravity-usage-monitor.desktop"
  install -m644 "$SCRIPT_DIR/antigravity-usage-monitor.svg" "$DEB_STAGE/usr/share/icons/hicolor/scalable/apps/antigravity-usage-monitor.svg"
  install -m644 "$SCRIPT_DIR/waybar-example.jsonc" "$DEB_STAGE/usr/share/antigravity-usage-monitor/waybar-example.jsonc"
  cp -R "$SCRIPT_DIR/plasmoid" "$DEB_STAGE/usr/share/antigravity-usage-monitor/kde-plasmoid"

  INSTALLED_KB="$(du -sk "$DEB_STAGE/usr" | awk '{print $1}')"
  cat > "$DEB_STAGE/DEBIAN/control" <<CONTROL
Package: antigravity-usage-monitor
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_KB}
Depends: libc6, libfontconfig1, libfreetype6, libxkbcommon0, libasound2t64 | libasound2, libvulkan1
Maintainer: Antigravity Usage Monitor <noreply@users.noreply.github.com>
Homepage: https://github.com/gnmsss/antigravity-usage-monitor
Description: Native Rust + GPUI Antigravity quota and local token usage monitor
 Tracks official 5-hour and weekly quota safe-pace lines via agy CLI statusLine,
 paired with local read-only transcript analytics, cache savings, and multi-agent
 collaboration breakdowns.
CONTROL

  echo "==> Packaging Debian package: ${DEB_PATH}"
  rm -f "$DEB_PATH"
  dpkg-deb --root-owner-group --build "$DEB_STAGE" "$DEB_PATH"
fi

pushd "$DIST_ROOT" >/dev/null
if [ -n "$DEB_NAME" ] && [ -f "$DEB_NAME" ]; then
  sha256sum "$TAR_NAME" "$DEB_NAME" > "$CHECKSUM_PATH"
else
  sha256sum "$TAR_NAME" > "$CHECKSUM_PATH"
fi
popd >/dev/null

echo "==> Done:"
ls -lh "$TAR_PATH"
if [ -n "$DEB_NAME" ] && [ -f "$DIST_ROOT/$DEB_NAME" ]; then
  ls -lh "$DIST_ROOT/$DEB_NAME"
fi
cat "$CHECKSUM_PATH"
