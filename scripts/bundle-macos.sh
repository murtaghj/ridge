#!/bin/bash
# Build target/Ridge.app: a release build in a minimal app bundle, ad-hoc
# signed. macOS only delivers notifications for apps in a bundle.
#
#   scripts/bundle-macos.sh && open target/Ridge.app
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release --locked

app=target/Ridge.app
rm -rf "$app"
licenses="$app/Contents/Resources/Licenses"
mkdir -p "$app/Contents/MacOS" "$licenses/assets/fonts"
cp LICENSE-MIT LICENSE-APACHE NOTICE "$licenses/"
cp assets/fonts/OFL.txt "$licenses/assets/fonts/"
# The icon: assets/Ridge.icon, built by scripts/make-icon.sh.
cp assets/Ridge.icns "$app/Contents/Resources/Ridge.icns"
# The same icon in its own shape, for the About panel.
cp assets/RidgeAbout.png "$app/Contents/Resources/RidgeAbout.png"
cp target/release/ridge "$app/Contents/MacOS/ridge"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>local.ridge.Ridge</string>
    <key>CFBundleName</key><string>Ridge</string>
    <key>CFBundleDisplayName</key><string>Ridge</string>
    <key>CFBundleExecutable</key><string>ridge</string>
    <key>CFBundleIconFile</key><string>Ridge</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${version}</string>
    <key>CFBundleVersion</key><string>${version}</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force -s - "$app"
echo "built $app"
