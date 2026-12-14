#!/bin/bash
# Rebuild assets/Ridge.icns from the layered icon assets/Ridge.icon, drawn
# at every size by Apple's Icon Composer (so it has the system's glass
# edge and depth). Run it after changing the artwork; the .icns is kept in
# the repository, so building Ridge needs none of this.
#
# Needs Icon Composer (developer.apple.com/icon-composer). Pass its path
# if it isn't in /Applications:  ICON_COMPOSER=/path/to/Icon\ Composer.app
set -euo pipefail
cd "$(dirname "$0")/.."
app=${ICON_COMPOSER:-/Applications/Icon Composer.app}
tool="$app/Contents/Executables/ictool"
[ -x "$tool" ] || { echo "Icon Composer not found at $app (set ICON_COMPOSER)" >&2; exit 1; }
# The layers are pictures made from the SVGs beside them (as SVG layers,
# stroked lines pick up stray highlights).
for layer in prompt ridge; do
    sips -s format png "assets/Ridge.icon/Assets/$layer.svg" --out "assets/Ridge.icon/Assets/$layer.png" >/dev/null
done
set=$(mktemp -d)/Ridge.iconset
mkdir -p "$set"
bleed=$(dirname "$set")/icon-bleed
swiftc -O scripts/icon-bleed.swift -o "$bleed"
draw() { # size scale name
    "$tool" assets/Ridge.icon --export-image --output-file "$set/$3" --platform macOS --rendition Default \
        --width "$1" --height "$1" --scale "$2" --design-generation 26 >/dev/null
    # Out to the edges of its square: see icon-bleed.swift.
    "$bleed" "$set/$3" "$set/$3"
}
for size in 16 32 128 256 512; do
    draw $size 1 "icon_${size}x${size}.png"
    draw $size 2 "icon_${size}x${size}@2x.png"
done
iconutil -c icns "$set" -o assets/Ridge.icns
# In its own shape, for the About panel (nothing cuts an icon there).
"$tool" assets/Ridge.icon --export-image --output-file assets/RidgeAbout.png --platform macOS --rendition Default \
    --width 256 --height 256 --scale 2 --design-generation 26 >/dev/null
echo "built assets/Ridge.icns"
