# Better Files · Product and engineering plan

21 December 2026 · MIT · [whoyoux/better-files](https://github.com/whoyoux/better-files)

This document defines the target behavior and release criteria. See the README for current capabilities.

## 1. Product and scope

A macOS developer should be able to open a project, distinguish folders from files, find a dotfile, copy its full path and jump into a terminal without changing tools. On Windows the same commands should feel familiar to someone who uses Explorer every day.

Use Rust and GPUI on both platforms. Develop and profile primarily on the linked MacBook Air. Keep a working Windows build from the first vertical slice. Distribute through GitHub Releases. No App Store, Linux build, account, file index service or telemetry in the initial release.

English is the source language for code, issues, docs, commits, release notes and UI. Keep user-facing strings in one catalog, including plurals and errors. Use the OS locale for dates and quantities. A Polish catalog can follow once the commands settle.

### Decisions

- Build for Apple Silicon macOS and Windows x64. Keep native Command shortcuts on Mac, Control on Windows and allow user overrides. Use Explorer selection and activation semantics.
- Use `dev.whxx.betterfiles` for both the application identifier and Velopack package ID. Keep update keys separate from other apps.
- Use original artwork and keep third-party notices. The [SwiftUI browser](https://github.com/opencoredev/better-files) and [Android app](https://github.com/aipdv/better-files) with similar names are unrelated. Review potential confusion and trademarks before binary distribution.
- Ship one Clarity details pane with Light and Dark palettes. No Git integration or split panes in v1.

## 2. Daily use

Use gold folders, visible extensions and dotfiles, folders first, 36 px rows, blue full-width selection and thin horizontal rules.

```text
Window controls    [orbit] [Downloads] [+]                   Hidden files
Back Forward Up    Home › Projects › orbit                    Filter here
─────────────────────────────────────────────────────────────────────────
Favorites          Name ↑                         Modified     Type   Size
  Downloads        assets                         …            Folder    —
  Projects         crates                         …            Folder    —
Folder tree        ──────────────────────────────────────────────────────
  ▾ orbit          Cargo.lock                     …            Lock   86 KB
    ▸ crates       Cargo.toml                     …            Config  3 KB
Locations          README.md                      …            MD      9 KB
─────────────────────────────────────────────────────────────────────────
12 items • 1 selected • 3 KB                               186 GB free
```

Use semantic colors for surface, sidebar, text, muted text, rule, selection, focus and error. Clarity starts at #FFFFFF, #F6F8FB, #192334, #566579, #E4E9F0 and #165BBD. In dark mode use #191E26, #141922, #F0F4FC, #AAB8CA, #2E3846 and #8ABAFF. Use system UI text at 13–14 px, tabular digits for sizes and dates, and a visible focus ring separate from selection. Pair status colors with symbols or text. Check keyboard navigation, contrast, screen scaling and VoiceOver/Narrator exposure early.

### Interaction contract

- One click selects a row across its full width. Double-click or Enter opens a folder or sends a file to its default app. F2 starts inline rename with the stem selected. Preserve full dotfile names. Escape cancels. A secondary click on a selected row preserves the multi-selection.
- Shift extends from the selection anchor. Command on Mac or Control on Windows toggles individual items. Arrow keys move focus. Typing jumps to a name. Back and Forward restore scroll, focus and selection for that tab. Up selects the directory just left.
- Click a breadcrumb to navigate. Click empty address space or press Cmd/Ctrl+L for an editable path with paste, home expansion and completion. Escape returns to breadcrumbs. Cmd/Ctrl+F filters loaded entries locally. Label recursive search separately when added.
- Cmd/Ctrl+T, W and N open a tab, close it and open a window. Cmd/Ctrl+C, X and V copy, mark for move and paste. Cmd/Ctrl+Shift+C copies paths. Cmd/Ctrl+Shift+N creates a folder. On macOS also accept Cmd+Shift+. for hidden items and Cmd+Delete for Trash. Windows Delete uses Recycle Bin. Offer Alt+Up and Alt+Left/Right, plus native Mac equivalents. Never bind plain Backspace to deletion.
- Right-click actions share command handlers with shortcuts. Include Open With, Open in Terminal, Open in Editor, Copy Path, Reveal in Finder/Explorer and Properties. Pass paths as OS strings or process arguments. Never interpolate filenames into shell commands.
- Show a resizable favorites and lazy folder tree sidebar, volumes, removable drives and pinned projects. Details columns resize, reorder and sort naturally with folders first. Do not calculate recursive folder sizes on entry. Remember columns, density, hidden items, appearance and open tabs. Make session restore optional. Do not restore pending cut operations on restart.
- Permission denied, disconnected drive, loading, truly empty and filtered-to-zero each have distinct states. Keep Back available. Request access as needed and explain failures in context. Avoid requiring Full Disk Access on first launch.

## 3. Architecture

One Cargo workspace, one desktop process and packaging scripts. Start with modules, then split along the following boundaries as they grow. Keep the view and platform code out of the file model. Add a new crate only when it has a distinct dependency boundary.

| Location | Responsibility |
| --- | --- |
| `crates/app` | Bootstrap, GPUI event loop, native menus, window lifecycle, command routing, session and preferences, update shutdown policy |
| `crates/ui` | GPUI views, tabs, breadcrumbs, tree, virtual list, dialogs, progress, keyboard contexts, theme tokens and localization |
| `crates/core` | Navigation history, selection model, sorting/filtering, command availability, operation plans, progress and structured errors. No GPUI dependencies |
| `crates/fs` | Bounded scan workers, metadata queue, watch reconciliation, directory snapshots, transfer jobs and cancellation |
| `crates/platform` | macOS and Windows adapters for native file operations, clipboard formats, file identity, icons, app launching, volumes and system appearance |
| `crates/update` | Release discovery, verification, staging, Velopack adapter, restart and recovery |
| `scripts/`, `.github/workflows/` | Reproducible local packaging commands, signing, release assembly and CI |
| `assets/`, `locales/`, `docs/` | Original icons, English catalog, decisions, performance results, release runbook and third-party notices |

The app wires concrete services into commands. UI emits intents and renders state. Core defines the values used by filesystem workers and platform adapters. The updater has no access to the file operation queue beyond a readiness signal. Keep user settings in a small versioned file with atomic replacement and a last-known-good copy. Avoid a database for initial browsing.

**State ownership** • An application owns shared services and the transfer queue. Each window owns tabs. A tab starts with one pane. Each pane owns an independent path, navigation history, sort, filter, selection anchor, scroll position and load generation. This leaves room for Split without rewriting navigation. Tabs on the same path can share immutable directory snapshots.

**Opening a folder**

1. Increment the pane generation, cancel superseded work and render the new breadcrumb immediately. If cached, show the snapshot as refreshing.
2. Enumerate names and basic types on bounded workers. Return batches tagged with pane and generation. Give visible rows priority for metadata. Avoid recursive traversal, thumbnail decoding and Git commands on this path.
3. Sort snapshots off the UI thread. Render a first batch, then merge at bounded intervals and preserve the visible anchor by entry identity. Discard old generations even if a blocked OS call finishes later. Freeze row reordering during a pointer gesture or rename.
4. Use a GPUI uniform-height virtual list. Build elements only for the visible range plus overscan. Limit the icon cache by bytes. Prefer generic type icons until native icons arrive. Avoid repeated whole-list copies.
5. Coalesce watcher events, reconcile changes and rescan on overflow. Keep selection stable across renames when possible. Stop unused watches and bound inactive snapshots. Isolate slow removable and network volumes so local navigation stays usable.

**Correctness** • Preserve native PathBuf and OsString values throughout. Use display strings only for presentation. Distinguish hard links by directory entry. Never use row offsets as durable selection IDs. Do not assume case sensitivity from OS alone. Handle case-only rename, Unicode, dangling symlinks, Windows reparse points, macOS app bundles, long paths and cloud placeholders. Avoid reading file contents just to populate the table.

**Adding a feature** • A new command such as Copy Relative Path needs an intent, an availability rule, one handler and bindings to menus and keys. A new column such as Git status needs a cancellable data provider and a renderer. Batch Git requests per repository, cap the work and make it optional. Neither extension should touch the directory enumeration loop.

## 4. File operations and safety

A job progresses through planning, conflict resolution, execution and verification. Each item reports success, skipped, canceled or failed. The window can close without silently killing a transfer. Keep progress accessible across windows. Ask before quitting while a job is active.

- Prefer native operations where they preserve OS metadata, permissions, extended attributes and system Trash behavior. Prototype macOS FileManager and Windows IFileOperation on appropriate worker threads. Confirm destination behavior on APFS, NTFS and removable storage.
- Inspect conflicts before replacing files. Offer Keep Both, Skip, Replace and Cancel with explicit batch scope. Default to keeping existing data. Recheck the destination at commit time. Never merge directories destructively without explaining the behavior.
- For a same-volume move prefer a native rename with appropriate collision handling. For a cross-volume move copy into a unique staging location on the destination, confirm successful completion and integrity, then commit before removing the source. If source data changed or verification failed, keep the source. If removal fails, show both paths and explain the duplicate.
- Reject moving a directory into itself or a descendant. Treat links as links unless the user explicitly follows them. Avoid cycles. On cancellation remove only owned staging files and retain completed items with a summary.
- Trash or Recycle Bin is the default. If unavailable, keep the original and explain why. Defer permanent deletion and any broad undo promise. Never replay a destructive operation automatically after a crash.
- Start with intra-app and native clipboard interoperability. Specify drag-and-drop copy/move modifiers and a visible destination before enabling external drops.

## 5. Packaging, signing and automatic updates

**Reference** • [Better Code Rust at cbc86c5](https://github.com/whoyoux/better-code-rust/tree/cbc86c544b63e2ce02ffae761998766b5bdffaa6) uses gpui-kit 0.13.0 and Velopack 1.2.161 in its lockfile. Start with those versions for a compatibility spike and review them before pinning. Keep the Velopack CLI and Rust library aligned. Compare [window and theme startup](https://github.com/whoyoux/better-code-rust/blob/cbc86c544b63e2ce02ffae761998766b5bdffaa6/crates/bc-ui/src/lib.rs), [release workflow](https://github.com/whoyoux/better-code-rust/blob/cbc86c544b63e2ce02ffae761998766b5bdffaa6/.github/workflows/release.yml), [manifest verification](https://github.com/whoyoux/better-code-rust/blob/cbc86c544b63e2ce02ffae761998766b5bdffaa6/crates/bc-update/src/lib.rs) and [recovery](https://github.com/whoyoux/better-code-rust/blob/cbc86c544b63e2ce02ffae761998766b5bdffaa6/crates/bc-platform/src/updates/recovery.rs). Use independent product IDs, keys, caches and release feeds.

### Release path

1. On the MacBook check architecture, Rust, Xcode tools, valid Developer ID Application identity with private key and access to Apple notarization. Confirm a signing route for CI. An Apple developer account alone does not establish that the signing identity is installed. Never commit credentials or request keys in an issue.
2. Run ordinary pull request builds without signing credentials. Protect release tags and environments. Pin CI actions, build with a lockfile, isolate the signing job from untrusted source and give release write access only to the publisher. Use GitHub-hosted runners for public PRs. Keep the personal Mac off the public runner pool.
3. For each release tag, validate the semantic version and build macOS and Windows concurrently from the same commit. Package with Velopack. Assemble the GitHub release on the signing Mac. Produce a draft with all required artifacts. Any signing, packaging or smoke failure prevents stable publication.
4. **macOS** • Use the local macOS keychain and a dedicated notarization profile. Sign embedded code and updater helpers before the main app with Developer ID Application, hardened runtime, timestamp and minimal entitlements. Submit via notarytool, require Accepted, staple to the app and rebuild the final ZIP. Verify the extracted app and the actual update payload with codesign, stapler and Gatekeeper. Test first launch from a downloaded archive. Distribute the signed app ZIP for a writable Applications location. No unsigned public Mac fallback.
5. **Windows** • Ship a per-user Velopack Setup.exe and update packages. No Authenticode signing. Explain possible SmartScreen warnings or policy blocks in release notes. Do not instruct users to disable system protections. Test setup, shortcut, update, uninstall and reinstall with a standard account.
6. Generate channels from final packages. Publish the full update packages, channel indexes and detached signatures. Use the channel index as the manifest. Include product ID, version, OS, CPU, filename, size and SHA-256 digest for each package. Sign the manifest using an established Ed25519 library and a release-only key. Ship trusted public keys in the app and plan rotation with an overlap period.
7. Test a real installed version N to N+1 on both platforms before making the first release stable. Use private fixtures or prerelease assets with an isolated test feed. Verify artifact downloads against the manifest and publish both platforms together. Show the two human downloads first in English release notes. Never mark a prerelease as latest stable.

### Client behavior

Check after the first window becomes interactive, then roughly every six hours with jitter and backoff. Include Check for Updates, an automatic download preference and a stable channel. Do not send folder names or usage data. Use the GitHub Releases API with timeouts and conditional requests. Rate limits or offline mode must leave local browsing unaffected.

Verify the detached signature before trusting the manifest. Validate product, channel, platform, architecture, expected tag and a strictly newer version. Verify index and package lengths and hashes before handing them to the installer. Validate expected Mac signing identity. Reject missing, mismatched and replayed payloads. An unsigned Windows installer still needs authenticated in-app updates. This does not establish trust in the first Windows download.

Stage the update in the background. Offer **Restart and Update** and **Install on Quit**. Do not interrupt a copy, move, rename, conflict prompt or unsaved session. On a safe full exit, flush window state and let the updater replace the app. A restart restores tabs. Closing the last Mac window alone may leave the process running. If the app location is protected, explain the required permission or move and preserve the working version.

Keep a previously verified package and a backup of compatible preferences. Mark a trial healthy only after the first window opens and core services respond. Rehearse offline recovery after repeated failed launches using an independent helper. Restrict recovery to the recorded last good build and suppress retry of the failing version. Never roll back user files. Document manual recovery for systems that block the helper.

Sources for implementation include [Apple Developer ID](https://developer.apple.com/help/glossary/developer-id-certificate/), [Apple notarization workflow](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow), [Velopack Rust](https://docs.velopack.io/getting-started/rust), [macOS packaging](https://docs.velopack.io/packaging/operating-systems/macos), [Windows packaging](https://docs.velopack.io/packaging/operating-systems/windows), [SmartScreen](https://learn.microsoft.com/windows/apps/package-and-deploy/smartscreen-reputation), [GitHub Releases](https://docs.github.com/en/rest/releases/releases?apiVersion=latest) and [Actions secrets](https://docs.github.com/en/actions/concepts/security/secrets).

## 6. Performance and test budget

These are proposed targets. Establish baselines on the linked MacBook and Windows machine using release builds. Record hardware, OS, filesystem, scale, cache state, sample count and p50/p95. Keep cold and warm runs separate. Report the first visible batch and the time until sorting and metadata settle separately.

| Scenario | Initial target |
| --- | --- |
| Warm launch to first interactive window on local SSD | p95 under 500 ms over 30 launches |
| Warm local folder with 10,000 entries, first usable rows | p95 under 100 ms over 50 navigations |
| Warm local folder with 100,000 entries, first usable rows | p95 under 250 ms, measure full scan separately |
| Arrow keys, selection, filter and scroll at 60 Hz | p95 frame time at most 16.7 ms, investigate stalls above 50 ms |
| Repeated Back and Forward across large folders | Bounded cache, no steady memory or watcher growth after 100 cycles |
| Unavailable share or unplugged drive | A local tab remains interactive and never receives stale results |

Use a disposable generated fixture with real directories and files. Include hidden files, Unicode, duplicate stems, links, an unreadable directory and a deep tree. Run a short GPUI interaction suite against real filesystem services. Use native installed-app checks for OS-specific behavior. Avoid a test per widget, screenshot snapshots for every theme and coverage quotas.

| Scenario | Observable success |
| --- | --- |
| Browse and switch rapidly | Keyboard, double-click, breadcrumbs, filtering, history and tab state agree despite late scan results |
| Manipulate files | Rename, copy, move, conflict choices and Trash produce the expected real directory contents |
| Interrupt a transfer | Cancel, permission failure or disappearing volume leaves originals intact and never silently overwrites a destination |
| External changes | A terminal rename or delete refreshes the correct pane while preserving unaffected selection |
| Install and update | N to N+1 restores tabs, waits for an active job, rejects a corrupt package and recovers from a bad launch |

On PRs run formatting, compilation, linting and a small set of behavior tests. At release time run installed-app checks and the performance fixture. Add focused unit tests only for costly failure modes such as destination collision, source deletion or accepting an invalid update. Prefer one regression case per real incident.

## 7. Delivery sequence

| Order | Work | Exit criterion |
| --- | --- | --- |
| 0 · Decisions | Better Files, Clarity, Apple Silicon and Windows x64, MIT | Confirmed |
| 1 · Platform proof | Create the approved public repo, Cargo workspace, GPUI window, theme switching and both native builds. Verify signing on Mac and package two tiny versions | Signed and notarized Mac build plus unsigned Windows installer, update rehearsal on both |
| 2 · Read-only explorer | Directory enumeration, virtual rows, breadcrumbs, tree, favorites, hidden files, tabs, filter, sort, keyboard and native open | Browse a real project on Mac and Windows and record large-folder baselines |
| 3 · Safe editing | Create, rename, clipboard, transfers, Trash, conflict handling and progress | Disposable operation scenarios pass on both systems, including cancellation |
| 4 · Developer workflow | Terminal, editor, copy paths, session restore, watcher refresh, launch from shell, preferences, accessibility pass | A developer can use the app for a full project session with mouse or keyboard |
| 5 · Release candidate | End-to-end install, signing, update, rollback, performance and release notes | Tag publishes only after both artifacts and recovery checks pass |
| 6 · After feedback | Subfolder search shipped in 1.2.0. The rest is listed under Next features. Linux evaluation later | Prioritize measured demand without slowing default browsing |

### Next features

One commit per feature, in this order. None of them may slow down opening a folder.

1. Preview with Space for images, text, code and PDF
2. Thumbnails in the list, then a grid view
3. Undo for deleted items, restoring them from the Trash or Recycle Bin
4. Git status beside files, read in the background and only inside repositories
5. Compress to ZIP and extract
6. Search in file contents
7. Split view with two independent panes
8. Polish interface, once the wording settles

Keep a single details view in v1. Keep density, default keyboard mappings and visibility of hidden items configurable so they do not block the first prototype.

Technical references for the UI are [GPUI Kit architecture](https://github.com/longbridge/gpui-kit/blob/main/website/docs/faq.md) and [GPUI UniformList](https://docs.rs/gpui/latest/gpui/struct.UniformList.html). Confirm APIs against the pinned backend before coding.

