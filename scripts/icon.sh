#!/usr/bin/env bash
set -euo pipefail
mkdir -p target/BetterFiles.iconset
sips -s format png assets/icon.svg --out target/icon.png >/dev/null
for n in 16 32 128 256 512; do
    sips -z "$n" "$n" target/icon.png --out "target/BetterFiles.iconset/icon_${n}x${n}.png" >/dev/null
    sips -z "$((n*2))" "$((n*2))" target/icon.png --out "target/BetterFiles.iconset/icon_${n}x${n}@2x.png" >/dev/null
done
iconutil -c icns target/BetterFiles.iconset -o target/BetterFiles.icns
