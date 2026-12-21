# Release guide

## Where the release runs

Pushing a version tag starts [Native checks](../.github/workflows/check.yml). Publishing a release requires a separate step on the signing Mac. The workflow uses read-only repository access and requires no Apple credentials or update signing secrets in GitHub Actions.

| Where | Work | Output |
| --- | --- | --- |
| GitHub Actions on macOS and Windows | Build and test the tagged code, check formatting and run Clippy | Native check results |
| GitHub Actions on Windows | Build in release mode and [package with Velopack](../scripts/windows.ps1) | Unsigned x64 installer and update files |
| Signing Mac | [Build the Apple Silicon release](../scripts/macos.sh), sign with Developer ID, submit to Apple's notary service, validate the stapled ticket and check Gatekeeper acceptance | Notarized ZIP and macOS update files |
| Signing Mac | [Verify the packages and sign both update indexes](../scripts/release.py), then upload with GitHub CLI | Draft GitHub Release |

The signing Mac uses a local Developer ID identity and a Keychain profile for notarization. The separate Ed25519 key signs the update indexes. Keep all three off public runners. Distribution is through GitHub Releases and does not involve an App Store submission.

## Local build

Install Xcode, Rust stable and the .NET SDK. Use Velopack CLI 1.2.161. Set `VPK` if it is outside PATH.

```sh
dotnet tool install vpk --version 1.2.161 --tool-path target/tools
export VPK="$PWD/target/tools/vpk"
bash scripts/macos.sh
python3 scripts/release.py
```

The default build creates a Developer ID signed local preview with Hardened Runtime and no additional entitlements. It checks the bundle ID, version, signature and updater after extracting the ZIP. Set `SIGN_IDENTITY` to an exact Developer ID Application identity if multiple certificates are present. Only the release mode requires notarization. Never distribute a preview as a notarized build.

CI runs checks on both platforms and packages the unsigned Windows x64 installer on pushes to main and version tags. To check a downloaded Windows artifact together with the local Mac build, run `python3 scripts/release.py --windows path/to/windows-x64`.

## Draft a release

1. Bump Cargo.toml and Cargo.lock together. Commit, review and push a lightweight tag matching the version, such as `v0.2.0`. Wait for the tag's Native checks workflow to succeed.
2. On the Mac, check out that exact commit with a clean working tree. Authenticate GitHub CLI with release write access. Install Python 3.9+ and OpenSSL 3 or newer. Set `OPENSSL` if necessary.
3. Set `NOTARY_PROFILE` to a working notarytool profile in the macOS keychain. Check it with `xcrun notarytool history --keychain-profile "$NOTARY_PROFILE"`. The profile must belong to the team signing this app.
4. The private Ed25519 signing key defaults to `~/.config/whxx/better-files/update.pem`. Override with `UPDATE_KEY`. Restrict it to the owner, keep an encrypted offline backup and retain the same key across versions. Only the 32-byte public key in `assets/update.pub` belongs in Git. Plan an overlap release before rotation.
5. Run `python3 scripts/release.py --draft`. It builds the Mac release using Velopack's notarization flow, checks the stapled ticket and Gatekeeper assessment, downloads the matching Windows artifact, verifies both package identities and hashes, compares the Mac update to the extracted app and signs the two channel indexes. It creates a draft with both downloads and all update assets.
6. Before publishing, verify a fresh downloaded install and the installed update path on both platforms. Check restored tabs, permissions, a corrupted download and recovery after a failed launch. Check notices, product naming and release notes. Keep the draft private until checks pass. The Windows installer has no Authenticode signature and may trigger SmartScreen.

## Client behavior

The packaged app checks the latest stable GitHub release on startup and every six hours. It authenticates the exact bytes of `releases.<channel>.json` using the corresponding detached `.sig` before parsing. The sole full package must target the running product and architecture and have a newer stable version. The download URL includes the version tag. The client checks size and SHA-256 before staging, after staging and again before restart.

The **Restart and Update** control waits for directory scans, file operations and address or name editing to finish. Velopack waits for process exit and reopens the folder paths with the active folder first. Install-on-quit, full session recovery and rollback remain future work.

## Verification for 0.2.0

A disposable macOS 0.1.0 installation downloaded the signed update from the public GitHub feed. **Restart and Update** installed 0.2.0 and reopened both tabs. The executable matched the published ZIP and Gatekeeper accepted the notarized app.

The Windows installer contained the exact package referenced by the signed update index. Installing and upgrading on a Windows desktop remain unverified.
