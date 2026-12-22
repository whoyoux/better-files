#!/usr/bin/env bash
# Build a signed local preview by default. Distribution also requires notarization.
set -euo pipefail
[[ "$(uname -sm)" == "Darwin arm64" ]]
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
vpk=${VPK:-vpk}
args=(--noInst)
if [[ ${1:-} == --release ]]; then
    : "${NOTARY_PROFILE:?Set NOTARY_PROFILE to an existing notarytool profile}"
    args+=(--notaryProfile "$NOTARY_PROFILE")
fi
if [[ ${2:-} != --prebuilt ]]; then
    cargo build --locked --release
    bash scripts/icon.sh
fi
stage=$(mktemp -d "$PWD/target/mac.XXXXXX")
mkdir "$stage/bin"
cp target/release/better-files target/ffmpeg/ffmpeg "$stage/bin/"
"$vpk" --skip-updates pack --packId dev.whxx.betterfiles --packTitle 'Better Files' --packAuthors whoyoux \
    --packVersion "$version" --packDir "$stage/bin" --mainExe better-files --bundleId dev.whxx.betterfiles \
    --channel osx-arm64 --delta None --icon target/BetterFiles.icns --outputDir "$stage/out" \
    --signAppIdentity "${SIGN_IDENTITY:-Developer ID Application}" --signEntitlements scripts/BetterFiles.entitlements "${args[@]}"
ditto -x -k "$stage/out/dev.whxx.betterfiles-osx-arm64-Portable.zip" "$stage/check"
app="$stage/check/Better Files.app"
test "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist")" = dev.whxx.betterfiles
test "$(plutil -extract CFBundleVersion raw "$app/Contents/Info.plist")" = "$version"
codesign --verify --strict --deep -R='anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists' "$app"
codesign --verify --strict "$app/Contents/MacOS/UpdateMac"
for signed in "$app" "$app/Contents/MacOS/ffmpeg"; do
    codesign --verify --strict -R='anchor apple generic and certificate leaf[field.1.2.840.113635.100.6.1.13] exists' "$signed"
    codesign -dv --verbose=4 "$signed" 2>&1 | grep 'flags=.*runtime'
done
"$app/Contents/MacOS/ffmpeg" -loglevel error -f lavfi -i color=duration=0.2 -c:v h264_videotoolbox -allow_sw 1 -f null -
if [[ ${1:-} == --release ]]; then
    xcrun stapler validate "$app"
    spctl --assess --type execute "$app"
fi
mkdir -p dist
rm -rf "dist/Better Files.app"
ditto "$app" "dist/Better Files.app"
cp "$stage/out/dev.whxx.betterfiles-osx-arm64-Portable.zip" "dist/Better-Files-$version-arm64.zip"
cp "$stage/out/"*full.nupkg "$stage/out/releases.osx-arm64.json" dist/
codesign --verify --strict --deep "dist/Better Files.app"
