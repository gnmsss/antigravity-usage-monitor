#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
RUST_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
REPO_ROOT="$(cd "$RUST_ROOT/.." && pwd)"

EXEC_NAME="antigravity-usage-monitor"
SKIP_TESTS="${SKIP_TESTS:-0}"
BUILD_DEB="${BUILD_DEB:-1}"
BUILD_RPM="${BUILD_RPM:-1}"
BUILD_APPIMAGE="${BUILD_APPIMAGE:-1}"
APPIMAGETOOL="${APPIMAGETOOL:-}"
CARGO_TARGET="${CARGO_TARGET:-}"

if [ -n "${APP_VERSION:-}" ]; then
  VERSION="${APP_VERSION#v}"
else
  VERSION="$(awk -F'"' '/^[[:space:]]*version[[:space:]]*=/{print $2; exit}' "$RUST_ROOT/Cargo.toml")"
  VERSION="${VERSION:-0.7.1}"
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
CHECKSUM_PATH="$DIST_ROOT/SHA256SUMS-linux-${ARCH}.txt"

TMP_WORK="$(mktemp -d "${TMPDIR:-/tmp}/aum-linux-pkg.XXXXXX")"
trap 'rm -rf "$TMP_WORK"' EXIT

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
- CLI modes (\`--bar-json\`, \`--statusline-bridge\`, \`--sync-quota-once\`, \`--check-update\`, \`--parity-json\`)
  require zero GPU or display server.
- On older VMs without a hardware Vulkan GPU, install Mesa software Vulkan (\`mesa-vulkan-drivers\`)
  and launch with:
    VK_ICD_FILENAMES=/usr/share/vulkan/icd.d/lvp_icd.${ARCH}.json antigravity-usage-monitor
README

echo "==> Packaging tarball: ${TAR_PATH}"
tar -C "$DIST_ROOT" -czf "$TAR_PATH" "$STAGE_NAME"

BUILT_FILES=("$TAR_NAME")

# 1. Debian / Ubuntu .deb package
if [ "$BUILD_DEB" = "1" ] && command -v dpkg-deb >/dev/null 2>&1; then
  case "$ARCH" in
    x86_64|amd64)   DEB_ARCH="amd64" ;;
    aarch64|arm64)  DEB_ARCH="arm64" ;;
    *)              DEB_ARCH="$ARCH" ;;
  esac
  DEB_NAME="AntigravityUsageMonitor-v${VERSION}-linux-${ARCH}.deb"
  DEB_PATH="$DIST_ROOT/$DEB_NAME"
  DEB_STAGE="$TMP_WORK/deb-root"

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
Depends: libc6, libfontconfig1, libfreetype6, libxkbcommon0, libasound2t64 | libasound2, libvulkan1, libssl3t64 | libssl3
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
  BUILT_FILES+=("$DEB_NAME")
fi

# 2. Fedora / RHEL / openSUSE .rpm package
if [ "$BUILD_RPM" = "1" ] && command -v rpmbuild >/dev/null 2>&1; then
  case "$ARCH" in
    x86_64|amd64)   RPM_ARCH="x86_64" ;;
    aarch64|arm64)  RPM_ARCH="aarch64" ;;
    *)              RPM_ARCH="$ARCH" ;;
  esac
  RPM_VERSION="${VERSION%%-*}"
  RPM_NAME="AntigravityUsageMonitor-v${VERSION}-linux-${ARCH}.rpm"
  RPM_PATH="$DIST_ROOT/$RPM_NAME"
  RPM_TOP="$TMP_WORK/rpmbuild"
  mkdir -p "$RPM_TOP/BUILD" "$RPM_TOP/RPMS" "$RPM_TOP/SOURCES" "$RPM_TOP/SPECS" "$RPM_TOP/SRPMS"

  cat > "$RPM_TOP/SPECS/antigravity-usage-monitor.spec" <<SPEC
%global debug_package %{nil}
%global _build_id_links none

Name:           antigravity-usage-monitor
Version:        ${RPM_VERSION}
Release:        1
Summary:        Native Rust + GPUI Antigravity quota and local token usage monitor
License:        MIT
URL:            https://github.com/gnmsss/antigravity-usage-monitor
AutoReqProv:    no
Requires:       libfontconfig.so.1()(64bit)
Requires:       libfreetype.so.6()(64bit)
Requires:       libxkbcommon.so.0()(64bit)
Requires:       libasound.so.2()(64bit)
Requires:       libvulkan.so.1()(64bit)
Requires:       libssl.so.3()(64bit)

%description
Tracks official 5-hour and weekly Antigravity quota safe-pace lines via agy CLI
statusLine, paired with local read-only transcript analytics, cache savings,
and multi-agent collaboration breakdowns.

%install
mkdir -p %{buildroot}/usr/bin
mkdir -p %{buildroot}/usr/share/applications
mkdir -p %{buildroot}/usr/share/icons/hicolor/scalable/apps
mkdir -p %{buildroot}/usr/share/antigravity-usage-monitor
install -m755 "${BIN_PATH}" %{buildroot}/usr/bin/${EXEC_NAME}
install -m644 "${SCRIPT_DIR}/antigravity-usage-monitor.desktop" %{buildroot}/usr/share/applications/antigravity-usage-monitor.desktop
install -m644 "${SCRIPT_DIR}/antigravity-usage-monitor.svg" %{buildroot}/usr/share/icons/hicolor/scalable/apps/antigravity-usage-monitor.svg
install -m644 "${SCRIPT_DIR}/waybar-example.jsonc" %{buildroot}/usr/share/antigravity-usage-monitor/waybar-example.jsonc
cp -R "${SCRIPT_DIR}/plasmoid" %{buildroot}/usr/share/antigravity-usage-monitor/kde-plasmoid

%files
/usr/bin/${EXEC_NAME}
/usr/share/applications/antigravity-usage-monitor.desktop
/usr/share/icons/hicolor/scalable/apps/antigravity-usage-monitor.svg
/usr/share/antigravity-usage-monitor
SPEC

  echo "==> Packaging RPM package: ${RPM_PATH}"
  rm -f "$RPM_PATH"
  rpmbuild --define "_topdir $RPM_TOP" --target "$RPM_ARCH" -bb "$RPM_TOP/SPECS/antigravity-usage-monitor.spec"
  BUILT_RPM="$(find "$RPM_TOP/RPMS" -name '*.rpm' -type f | head -n 1)"
  if [ -n "$BUILT_RPM" ] && [ -f "$BUILT_RPM" ]; then
    cp "$BUILT_RPM" "$RPM_PATH"
    BUILT_FILES+=("$RPM_NAME")
  fi
fi

# 3. Universal Linux AppImage
if [ "$BUILD_APPIMAGE" = "1" ]; then
  TOOL_BIN="$APPIMAGETOOL"
  if [ -z "$TOOL_BIN" ] && command -v appimagetool >/dev/null 2>&1; then
    TOOL_BIN="$(command -v appimagetool)"
  fi
  if [ -n "$TOOL_BIN" ] && [ -x "$TOOL_BIN" ]; then
    APPIMAGE_NAME="AntigravityUsageMonitor-v${VERSION}-linux-${ARCH}.AppImage"
    APPIMAGE_PATH="$DIST_ROOT/$APPIMAGE_NAME"
    APPDIR="$TMP_WORK/AppDir"

    mkdir -p "$APPDIR/usr/bin" \
             "$APPDIR/usr/share/applications" \
             "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
             "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
             "$APPDIR/usr/share/antigravity-usage-monitor"

    install -m755 "$BIN_PATH" "$APPDIR/usr/bin/$EXEC_NAME"
    install -m644 "$SCRIPT_DIR/antigravity-usage-monitor.desktop" "$APPDIR/antigravity-usage-monitor.desktop"
    install -m644 "$SCRIPT_DIR/antigravity-usage-monitor.desktop" "$APPDIR/usr/share/applications/antigravity-usage-monitor.desktop"
    install -m644 "$SCRIPT_DIR/antigravity-usage-monitor.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/antigravity-usage-monitor.svg"
    install -m644 "$SCRIPT_DIR/waybar-example.jsonc" "$APPDIR/usr/share/antigravity-usage-monitor/waybar-example.jsonc"
    cp -R "$SCRIPT_DIR/plasmoid" "$APPDIR/usr/share/antigravity-usage-monitor/kde-plasmoid"

    if command -v rsvg-convert >/dev/null 2>&1; then
      rsvg-convert -w 256 -h 256 "$SCRIPT_DIR/antigravity-usage-monitor.svg" -o "$APPDIR/antigravity-usage-monitor.png"
      cp "$APPDIR/antigravity-usage-monitor.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/antigravity-usage-monitor.png"
      ln -sf antigravity-usage-monitor.png "$APPDIR/.DirIcon"
    else
      cp "$SCRIPT_DIR/antigravity-usage-monitor.svg" "$APPDIR/antigravity-usage-monitor.svg"
      ln -sf antigravity-usage-monitor.svg "$APPDIR/.DirIcon"
    fi

    cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/antigravity-usage-monitor" "$@"
APPRUN
    chmod +x "$APPDIR/AppRun"

    echo "==> Packaging AppImage: ${APPIMAGE_PATH}"
    rm -f "$APPIMAGE_PATH"
    ARCH="$ARCH" "$TOOL_BIN" --appimage-extract-and-run --no-appstream "$APPDIR" "$APPIMAGE_PATH"
    chmod +x "$APPIMAGE_PATH"
    BUILT_FILES+=("$APPIMAGE_NAME")
  else
    echo "==> Skipping AppImage (appimagetool not found; set APPIMAGETOOL to enable)"
  fi
fi

pushd "$DIST_ROOT" >/dev/null
sha256sum "${BUILT_FILES[@]}" > "$CHECKSUM_PATH"
popd >/dev/null

echo "==> Done:"
for f in "${BUILT_FILES[@]}"; do
  ls -lh "$DIST_ROOT/$f"
done
cat "$CHECKSUM_PATH"
