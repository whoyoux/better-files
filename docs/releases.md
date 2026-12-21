# Release guide

Better Files uses GitHub Releases and Velopack 1.2.161. Windows binaries are built by GitHub Actions. Mac signing, notarization and final assembly run on the signing Mac. Keep the Developer ID private key, Apple credentials and the Ed25519 update key off public runners.

## Local build

Install Xcode, Rust stable and the .NET SDK. Use a matching Velopack CLI. Set `VPK` if it is outside PATH.

```sh
dotnet tool install vpk --version 1.2.161 --tool-path target/tools
export VPK="$PWD/target/tools/vpk"
bash scripts/macos.sh
python3 scripts/release.py
```

The default build creates a Developer ID signed local preview with Hardened Runtime and no additional entitlements. It checks the bundle ID, version, signature and updater after extracting the ZIP. Set `SIGN_IDENTITY` to an exact Developer ID Application identity if multiple certificates are present. Only the release mode requires notarization. Never distribute a preview as a notarized build.

CI runs checks on both platforms and packages the unsigned Windows x64 installer on pushes to main and version tags. To check a downloaded Windows artifact together with the local Mac build, run `python3 scripts/release.py --windows path/to/windows-x64`.

## Draft a release

1. Bump Cargo.toml and Cargo.lock together. Commit, review and push a lightweight tag matching the version, such as `v0.1.0`. Wait for the tag's Native checks workflow to succeed.
2. On the Mac, check out that exact commit with a clean working tree. Authenticate GitHub CLI with release write access. Install Python 3.9+ and OpenSSL 3 or newer. Set `OPENSSL` if necessary.
3. Set `NOTARY_PROFILE` to a working notarytool profile in the macOS keychain. Check it with `xcrun notarytool history --keychain-profile "$NOTARY_PROFILE"`. The profile must belong to the team signing this app.
4. The private Ed25519 signing key defaults to `~/.config/whxx/better-files/update.pem`. Override with `UPDATE_KEY`. Restrict it to the owner, keep an encrypted offline backup and retain the same key across versions. Only the 32-byte public key in `assets/update.pub` belongs in Git. Plan an overlap release before rotation.
5. Run `python3 scripts/release.py --draft`. It builds the Mac release using Velopack's notarization flow, checks the stapled ticket and Gatekeeper assessment, downloads the matching Windows artifact, verifies both package identities and hashes, compares the Mac update to the extracted app and signs the two channel indexes. It creates a draft with both downloads and all update assets.
6. Before publishing, verify a fresh downloaded install and the installed update path on both platforms. Check restored tabs, permissions, a corrupted download and recovery after a failed launch. Check notices, product naming and release notes. Keep the draft private until checks pass. The Windows installer has no Authenticode signature and may trigger SmartScreen.

## Client behavior

The packaged app checks the latest stable GitHub release on startup and every six hours. It authenticates the exact bytes of `releases.<channel>.json` using the corresponding detached `.sig` before parsing. The sole full package must target the running product and architecture and have a newer stable version. The download URL includes the version tag. The client checks size and SHA-256 before staging, after staging and again before restart.

The **Restart and Update** control waits for directory scans and address editing to finish. Velopack waits for process exit and reopens the folder paths with the active folder first. Install-on-quit, full session recovery and rollback remain future work. Extend the restart guard to include pending mutations before adding write operations.

## Verification so far

A disposable macOS 0.0.9 build used a loopback feed and a temporary verification key to exercise the update to 0.1.0. The installed binary matched the signed build, the new signature verified and both folder tabs reopened. The public GitHub feed, Apple notarization and a Windows installed upgrade still need a release rehearsal.
