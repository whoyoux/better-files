# Release guide

GitHub Actions builds, tests, signs, notarizes, tags and publishes a production release on hosted runners. The developer Mac can be offline once the run starts.

## Publish a stable version

1. Set the same new stable version in Cargo.toml and Cargo.lock. Optionally add release notes in `docs/releases/VERSION.md`. Push the reviewed commit to `main`.
2. Select **Run workflow** in [Native checks and releases](https://github.com/whoyoux/better-files/actions/workflows/check.yml) on `main`. Enter the version without the leading `v`, for example `1.0.0`. This is a public release.
3. After the native checks and signing succeed, the workflow creates the lightweight tag on the exact built commit. It verifies all eight draft assets against their SHA-256 digests before marking the release as latest. It never moves an existing tag. If an upload fails, inspect the draft before retrying.

A push of a matching lightweight version tag also starts a production release. Choose one trigger per version. Regular pushes to main and pull requests run checks without publishing.

| Stage | What runs |
| --- | --- |
| Native checks | Windows x64 and Apple Silicon run formatting, compilation, tests and Clippy. Windows embeds the taskbar icon, verifies it loads and builds the unsigned installer. |
| Signing | A fresh macOS runner checks the source commit, imports the Developer ID certificate into a temporary Keychain, signs the app, submits it to Apple's notary service through Velopack and checks the stapled ticket and Gatekeeper assessment. |
| Update verification | The runner compares the installers with their update packages, checks each package identity, version, size and digest, then signs and verifies both channel indexes. |
| Publication | A separate job with repository write access tags the verified commit when needed and publishes the verified assets. It receives no signing secrets. |

## Signing credentials

The GitHub environment `production` allows `main` and version tags matching `v*`. Pull requests and regular pushes to main run without signing credentials. The signing job requires the release commit to be on main. Only the signing steps receive secrets.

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

## The included ffmpeg

`scripts/ffmpeg.sh` builds ffmpeg and its libraries from pinned sources, without GPL parts. CI keeps the result in its cache until the script changes, so only the first run after a change takes longer. A local package needs `target/ffmpeg/ffmpeg` from that script. The macOS package must hold no loose text files beside the programs: their signatures live in extended attributes, which an update would lose.

## Client behavior

The packaged app checks the latest stable GitHub release on startup and every six hours. It authenticates the exact bytes of `releases.<channel>.json` using the corresponding detached `.sig` before parsing. The sole full package must target the running product and architecture and have a newer stable version. The download URL includes the version tag. The client checks size and SHA-256 before staging, after staging and again before restart.

The **Restart and Update** control waits for directory scans, file operations and address or name editing to finish. Velopack waits for process exit and reopens the folder paths with the active folder first. Install-on-quit, full session recovery and rollback remain future work.

## Verification for 0.2.0

A disposable macOS 0.1.0 installation downloaded the signed update from the public GitHub feed. **Restart and Update** installed 0.2.0 and reopened both tabs. The executable matched the published ZIP and Gatekeeper accepted the notarized app.

The Windows installer contained the exact package referenced by the signed update index. Installing and upgrading on a Windows desktop remain unverified.
