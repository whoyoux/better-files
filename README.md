<img src="assets/icon.svg" width="88" alt="">

# Better Files

A native file browser for Apple Silicon Macs, built with Rust and GPUI. Clarity uses gold folders, separated rows, visible extensions and full-width selection.

[Download Better Files](https://github.com/whoyoux/better-files/releases/latest) · [Keyboard shortcuts](#keyboard-shortcuts) · [Roadmap](PLAN.md) · [Release guide](docs/releases.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/better-files-dark.png">
  <img src="docs/better-files-light.png" alt="Better Files on macOS with three tabs and the context menu open on the assets folder.">
</picture>

View full size in [Clarity Light](docs/better-files-light.png) or [Clarity Dark](docs/better-files-dark.png).

## Working with files

Browse local folders, search below them by name, preview images, code, text, PDF pages and app icons with Space, open files in their default apps, launch apps, filter the current directory and copy the selected path. Tabs keep independent histories, filters, sorting and scroll positions. Show two tabs side by side and drag files between them. Pictures, videos and PDFs show small thumbnails, or switch to a grid to see them larger. Scrollbars stay visible whenever a list is longer than the window. Filesystem scans run in the background. The virtual list renders the visible rows. Drag a column edge or the sidebar edge to resize it. Open tabs, widths, appearance and hidden-file visibility persist across launches.

Click the arrow next to a sidebar location to browse its subfolders there. Drop files on any of them. To keep a folder among the favorites, drag it to **Add to Favorites** below them, or use its context menu. Drag favorites to reorder them.

Connected drives, disk images and network shares appear below **Locations**, with a button to eject them.

Press ⌘P and type a part of a name to go to a recent or favorite folder. Enter opens it, and ⌘Enter opens it in a new tab.

Apps, and links to them, show their own icons and launch when opened, not browsed like folders. To look inside one, right-click it and choose **Show Package Contents**.

Right-click an item to open it, choose an application, open it in your editor or terminal, see its properties, reveal it in Finder, copy, cut, rename or move it to the system Trash. Right-click empty space to create a folder or file, paste, or refresh. Command-click toggles items. Shift-click or Shift+Arrow selects a range.

- Drag from empty space or the blank part of a row to select a range. Hold Command to add to the selection. Move to the top or bottom edge to scroll. Escape cancels the gesture.
- Drag a name or icon onto a folder, tab, sidebar location or breadcrumb to move. Hold Option to copy. A label by the pointer names the destination and says whether the drop moves or copies. Only the receiving folder is outlined, and the status bar confirms where the items went. Escape cancels. Incoming files from other apps are copied. You can also drag files out of the window.
- Cut applies within Better Files while the clipboard remains unchanged. Press Escape to cancel a cut.
- To search below the open folder, press the tree button next to the filter or use the shortcut, then type part of a name. Results appear as they are found, up to 10,000, with their location beside the name. Everything in the list works on results too, plus Show in Folder. Links are not followed. Searching from above leaves out your Library folder, apps and media libraries, because reading them triggers permission requests. Open such a folder to search inside it.
- If a name is taken, choose Keep Both, Replace or Skip. Replace moves the existing item to the system Trash. Folders are replaced whole, not merged. A same-folder copy gets a new name.
- Moving to another volume copies the item, checks the copy, then removes the original. The status bar shows progress for anything that has to be copied. Cancel stops it, even partway through a large file. Completed items remain in place.
- Rename with several items selected replaces text in all their names or numbers them in the order shown. A list shows every new name before anything changes, and Undo brings all of them back. Extensions stay.
- Calculate Folder Sizes, in the menu of an empty area, measures the folders in the list and puts the largest items first. Opening another folder stops it. A “≥” marks folders with parts that could not be read.
- Compress to ZIP packs the selection beside it, without `.DS_Store` files. Extract Here unpacks a ZIP into its folder, and into a new folder if it holds several items. Files from a downloaded archive keep the system's download mark. Archives with a password are not supported.
- Convert… turns photos into JPG, WebP or PNG, and videos into MP4 (H.264 or H.265), WebM, GIF or sound alone, with a chosen resolution, quality, frame rate and folder. The window shows progress and sizes before and after. Minimize it and the progress moves to the status bar while you keep working. Originals stay. Photos are read by the system, so HEIC and camera raw files work wherever the system opens them. Videos use the graphics hardware through the included ffmpeg.
- Undo puts moved, renamed and deleted items back, and sends copies and new items to the system Trash. It covers the last 50 actions since launch and never replaces a newer file. Items that Replace moved to the Trash stay there.
- Inside a Git repository, changed files get a letter: M modified, A added, U untracked, R renamed, ! conflict. A dot marks folders with changes inside, and the status bar names the branch. This needs Git installed. Programs configured by the repository itself are never run.
- Open folders refresh by themselves when another app changes them. Refresh manually if a network drive does not report changes.

## Run from source

Install stable Rust and Xcode. Run from the repository root.

```sh
cargo run --locked --release -- .
```

With no arguments Better Files starts in your home directory. Supply multiple folder paths to open them in separate tabs. Use the moon or sun in the toolbar to switch themes.

## Keyboard shortcuts

Type the start of a name to jump to it. Use arrows, Home and End to select, Enter or double-click to open, Backspace to go up and Escape to leave the address field or clear the filter. Click a heading to sort, then click again to reverse the order. Folders stay first.

| Action | Shortcut | Config key |
| --- | --- | --- |
| New folder | ⌘⇧N | `new_folder` |
| New file | ⌘N | `files.new` |
| Rename | F2 | `files.rename` |
| Move to Trash | ⌘⌫ | `files.trash` |
| Select all visible items | ⌘A | `files.select_all` |
| Copy / cut / paste | ⌘C / ⌘X / ⌘V | `files.copy`, `files.cut`, `files.paste` |
| Undo a move, rename, copy or new item | ⌘Z | `files.undo` |
| Open in terminal | ⌘⌥T | `files.terminal` |
| Open in editor | ⌘E | `files.editor` |
| List or grid | ⌘⇧G | `grid` |
| Two panes | ⌘\\ | `split` |
| Other pane | Tab | `files.pane` |
| Convert photos and videos | ⌘⇧E | `files.convert` |
| Preview | Space | `files.preview` |
| Properties | ⌘I | `files.properties` |
| Edit path | ⌘L | `address` |
| Go to a recent or favorite folder | ⌘P | `jump` |
| Filter this folder | ⌘F | `filter` |
| Search subfolders | ⌘⇧F | `search` |
| Search in files | ⌥⌘F | `search.contents` |
| New tab | ⌘T | `new_tab` |
| Close tab | ⌘W | `close_tab` |
| Reopen closed tab | ⌘⇧T | `reopen_tab` |
| Back / forward | ⌘[ / ⌘] | `back`, `forward` |
| Parent folder | ⌘↑ | `up` |
| Refresh | ⌘R | `refresh` |
| Toggle hidden files | ⌘⇧. | `hidden` |
| Copy selected or current path | ⌘⇧C | `copy_path` |
| Toggle theme | ⌘⇧L | `theme` |
| Quit | ⌘Q | `quit` |

The interface is in English, or in Polish on a Polish system. To choose one yourself, close the app, add `"language": "en"` or `"language": "pl"` to `appearance.json` in the settings folder and start it again.

Create `keys.json` in the settings folder and restart to apply overrides. Use GPUI key names. For example, this maps Refresh to F6 and Back to Alt+Left.

```json
{ "refresh": "f6", "back": "alt-left" }
```

Open in Terminal starts Terminal. Open in Editor uses the first installed of Visual Studio Code, Cursor, Zed and Sublime Text. To choose others, create `tools.json` in the same folder with app names.

```json
{ "terminal": "Ghostty", "editor": "Zed" }
```

The settings folder is `~/Library/Application Support/dev.whxx.betterfiles/`.

## Development

Converting videos needs ffmpeg. `bash scripts/ffmpeg.sh` builds the included one into `target/ffmpeg`. Debug builds also use the one from Homebrew.

```sh
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```

See the [initial scan measurements](docs/performance.md). The [production workflow](docs/releases.md) creates the version tag and publishes the verified downloads on GitHub Releases.

[MIT](LICENSE) · [Lucide notices](assets/LICENSE-LUCIDE) · [ffmpeg licenses](assets/LICENSE-FFMPEG.txt) · Application and package ID `dev.whxx.betterfiles`
