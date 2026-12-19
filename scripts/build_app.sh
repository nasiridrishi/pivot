#!/bin/bash
# Builds target/release/Pivot.app from app/. Needs only the Command Line Tools.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
build=(swift build -c release --package-path app --scratch-path target/app)
"${build[@]}"
binaries=$("${build[@]}" --show-bin-path)
bundle=target/release/Pivot.app

mkdir -p "$bundle/Contents/MacOS"
install -m 755 "$binaries/Andeth" "$bundle/Contents/MacOS/Pivot"
# SwiftPM records the oldest system it builds for as the SDK too, and macOS draws the windows of
# an app with an old SDK in the old style, without glass. 14.0 is the minimum in Package.swift.
vtool -set-build-version macos 14.0 "$(xcrun --show-sdk-version)" -replace \
    -output "$bundle/Contents/MacOS/Pivot" "$bundle/Contents/MacOS/Pivot"
cat > "$bundle/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>local.andeth.menubar</string>
    <key>CFBundleName</key>
    <string>Pivot</string>
    <key>CFBundleExecutable</key>
    <string>Pivot</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>LSUIElement</key>
    <true/>
</dict>
</plist>
PLIST
plutil -lint -s "$bundle/Contents/Info.plist"
# Signed for this Mac only, which is enough to run and to be a login item.
codesign --force --sign - "$bundle"
codesign --verify --strict "$bundle"
echo "built $bundle"
