#!/bin/sh
set -eu
version=$(sed -n 's/^version = "\([0-9.]*\)"$/\1/p' Cargo.toml)
test -n "$version"
app=dist/Nevisa.app/Contents
mkdir -p "$app/MacOS" "$app/Resources"
cp assets/nevisa.icns "$app/Resources/"
install -m755 target/release/nevisa-desktop "$app/MacOS/nevisa-desktop"
cat > "$app/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>nevisa-desktop</string>
<key>CFBundleIdentifier</key><string>local.nevisa.desktop</string>
<key>CFBundleIconFile</key><string>nevisa.icns</string>
<key>CFBundleName</key><string>Nevisa</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>NSMicrophoneUsageDescription</key><string>Transcribe speech offline on your Mac.</string>
</dict></plist>
EOF
cp assets/*-LICENSE "$app/Resources/"
cp vendor/tinyasr/LICENSE "$app/Resources/tinyasr-LICENSE"
codesign --force --sign - dist/Nevisa.app
hdiutil create -ov -volname Nevisa -srcfolder dist/Nevisa.app dist/Nevisa.dmg
