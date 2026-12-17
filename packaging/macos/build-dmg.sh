#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-0.1.0}"
TARGET="${2:-aarch64-apple-darwin}"
REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_DIR="$REPO_ROOT/dist/macos"
APP_DIR="$OUT_DIR/DriveSky.app"

mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

echo "Building DriveSky for $TARGET..."
(cd "$REPO_ROOT" && cargo build --release --bin drivesky --target "$TARGET")

cp "$REPO_ROOT/target/$TARGET/release/drivesky" "$APP_DIR/Contents/MacOS/drivesky"
chmod +x "$APP_DIR/Contents/MacOS/drivesky"
cp "$REPO_ROOT/packaging/macos/Info.plist" "$APP_DIR/Contents/Info.plist"
cp "$REPO_ROOT/LICENSE" "$APP_DIR/Contents/Resources/LICENSE.txt"
cp "$REPO_ROOT/NOTICE.md" "$APP_DIR/Contents/Resources/NOTICE.md"

DMG_PATH="$OUT_DIR/DriveSky-$VERSION-macos-arm64.dmg"
rm -f "$DMG_PATH"
hdiutil create -volname "DriveSky" -srcfolder "$APP_DIR" -ov -format UDZO "$DMG_PATH"
shasum -a 256 "$DMG_PATH" > "$OUT_DIR/SHA256SUMS.txt"
echo "Built $DMG_PATH"
