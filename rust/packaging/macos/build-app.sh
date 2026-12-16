#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
RUST_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
REPO_ROOT="$(cd "$RUST_ROOT/.." && pwd)"

APP_NAME="Antigravity Usage Monitor"
EXEC_NAME="antigravity-usage-monitor"
CODESIGN_IDENTITY="${CODESIGN_IDENTITY:--}"
SKIP_TESTS="${SKIP_TESTS:-0}"
BUILD_DMG="${BUILD_DMG:-1}"
CARGO_TARGET="${CARGO_TARGET:-}"

if [ -n "${APP_VERSION:-}" ]; then
  VERSION="${APP_VERSION#v}"
else
  VERSION="$(awk -F'"' '/^[[:space:]]*version[[:space:]]*=/{print $2; exit}' "$RUST_ROOT/Cargo.toml")"
  VERSION="${VERSION:-0.7.0}"
fi

if [ -n "$CARGO_TARGET" ]; then
  case "$CARGO_TARGET" in
    aarch64-*) ARCH="arm64" ;;
    x86_64-*)  ARCH="x64" ;;
    *)         ARCH="$CARGO_TARGET" ;;
  esac
else
  UNAME_ARCH="$(uname -m)"
  if [ "$UNAME_ARCH" = "arm64" ]; then
    ARCH="arm64"
  else
    ARCH="$UNAME_ARCH"
  fi
fi

echo "==> Building Antigravity Usage Monitor (Rust + GPUI) v${VERSION} (macOS ${ARCH})"

pushd "$RUST_ROOT" >/dev/null
if [ "$SKIP_TESTS" != "1" ]; then
  echo "==> Running cargo test --workspace..."
  cargo test --workspace
fi

echo "==> Compiling release binary..."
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
APP_BUNDLE="$DIST_ROOT/${APP_NAME}.app"
ZIP_NAME="AntigravityUsageMonitor-Rust-v${VERSION}-macOS-${ARCH}.zip"
DMG_NAME="AntigravityUsageMonitor-Rust-v${VERSION}-macOS-${ARCH}.dmg"
ZIP_PATH="$DIST_ROOT/$ZIP_NAME"
DMG_PATH="$DIST_ROOT/$DMG_NAME"
CHECKSUM_PATH="$DIST_ROOT/SHA256SUMS-macos.txt"

mkdir -p "$DIST_ROOT"
rm -rf "$APP_BUNDLE" "$ZIP_PATH" "$DMG_PATH"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$BIN_PATH" "$APP_BUNDLE/Contents/MacOS/$EXEC_NAME"
chmod +x "$APP_BUNDLE/Contents/MacOS/$EXEC_NAME"

if [ -f "$REPO_ROOT/Resources/AppIcon.icns" ]; then
  cp "$REPO_ROOT/Resources/AppIcon.icns" "$APP_BUNDLE/Contents/Resources/AppIcon.icns"
fi

cat > "$APP_BUNDLE/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>zh_CN</string>
    <key>CFBundleDisplayName</key>
    <string>Antigravity Usage Monitor</string>
    <key>CFBundleExecutable</key>
    <string>${EXEC_NAME}</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>com.cassian.antigravity-usage-monitor</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Antigravity Usage Monitor</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>15.0</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST

echo "==> Signing bundle with identity: ${CODESIGN_IDENTITY}"
codesign --force --deep --sign "$CODESIGN_IDENTITY" "$APP_BUNDLE"
codesign --verify --strict --verbose=2 "$APP_BUNDLE"

echo "==> Packaging ZIP: ${ZIP_PATH}"
ditto -c -k --sequesterRsrc --keepParent "$APP_BUNDLE" "$ZIP_PATH"

if [ "$BUILD_DMG" = "1" ]; then
  echo "==> Packaging DMG: ${DMG_PATH}"
  STAGE_DMG="$(mktemp -d "${TMPDIR:-/tmp}/aum-rust-dmg.XXXXXX")"
  trap 'rm -rf "$STAGE_DMG"' EXIT
  cp -R "$APP_BUNDLE" "$STAGE_DMG/"
  ln -s /Applications "$STAGE_DMG/Applications"
  hdiutil create \
    -volname "$APP_NAME" \
    -srcfolder "$STAGE_DMG" \
    -ov \
    -format UDZO \
    "$DMG_PATH"
fi

pushd "$DIST_ROOT" >/dev/null
if [ -f "$DMG_NAME" ]; then
  shasum -a 256 "$ZIP_NAME" "$DMG_NAME" > "$CHECKSUM_PATH"
else
  shasum -a 256 "$ZIP_NAME" > "$CHECKSUM_PATH"
fi
popd >/dev/null

echo "==> Done:"
ls -lh "$DIST_ROOT"
cat "$CHECKSUM_PATH"
