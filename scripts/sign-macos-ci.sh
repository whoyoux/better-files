#!/usr/bin/env bash
# Run only on an ephemeral signing runner, after compilation.
set -euo pipefail
umask 077
: "${RUNNER_TEMP:?}" "${CSC_LINK:?}" "${CSC_KEY_PASSWORD:?}" "${APPLE_ID:?}" "${APPLE_TEAM_ID:?}" "${APPLE_APP_SPECIFIC_PASSWORD:?}"
dir=$(mktemp -d "$RUNNER_TEMP/better-files.XXXXXX")
chain="$dir/signing.keychain-db"
pass=$(openssl rand -hex 32)
old_default=$(security default-keychain -d user | tr -d '"')
old_default=${old_default#"${old_default%%[![:space:]]*}"}
cleanup() {
    security default-keychain -d user -s "$old_default" || true
    security delete-keychain "$chain" >/dev/null 2>&1 || true
    rm -rf "$dir"
}
trap cleanup EXIT
printf '%s' "$CSC_LINK" | base64 -D > "$dir/developer.p12"
unset CSC_LINK
security create-keychain -p "$pass" "$chain"
security set-keychain-settings -lut 7200 "$chain"
security unlock-keychain -p "$pass" "$chain"
security import "$dir/developer.p12" -k "$chain" -P "$CSC_KEY_PASSWORD" -T /usr/bin/codesign -f pkcs12
unset CSC_KEY_PASSWORD
rm "$dir/developer.p12"
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$pass" "$chain" >/dev/null
security list-keychains -d user -s "$chain" "$old_default"
security default-keychain -d user -s "$chain"
security find-identity -v -p codesigning "$chain" | grep -q 'Developer ID Application:'
export NOTARY_PROFILE="better-files-$GITHUB_RUN_ID"
xcrun notarytool store-credentials "$NOTARY_PROFILE" --apple-id "$APPLE_ID" \
    --team-id "$APPLE_TEAM_ID" --password "$APPLE_APP_SPECIFIC_PASSWORD"
unset APPLE_ID APPLE_TEAM_ID APPLE_APP_SPECIFIC_PASSWORD
bash scripts/macos.sh --release --prebuilt
