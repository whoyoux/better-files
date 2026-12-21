<img src="assets/icon.svg" width="88" alt="">

# Better Files

A native file browser for Apple Silicon Macs and Windows x64, built with Rust and GPUI. Clarity uses gold folders, separated rows, visible extensions and full-width selection.

[Clarity Light](docs/clarity-light.png) · [Clarity Dark](docs/clarity-dark.png) · [Roadmap](PLAN.md) · [Release guide](docs/releases.md)

![Better Files with a project open in Clarity Dark](docs/clarity-dark.png)

## Developer preview

Browse local folders, open files in their default apps, filter the current directory and copy the selected path. Tabs keep independent histories, filters, sorting and scroll positions. Filesystem scans run in the background. The virtual list renders the visible rows. Appearance and hidden-file visibility persist across launches.

The browser is read-only. File transfers, rename, Trash, multi-selection, recursive search and live refresh are still planned. Refresh manually after external changes. Opening a file hands it to another application, which may change the file.

## Run from source

Install stable Rust with Xcode on macOS or the MSVC C++ build tools and Windows SDK on Windows. Run from the repository root.

```sh
cargo run --locked --release -- .
```

With no arguments Better Files starts in your home directory. Supply multiple folder paths to open them in separate tabs. Use the moon or sun in the toolbar to switch themes.

## Keyboard shortcuts

Use arrows to select, Enter or double-click to open, Backspace to go up and Escape to leave the address field or clear the filter. Click a heading to sort, then click again to reverse the order. Folders stay first.

| Action | macOS | Windows | Config key |
| --- | --- | --- | --- |
| Edit path | ⌘L | Ctrl+L | `address` |
| Filter this folder | ⌘F | Ctrl+F | `filter` |
| New tab | ⌘T | Ctrl+T | `new_tab` |
| Close tab | ⌘W | Ctrl+W | `close_tab` |
| Back / forward | ⌘[ / ⌘] | Alt+Left / Right | `back`, `forward` |
| Parent folder | ⌘↑ | Alt+Up | `up` |
| Refresh | ⌘R | F5 | `refresh` |
| Toggle hidden files | ⌘⇧. | Ctrl+Shift+. | `hidden` |
| Copy selected or current path | ⌘⇧C | Ctrl+Shift+C | `copy_path` |
| Toggle theme | ⌘⇧L | Ctrl+Shift+L | `theme` |
| Quit | ⌘Q | Alt+F4 | `quit` |

Create `keys.json` in the settings folder and restart to apply overrides. Use GPUI key names. For example, this maps Refresh to F6 and Back to Alt+Left.

```json
{ "refresh": "f6", "back": "alt-left" }
```

- macOS uses `~/Library/Application Support/dev.whxx.betterfiles/`.
- Windows uses `%APPDATA%\whxx\betterfiles\config\`.

## Development

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

See the [initial scan measurements](docs/performance.md). Distribution targets [GitHub Releases](https://github.com/whoyoux/better-files/releases). CI artifacts are development builds. Windows installers are unsigned.

[MIT](LICENSE) · [Lucide notices](assets/LICENSE-LUCIDE) · Application and package ID `dev.whxx.betterfiles`
