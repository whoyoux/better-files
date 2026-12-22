use gpui_kit::*;
use std::{collections::BTreeMap, path::PathBuf, sync::Mutex};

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
        PreviewItem,
        CompressItems,
        ConvertItems,
        ExtractItem,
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
        SearchBelow,
        SearchContents,
        ShowInFolder,
        NewTab,
        CloseTab,
        ToggleHidden,
        ToggleGrid,
        ToggleSplit,
        SwitchPane,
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
        .and_then(|bytes| serde_json::from_slice::<BTreeMap<String, String>>(&bytes).ok())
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
    bind(
        "files.convert",
        "cmd-shift-e",
        "ctrl-shift-e",
        Box::new(ConvertItems),
    );
    bind("files.preview", "space", "space", Box::new(PreviewItem));
    bind("files.undo", "cmd-z", "ctrl-z", Box::new(UndoItems));
    bind("files.new", "cmd-n", "ctrl-n", Box::new(NewFile));
    bind("address", "cmd-l", "ctrl-l", Box::new(Address));
    bind("filter", "cmd-f", "ctrl-f", Box::new(Filter));
    bind(
        "search",
        "cmd-shift-f",
        "ctrl-shift-f",
        Box::new(SearchBelow),
    );
    bind(
        "search.contents",
        "cmd-alt-f",
        "ctrl-alt-f",
        Box::new(SearchContents),
    );
    bind("new_tab", "cmd-t", "ctrl-t", Box::new(NewTab));
    bind("close_tab", "cmd-w", "ctrl-w", Box::new(CloseTab));
    bind("hidden", "cmd->", "ctrl->", Box::new(ToggleHidden));
    bind("split", "cmd-\\", "ctrl-\\", Box::new(ToggleSplit));
    bind("files.pane", "tab", "tab", Box::new(SwitchPane));
    bind("grid", "cmd-shift-g", "ctrl-shift-g", Box::new(ToggleGrid));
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

fn load(name: &str) -> serde_json::Value {
    folder()
        .and_then(|dir| std::fs::read(dir.join(name)).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub struct Appearance {
    pub hidden: bool,
    pub grid: bool,
    pub dark: Option<bool>,
    pub widths: Option<[f32; 4]>,
    /// "en" or "pl". Follows the system without it.
    pub language: Option<String>,
}

pub fn appearance() -> Appearance {
    let config = load("appearance.json");
    Appearance {
        hidden: config["hidden"].as_bool().unwrap_or(true),
        grid: config["grid"].as_bool().unwrap_or(false),
        dark: config["dark"].as_bool(),
        widths: serde_json::from_value(config["widths"].clone()).ok(),
        language: config["language"].as_str().map(str::to_owned),
    }
}

#[derive(Default, PartialEq)]
pub struct Session {
    pub tabs: Vec<PathBuf>,
    pub active: usize,
    /// The tab in the other pane, and whether the active one is on the right.
    pub split: Option<(usize, bool)>,
}

/// What was open last time.
pub fn session() -> Session {
    let config = load("session.json");
    let tabs: Vec<PathBuf> = serde_json::from_value(config["tabs"].clone()).unwrap_or_default();
    let active = config["active"].as_u64().unwrap_or(0) as usize;
    let active = active.min(tabs.len().saturating_sub(1));
    let split: Option<(usize, bool)> =
        serde_json::from_value(config["split"].clone()).unwrap_or_default();
    Session {
        split: split.filter(|(other, _)| *other < tabs.len() && *other != active),
        tabs,
        active,
    }
}

pub fn save(name: &'static str, value: serde_json::Value, cx: &App) {
    // Serialize writes so fast successive changes can't restore an older choice.
    static LATEST: Mutex<BTreeMap<&str, u64>> = Mutex::new(BTreeMap::new());
    let Ok(mut latest) = LATEST.lock() else {
        return;
    };
    let id = latest.entry(name).or_default();
    *id += 1;
    let id = *id;
    drop(latest);
    cx.background_executor()
        .spawn(async move {
            let Some(dir) = folder() else { return };
            if std::fs::create_dir_all(&dir).is_err() {
                return;
            }
            let Ok(file) = tempfile::NamedTempFile::new_in(&dir) else {
                return;
            };
            if serde_json::to_writer(&file, &value).is_err() {
                return;
            }
            if let Ok(latest) = LATEST.lock()
                && latest.get(name) == Some(&id)
            {
                let _ = file.persist(dir.join(name));
            }
        })
        .detach();
}
