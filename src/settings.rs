use gpui_kit::*;
use std::path::PathBuf;

pub fn folder() -> Option<PathBuf> {
    directories::ProjectDirs::from("dev", "whxx", "betterfiles").map(|d| d.config_dir().to_owned())
}

actions!(
    browser,
    [
        OpenWith,
        OpenItem,
        OpenTab,
        Reveal,
        OpenTerminal,
        OpenEditor,
        ShowProperties,
        PasteInto,
        TrashItems,
        CopyItems,
        PasteItems,
        CutItems,
        NewFile,
        RenameItem,
        NewFolder,
        SelectItems,
        UndoItems,
        Address,
        Filter,
        NewTab,
        CloseTab,
        ToggleHidden,
        CopyPath,
        GoBack,
        GoForward,
        GoUp,
        Reload,
        Quit,
        ToggleTheme
    ]
);

pub fn bind(cx: &mut App) {
    let config = folder()
        .and_then(|d| std::fs::read(d.join("keys.json")).ok())
        .and_then(|bytes| {
            serde_json::from_slice::<std::collections::BTreeMap<String, String>>(&bytes).ok()
        })
        .unwrap_or_default();
    let mut bind =
        |name: &str, mac: &'static str, windows: &'static str, action: Box<dyn Action>| {
            let default = if cfg!(target_os = "macos") {
                mac
            } else {
                windows
            };
            let key = config.get(name).map_or(default, String::as_str);
            // GPUI turns shifted punctuation into the resulting character.
            let key = match key {
                "cmd-shift-." => "cmd->",
                "ctrl-shift-." => "ctrl->",
                other => other,
            };
            let predicate = name
                .starts_with("files.")
                .then(|| std::rc::Rc::new(KeyBindingContextPredicate::parse("FileList").unwrap()));
            let load =
                |s| KeyBinding::load(s, action.boxed_clone(), predicate.clone(), false, None, cx);
            if let Ok(binding) = load(key).or_else(|_| load(default)) {
                cx.bind_keys([binding]);
            }
        };
    bind("files.select_all", "cmd-a", "ctrl-a", Box::new(SelectItems));
    bind(
        "new_folder",
        "cmd-shift-n",
        "ctrl-shift-n",
        Box::new(NewFolder),
    );
    bind("files.rename", "f2", "f2", Box::new(RenameItem));
    bind(
        "files.trash",
        "cmd-backspace",
        "delete",
        Box::new(TrashItems),
    );
    bind("files.copy", "cmd-c", "ctrl-c", Box::new(CopyItems));
    bind("files.paste", "cmd-v", "ctrl-v", Box::new(PasteItems));
    bind("files.cut", "cmd-x", "ctrl-x", Box::new(CutItems));
    bind(
        "files.terminal",
        "cmd-alt-t",
        "ctrl-alt-t",
        Box::new(OpenTerminal),
    );
    bind("files.editor", "cmd-e", "ctrl-e", Box::new(OpenEditor));
    bind(
        "files.properties",
        "cmd-i",
        "alt-enter",
        Box::new(ShowProperties),
    );
    bind("files.undo", "cmd-z", "ctrl-z", Box::new(UndoItems));
    bind("files.new", "cmd-n", "ctrl-n", Box::new(NewFile));
    bind("address", "cmd-l", "ctrl-l", Box::new(Address));
    bind("filter", "cmd-f", "ctrl-f", Box::new(Filter));
    bind("new_tab", "cmd-t", "ctrl-t", Box::new(NewTab));
    bind("close_tab", "cmd-w", "ctrl-w", Box::new(CloseTab));
    bind("hidden", "cmd->", "ctrl->", Box::new(ToggleHidden));
    bind(
        "copy_path",
        "cmd-shift-c",
        "ctrl-shift-c",
        Box::new(CopyPath),
    );
    bind("back", "cmd-[", "alt-left", Box::new(GoBack));
    bind("forward", "cmd-]", "alt-right", Box::new(GoForward));
    bind("up", "cmd-up", "alt-up", Box::new(GoUp));
    bind("refresh", "cmd-r", "f5", Box::new(Reload));
    bind(
        "theme",
        "cmd-shift-l",
        "ctrl-shift-l",
        Box::new(ToggleTheme),
    );
    bind("quit", "cmd-q", "alt-f4", Box::new(Quit));
}

pub fn appearance() -> (bool, Option<bool>) {
    let config = folder()
        .and_then(|d| std::fs::read(d.join("appearance.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .unwrap_or_default();
    (
        config["hidden"].as_bool().unwrap_or(true),
        config["dark"].as_bool(),
    )
}

pub fn remember(hidden: bool, dark: bool, cx: &App) {
    // Serialize writes so fast successive toggles can't restore an older choice.
    static GENERATION: std::sync::Mutex<u64> = std::sync::Mutex::new(0);
    let Ok(mut generation) = GENERATION.lock() else {
        return;
    };
    *generation += 1;
    let id = *generation;
    drop(generation);
    cx.background_executor()
        .spawn(async move {
            let Some(dir) = folder() else { return };
            if std::fs::create_dir_all(&dir).is_err() {
                return;
            }
            let Ok(file) = tempfile::NamedTempFile::new_in(&dir) else {
                return;
            };
            if serde_json::to_writer(&file, &serde_json::json!({"hidden":hidden,"dark":dark}))
                .is_err()
            {
                return;
            }
            if let Ok(generation) = GENERATION.lock()
                && *generation == id
            {
                let _ = file.persist(dir.join("appearance.json"));
            }
        })
        .detach();
}
