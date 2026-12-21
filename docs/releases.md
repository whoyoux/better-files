# Release guide

GitHub Actions runs the complete release on hosted runners. A version tag builds, tests, signs, notarizes and publishes the release. The developer Mac can be offline after the tag reaches GitHub.

## Publish a stable version

1. Set the same new stable version in Cargo.toml and Cargo.lock and push the reviewed changes to `main`.
2. Run **Native checks and releases** manually on `main` to rehearse the signed build. Download the `verified-release` artifact for installation tests. Manual runs never publish.
3. Tag the tested commit with a lightweight tag matching Cargo.toml, such as `v0.2.1`, and push that tag. Use a new version for each public build.
4. Check the [workflow](../.github/workflows/check.yml) and [GitHub Releases](https://github.com/whoyoux/better-files/releases). The publish job creates a draft, checks all eight uploaded files against their SHA-256 digests and marks the release as latest. If an upload fails, inspect the draft before retrying.

| Stage | What runs |
| --- | --- |
| Native checks | Windows x64 and Apple Silicon run formatting, compilation, tests and Clippy. Windows embeds the taskbar icon, verifies it loads and builds the unsigned installer. |
| Signing | A fresh macOS runner checks the source commit, imports the Developer ID certificate into a temporary Keychain, signs the app, submits it to Apple's notary service through Velopack and checks the stapled ticket and Gatekeeper assessment. |
| Update verification | The runner compares the installers with their update packages, checks each package identity, version, size and digest, then signs and verifies both channel indexes. |
| Publication | A separate job with repository write access publishes only the verified assets on a tag push. It receives no signing secrets. |

## Signing credentials

The GitHub environment `production` allows `main` and version tags matching `v*`. Pull requests and regular pushes to main run without signing credentials. The signing job requires the tagged commit to be on main. Only the signing steps receive secrets.

| Environment secret | Purpose |
| --- | --- |
| `CSC_LINK` | Base64-encoded PKCS#12 containing the Developer ID Application certificate and private key |
| `CSC_KEY_PASSWORD` | Password for the encrypted PKCS#12 |
| `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_SPECIFIC_PASSWORD` | Apple notary service authentication |
| `BF_UPDATE_SIGNING_KEY` | Better Files Ed25519 private key in PEM format, paired with `assets/update.pub` |

Keep an encrypted backup of the update key. Replacing it without a transition release prevents existing installations from authenticating updates. The app is distributed outside the Mac App Store.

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

## Client behavior

The packaged app checks the latest stable GitHub release on startup and every six hours. It authenticates the exact bytes of `releases.<channel>.json` using the corresponding detached `.sig` before parsing. The sole full package must target the running product and architecture and have a newer stable version. The download URL includes the version tag. The client checks size and SHA-256 before staging, after staging and again before restart.

The **Restart and Update** control waits for directory scans, file operations and address or name editing to finish. Velopack waits for process exit and reopens the folder paths with the active folder first. Install-on-quit, full session recovery and rollback remain future work.

## Verification for 0.2.0

A disposable macOS 0.1.0 installation downloaded the signed update from the public GitHub feed. **Restart and Update** installed 0.2.0 and reopened both tabs. The executable matched the published ZIP and Gatekeeper accepted the notarized app.

The Windows installer contained the exact package referenced by the signed update index. Installing and upgrading on a Windows desktop remain unverified.
