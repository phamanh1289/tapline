#!/bin/bash
# Builds Tapline.app into dist/.
#   --install     copy it to /Applications
#   --universal   for Apple and Intel processors in one file
#   --zip         also make dist/Tapline-macos.zip, which the installer and updates use
# With TAPLINE_SIGN_ID ("Developer ID Application: ...") it is signed for other computers, and with
# APPLE_ID, APPLE_TEAM_ID and APPLE_PASSWORD (an app-specific password) also notarized by Apple.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP="dist/Tapline.app"
INSTALL="" UNIVERSAL="" ZIP=""
for a in "$@"; do
  case "$a" in
    --install) INSTALL=1 ;;
    --universal) UNIVERSAL=1 ;;
    --zip) ZIP=1 ;;
    *) echo "Unknown option $a" >&2; exit 2 ;;
  esac
done

BINARY=target/release/tapline
if [ -n "$UNIVERSAL" ]; then
  export MACOSX_DEPLOYMENT_TARGET=12.0
  TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
  # shellcheck disable=SC2086
  rustup target add $TARGETS
  for t in $TARGETS; do cargo build --release --locked --target "$t"; done
  BINARY=target/tapline-universal
  lipo -create -output "$BINARY" target/aarch64-apple-darwin/release/tapline target/x86_64-apple-darwin/release/tapline
else
  cargo build --release
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/tapline"
cp THIRD-PARTY.txt "$APP/Contents/Resources/"

ICONS=$(mktemp -d)/tapline.iconset
mkdir -p "$ICONS"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon-1024.png --out "$ICONS/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/icon-1024.png --out "$ICONS/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONS" -o "$APP/Contents/Resources/tapline.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Tapline</string>
  <key>CFBundleDisplayName</key><string>Tapline</string>
  <key>CFBundleIdentifier</key><string>dev.tapline.Tapline</string>
  <key>CFBundleExecutable</key><string>tapline</string>
  <key>CFBundleIconFile</key><string>tapline</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>Tapline finds phones that you pair over Wi-Fi.</string>
  <key>NSBonjourServices</key><array><string>_adb-tls-pairing._tcp</string><string>_adb-tls-connect._tcp</string></array>
</dict></plist>
PLIST

if [ -n "${TAPLINE_SIGN_ID:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$TAPLINE_SIGN_ID" "$APP"
  if [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ]; then
    ditto -c -k --keepParent "$APP" dist/notarize.zip
    xcrun notarytool submit dist/notarize.zip --wait --apple-id "$APPLE_ID" --team-id "$APPLE_TEAM_ID" --password "$APPLE_PASSWORD"
    xcrun stapler staple "$APP"
    rm dist/notarize.zip
  fi
else
  # Enough for this Mac and for the installer. A copy downloaded with a browser is stopped by macOS.
  codesign --force --sign - "$APP"
fi
codesign --verify --deep --strict "$APP"
echo "Built $APP"

if [ -n "$ZIP" ]; then
  rm -f dist/Tapline-macos.zip
  ditto -c -k --keepParent "$APP" dist/Tapline-macos.zip
  echo "Built dist/Tapline-macos.zip"
fi

if [ -n "$INSTALL" ]; then
  rm -rf "/Applications/Tapline.app"
  cp -R "$APP" /Applications/
  echo "Installed to /Applications/Tapline.app"
fi
