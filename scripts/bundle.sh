#!/usr/bin/env bash
# Build AppSweep.app (universal arm64 + x86_64) and AppSweep.dmg. Run on a Mac.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
OUT=dist
APP="$OUT/AppSweep.app"

rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

rm -rf "$OUT"; mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/appsweep" \
  target/aarch64-apple-darwin/release/appsweep \
  target/x86_64-apple-darwin/release/appsweep
sed "s/__VERSION__/$VERSION/g" packaging/Info.plist > "$APP/Contents/Info.plist"
[ -f packaging/AppIcon.icns ] && cp packaging/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns" || true

# Ad-hoc signature (enough to run locally; use your Developer ID for distribution).
codesign --force --deep --sign "${CODESIGN_IDENTITY:--}" "$APP"

hdiutil create -volname AppSweep -srcfolder "$APP" -ov -format UDZO "$OUT/AppSweep.dmg"
echo "Built $APP and $OUT/AppSweep.dmg"
