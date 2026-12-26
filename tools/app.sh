#!/bin/bash
# Builds build/Strizh.app
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --release
app=build/Strizh.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/strizh "$app/Contents/MacOS/Strizh"
cp assets/icon.icns "$app/Contents/Resources/icon.icns"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat > "$app/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.strizh.app</string>
<key>CFBundleName</key><string>Strizh</string>
<key>CFBundleExecutable</key><string>Strizh</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSMicrophoneUsageDescription</key><string>Чтобы записывать голосовые сообщения и кружки.</string>
<key>NSCameraUsageDescription</key><string>Чтобы записывать кружки. Камера включается только по кнопке.</string>
</dict></plist>
P
codesign --force --sign - "$app"
du -sh "$app"
