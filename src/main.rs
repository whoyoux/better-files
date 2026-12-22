#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
#[macro_use]
mod lang;
mod archive;
mod bin;
mod clipboard;
mod commands;
mod convert;
mod converter;
mod dragging;
#[cfg(windows)]
mod drives;
mod files;
mod git;
mod icons;
mod info;
mod jobs;
mod marquee;
mod panes;
mod picture;
mod preview;
mod properties;
mod rename;
mod search;
mod settings;
mod system;
mod thumbs;
mod transfer;
mod tree;
use commands::NameAction;
mod update;
mod view;
mod watch;
mod widths;

use files::Tab;
use gpui_kit::{
    component::{
        Theme, ThemeMode,
        input::{InputEvent, InputState},
    },
    *,
};
use settings::*;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

struct Page {
    tab: Tab,
    scroll: UniformListScrollHandle,
    cancel: Arc<AtomicBool>,
    git: Option<git::Repo>,
    /// The folder whose status is being read, and whether to read again after.
    git_reading: Option<PathBuf>,
    git_again: bool,
}
impl Page {
    fn new(path: PathBuf) -> Self {
        Self {
            tab: Tab::new(path),
            scroll: UniformListScrollHandle::new(),
            cancel: Arc::default(),
            git: None,
            git_reading: None,
            git_again: false,
        }
    }
}
impl Drop for Page {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
struct Browser {
    home: PathBuf,
    tabs: Vec<Page>,
    active: usize,
    previous: Option<usize>,
    split: Option<panes::Split>,
    serial: u64,
    hidden: bool,
    /// Pictures in a grid instead of rows with details.
    grid: bool,
    cells: marquee::Cells,
    focus: FocusHandle,
    marquee: Option<marquee::Marquee>,
    drag: Option<dragging::Drag>,
    landing: Option<PathBuf>,
    sidebar: ScrollHandle,
    address: Entity<InputState>,
    filter: Entity<InputState>,
    editing: bool,
    typed: (String, std::time::Instant),
    name: Entity<InputState>,
    naming: Option<NameAction>,
    message: Option<String>,
    cut: Option<(u64, std::collections::BTreeSet<PathBuf>)>,
    transfer: Option<Arc<transfer::Control>>,
    watcher: Option<watch::Watcher>,
    info: Option<info::Info>,
    preview: Option<preview::Preview>,
    thumbs: std::cell::RefCell<thumbs::Thumbs>,
    tree: tree::Tree,
    widths: widths::Widths,
    /// Widths as drawn in the current window.
    fitted: widths::Widths,
    name_width: f32,
    resize: Option<widths::Resize>,
    /// As last saved.
    session: settings::Session,
    undo: Vec<jobs::Undo>,
    /// The status message that Undo belongs to.
    undo_offer: Option<String>,
    busy: bool,
    converter: converter::Converter,
    favorites: Vec<(String, PathBuf)>,
    locations: Vec<(String, PathBuf)>,
    #[cfg(windows)]
    scanning_drives: bool,
    update: Option<update::Ready>,
    /// Percentage of an update being downloaded.
    updating: Arc<std::sync::atomic::AtomicU32>,
    restarting: bool,
}

impl Browser {
    fn new(session: settings::Session, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut paths = session.tabs;
        let path = paths.remove(0);
        let home = std::env::home_dir().unwrap_or_else(|| path.clone());
        let mut favorites = vec![("Home".into(), home.clone())];
        if let Some(dirs) = directories::UserDirs::new() {
            for (name, dir) in [
                ("Desktop", dirs.desktop_dir()),
                ("Downloads", dirs.download_dir()),
                ("Documents", dirs.document_dir()),
                ("Pictures", dirs.picture_dir()),
            ] {
                if let Some(dir) = dir {
                    favorites.push((name.into(), dir.to_owned()));
                }
            }
        }
        #[cfg(target_os = "macos")]
        let locations = vec![
            ("Applications".into(), "/Applications".into()),
            ("Volumes".into(), "/Volumes".into()),
            ("Macintosh HD".into(), "/".into()),
        ];
        #[cfg(not(target_os = "macos"))]
        let locations = Vec::new();
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Go to folder")));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(tr!("Filter files")));
        let name = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&name, window, |this, _, event, w, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_name(w, cx);
            }
        })
        .detach();
        let weak = cx.weak_entity();
        window.on_window_should_close(cx, move |w, cx| {
            weak.update(cx, |this, cx| this.may_quit(w, cx))
                .unwrap_or(true)
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.subscribe_in(
            &address,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    let value = input.read(cx).value();
                    let path = if value == "~" {
                        this.home.clone()
                    } else if let Some(rest) = value.strip_prefix("~/") {
                        this.home.join(rest)
                    } else {
                        this.tab().path.join(value.as_str())
                    };
                    this.navigate(path, window, cx);
                }
                InputEvent::Blur => {
                    this.editing = false;
                    cx.notify();
                }
                _ => {}
            },
        )
        .detach();
        cx.subscribe_in(
            &filter,
            window,
            |this, input, event, window, cx| match event {
                InputEvent::Change => {
                    this.set_filter(input.read(cx).value().to_string(), cx);
                }
                InputEvent::PressEnter { .. } => {
                    this.focus.focus(window, cx);
                    this.step("down", false, cx);
                }
                _ => {}
            },
        )
        .detach();
        let saved = settings::appearance();
        if let Some(dark) = saved.dark {
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                Some(window),
                cx,
            );
        }
        let mut browser = Self {
            home,
            tabs: vec![Page::new(path)],
            active: 0,
            previous: None,
            split: None,
            serial: 0,
            hidden: saved.hidden,
            grid: saved.grid,
            cells: marquee::Cells::new(false, 0.),
            focus,
            marquee: None,
            drag: None,
            landing: None,
            sidebar: ScrollHandle::new(),
            address,
            filter,
            editing: false,
            typed: (String::new(), std::time::Instant::now()),
            name,
            naming: None,
            message: None,
            cut: None,
            transfer: None,
            watcher: None,
            info: None,
            preview: None,
            thumbs: Default::default(),
            tree: Default::default(),
            widths: saved.widths.unwrap_or(widths::DEFAULT),
            fitted: widths::DEFAULT,
            name_width: 0.,
            resize: None,
            session: Default::default(),
            undo: Vec::new(),
            undo_offer: None,
            busy: false,
            converter: Default::default(),
            favorites,
            locations,
            #[cfg(windows)]
            scanning_drives: false,
            update: None,
            updating: Arc::new(update::IDLE.into()),
            restarting: false,
        };
        #[cfg(windows)]
        browser.watch_drives(window, cx);
        browser.watch_folders(window, cx);
        // Only direct changes are watched. Edits deeper down show after coming back.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                for tab in this.panes() {
                    this.read_git(tab, cx);
                }
            }
        })
        .detach();
        browser.reload(cx);
        for path in paths {
            browser.tabs.push(Page::new(path));
            browser.active = browser.tabs.len() - 1;
            browser.reload(cx);
        }
        browser.active = session.active;
        browser.split = session
            .split
            .map(|(other, right)| panes::Split { other, right });
        browser.save_session(cx);
        cx.spawn(async move |weak, cx| {
            loop {
                let Ok(updating) = weak.read_with(cx, |this, _| this.updating.clone()) else {
                    break;
                };
                let (tx, rx) = async_channel::bounded(1);
                cx.background_executor()
                    .spawn(async move {
                        let _ = tx.try_send(update::check(&updating));
                    })
                    .detach();
                // Draws the progress meanwhile.
                while rx.is_empty() && !rx.is_closed() {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(500))
                        .await;
                    let _ = weak.update(cx, |this, cx| {
                        if this.updating.load(Ordering::Relaxed) != update::IDLE {
                            cx.notify();
                        }
                    });
                }
                let Ok(result) = rx.recv().await else {
                    break;
                };
                let _ = weak.update(cx, |_, cx| cx.notify());
                // A lost connection should not cost half a day.
                let wait = if result.is_ok() { 6 * 3600 } else { 300 };
                if let Ok(Some(ready)) = result {
                    let _ = weak.update(cx, |this, cx| {
                        this.update = Some(ready);
                        cx.notify();
                    });
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(wait))
                    .await;
                if weak.upgrade().is_none() {
                    break;
                }
            }
        })
        .detach();
        browser
    }
    fn restart(&mut self, cx: &mut Context<Self>) {
        if self.busy
            || self.converter.running()
            || self.converter.open()
            || self.naming.is_some()
            || self.editing
            || self.tabs.iter().any(|page| page.tab.loading)
        {
            return;
        }
        let Some(ready) = self.update.take() else {
            return;
        };
        self.restarting = true;
        let mut paths: Vec<_> = self.tabs.iter().map(|p| p.tab.path.clone()).collect();
        paths.rotate_left(self.active);
        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { ready.restart(paths) })
                .await;
            let _ = weak.update(cx, |this, cx| match result {
                Ok(()) => cx.quit(),
                Err(error) => {
                    this.restarting = false;
                    this.current().error = Some(tr!("Update failed: {}", error));
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
    fn tab(&self) -> &Tab {
        &self.tabs[self.active].tab
    }
    fn current(&mut self) -> &mut Tab {
        &mut self.tabs[self.active].tab
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        #[cfg(windows)]
        self.refresh_drives(true, cx);
        self.reload(cx);
    }

    #[cfg(windows)]
    fn watch_drives(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh_drives(true, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.refresh_drives(false, cx);
            }
        })
        .detach();
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(4))
                    .await;
                if weak
                    .update_in(cx, |this, window, cx| {
                        if window.is_window_active() {
                            this.refresh_drives(false, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    #[cfg(windows)]
    fn refresh_drives(&mut self, force: bool, cx: &mut Context<Self>) {
        if self.scanning_drives {
            return;
        }
        self.scanning_drives = true;
        let previous: Vec<_> = if force {
            Vec::new()
        } else {
            self.locations
                .iter()
                .map(|(_, path)| path.clone())
                .collect()
        };
        let task = cx
            .background_executor()
            .spawn(async move { drives::scan(&previous) });
        cx.spawn(async move |weak, cx| {
            let locations = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.scanning_drives = false;
                if let Some(locations) = locations
                    && locations != this.locations
                {
                    this.locations = locations;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn watch_folders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((watcher, changes)) = watch::Watcher::new() else {
            return;
        };
        self.watcher = Some(watcher);
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(path) = changes.recv().await {
                loop {
                    // Rows must not move under a gesture, and a running job refreshes when it ends.
                    let refreshed = weak.update(cx, |this, cx| {
                        if this.busy || this.marquee.is_some() || cx.has_active_drag() {
                            return false;
                        }
                        for i in 0..this.tabs.len() {
                            if this.tabs[i].tab.path == path {
                                this.scan_page(i, true, cx);
                            } else if this.tabs[i].git.as_ref().is_some_and(|g| g.data == path) {
                                this.read_git(i, cx);
                            }
                        }
                        this.load_branch(path.clone(), cx);
                        true
                    });
                    match refreshed {
                        Ok(true) => break,
                        Ok(false) => {
                            cx.background_executor()
                                .timer(std::time::Duration::from_millis(200))
                                .await
                        }
                        Err(_) => return,
                    }
                }
            }
        })
        .detach();
    }

    fn save_session(&mut self, cx: &App) {
        let session = settings::Session {
            tabs: self.tabs.iter().map(|p| p.tab.path.clone()).collect(),
            active: self.active,
            split: self.split.as_ref().map(|split| (split.other, split.right)),
        };
        if self.session != session {
            // A path JSON cannot hold drops this save and keeps the previous one.
            if let Ok(tabs) = serde_json::to_value(&session.tabs) {
                let value = serde_json::json!({"tabs": tabs, "active": session.active, "split": session.split});
                settings::save("session.json", value, cx);
            }
            self.session = session;
        }
    }

    fn save_appearance(&self, dark: bool, cx: &App) {
        settings::save(
            "appearance.json",
            serde_json::json!({"hidden": self.hidden, "grid": self.grid, "dark": dark, "widths": self.widths, "language": lang::saved()}),
            cx,
        );
    }

    fn sync_watcher(&self) {
        if let Some(watcher) = &self.watcher {
            let tabs = self.tabs.iter().map(|page| &page.tab.path);
            let repos = self
                .tabs
                .iter()
                .filter_map(|page| Some(&page.git.as_ref()?.data));
            watcher.set(
                tabs.chain(repos)
                    .chain(self.tree.folders())
                    .cloned()
                    .collect(),
            );
        }
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.busy {
            self.message = None;
        }
        self.reload_page(self.active, cx);
        self.search_page(self.active, true, cx);
    }
    fn reload_page(&mut self, index: usize, cx: &mut Context<Self>) {
        self.scan_page(index, false, cx);
    }
    /// A quiet scan keeps the current rows, scroll position and status until it finishes.
    fn scan_page(&mut self, index: usize, quiet: bool, cx: &mut Context<Self>) {
        let quiet = quiet && !self.tabs[index].tab.loading;
        self.sync_watcher();
        self.save_session(cx);
        if self.active == index && !quiet {
            self.marquee = None;
        }
        self.serial += 1;
        let serial = self.serial;
        let page = &mut self.tabs[index];
        page.cancel.store(true, Ordering::Relaxed);
        page.cancel = Arc::default();
        let cancel = page.cancel.clone();
        let tab = &mut page.tab;
        tab.generation = serial;
        if !quiet {
            tab.loading = true;
            tab.error = None;
        }
        let path = tab.path.clone();
        self.read_git(index, cx);
        let (tx, rx) = async_channel::bounded(2);
        cx.background_executor()
            .spawn(async move {
                let result = files::scan(
                    &path,
                    |batch| {
                        let _ = tx.try_send((false, Ok(batch)));
                    },
                    || cancel.load(Ordering::Relaxed),
                );
                let _ = tx.try_send((true, result));
            })
            .detach();
        cx.spawn(async move |weak, cx| {
            while let Ok((done, result)) = rx.recv().await {
                let _ = weak.update(cx, |this, cx| {
                    let columns = this.cells.columns;
                    let Some(page) = this.tabs.iter_mut().find(|p| p.tab.generation == serial)
                    else {
                        return;
                    };
                    let tab = &mut page.tab;
                    if !done && (!tab.entries.is_empty() || !tab.selected.is_empty()) {
                        return;
                    }
                    tab.loading = !done;
                    match result {
                        Ok(entries) => {
                            tab.entries = entries;
                            if quiet && done {
                                tab.error = None;
                            }
                        }
                        Err(err) => {
                            tab.entries.clear();
                            tab.error = Some(err.to_string());
                        }
                    }
                    tab.rebuild(this.hidden);
                    if !quiet && let Some(row) = tab.cursor() {
                        page.scroll
                            .scroll_to_item(row / columns, ScrollStrategy::Nearest);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
    fn set_filter(&mut self, query: String, cx: &mut Context<Self>) {
        let page = &mut self.tabs[self.active];
        if page.tab.query != query {
            page.tab.query = query;
            self.query_changed(cx);
        }
    }
    fn reset_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marquee = None;
        self.naming = None;
        self.editing = false;
        self.forget_preview(window, cx);
        self.save_session(cx);
        self.focus.focus(window, cx);
        let query = self.tab().query.clone();
        self.filter
            .update(cx, |input, cx| input.set_value(query, window, cx));
        self.label_filter(window, cx);
        cx.notify();
    }
    fn switch_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.current();
        let parent_selection = t
            .path
            .parent()
            .filter(|parent| *parent == path)
            .map(|_| t.path.clone());
        t.select(parent_selection);
        t.path = path;
        t.entries.clear();
        t.visible.clear();
        t.query.clear();
        t.search = None;
        self.tabs[self.active].scroll = UniformListScrollHandle::new();
        self.reset_view(window, cx);
        self.reload(cx);
    }
    fn navigate(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.current();
        if path != t.path {
            t.back.push(t.path.clone());
            t.forward.clear();
        }
        self.switch_path(path, window, cx);
    }
    fn back(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.current();
        let (from, to) = if forward {
            (&mut t.forward, &mut t.back)
        } else {
            (&mut t.back, &mut t.forward)
        };
        if let Some(path) = from.pop() {
            to.push(t.path.clone());
            self.switch_path(path, window, cx);
        }
    }
    fn up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.tab().path.parent() {
            self.navigate(path.to_owned(), window, cx);
        }
    }
    fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_tab(self.tab().path.clone(), window, cx);
    }
    fn open_tab(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.previous = Some(self.active);
        self.tabs.push(Page::new(path));
        self.active = self.tabs.len() - 1;
        self.reset_view(window, cx);
        self.reload(cx);
    }
    fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            if self.may_quit(window, cx) {
                window.remove_window();
            }
            return;
        }
        self.split_without(i);
        self.tabs.remove(i);
        let previous = self
            .previous
            .take()
            .filter(|&p| p != i)
            .map(|p| p - usize::from(p > i));
        if self.active == i {
            self.active = previous.unwrap_or_else(|| i.min(self.tabs.len() - 1));
        } else {
            self.active -= usize::from(i < self.active);
            self.previous = previous;
        }
        self.sync_watcher();
        self.reset_view(window, cx);
    }
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.naming = None;
        self.editing = true;
        let path = self.tab().path.to_string_lossy().to_string();
        self.address.update(cx, |input, cx| {
            input.set_value(path, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }
    fn type_to_select(&mut self, text: &str, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        if now.duration_since(self.typed.1) > std::time::Duration::from_secs(1) {
            self.typed.0.clear();
        }
        // A leading space or control character never starts a search.
        if text.chars().any(char::is_control) || (self.typed.0.is_empty() && text.trim().is_empty())
        {
            return;
        }
        self.typed.0.push_str(text);
        self.typed.1 = now;
        if let Some(row) = self.tab().find(&self.typed.0) {
            self.current().pick(row, false, false);
            self.reveal(row);
            cx.notify();
        }
    }
    fn reveal(&self, item: usize) {
        self.tabs[self.active]
            .scroll
            .scroll_to_item(item / self.cells.columns, ScrollStrategy::Nearest);
    }
    fn step(&mut self, key: &str, extend: bool, cx: &mut Context<Self>) {
        let columns = self.cells.columns;
        if columns == 1 && matches!(key, "left" | "right") {
            return;
        }
        let t = self.tab();
        if t.visible.is_empty() {
            return;
        }
        let row = match t.cursor() {
            _ if key == "home" => 0,
            _ if key == "end" => t.visible.len() - 1,
            None => 0,
            Some(i) => {
                let last = t.visible.len() - 1;
                match key {
                    "left" => i.saturating_sub(1),
                    "right" => (i + 1).min(last),
                    "up" => i.checked_sub(columns).unwrap_or(i),
                    // The last row can be shorter than the one above it.
                    _ if i / columns < last / columns => (i + columns).min(last),
                    _ => i,
                }
            }
        };
        self.current().pick(row, false, extend);
        self.reveal(row);
        cx.notify();
    }
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.tab();
        let Some(row) = t.cursor() else { return };
        let entry = t.row(row);
        let path = entry.path.clone();
        if entry.directory {
            self.navigate(path, window, cx);
        } else {
            let serial = t.generation;
            cx.spawn(async move |weak, cx| {
                if let Err(e) = cx
                    .background_executor()
                    .spawn(async move { open::that(path) })
                    .await
                {
                    let _ = weak.update(cx, |this, cx| {
                        if this.tab().generation == serial {
                            this.current().error = Some(tr!("Open failed: {}", e));
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
    }
    fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        self.hidden = !self.hidden;
        self.save_appearance(Theme::global(cx).is_dark(), cx);
        for page in &mut self.tabs {
            page.tab.rebuild(self.hidden);
        }
        for i in 0..self.tabs.len() {
            self.search_page(i, true, cx);
        }
        cx.notify();
    }
    fn toggle_grid(&mut self, cx: &mut Context<Self>) {
        self.grid = !self.grid;
        self.marquee = None;
        self.save_appearance(Theme::global(cx).is_dark(), cx);
        // The room for items stays the same, only its division changes.
        let room = self.cells.width * self.cells.columns as f32;
        self.cells = marquee::Cells::new(self.grid, room);
        self.reveal(self.tab().cursor().unwrap_or(0));
        cx.notify();
    }
    fn copy(&self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let paths = if tab.selected.is_empty() {
            tab.path.display().to_string()
        } else {
            tab.selected
                .iter()
                .map(|p| p.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\n")
        };
        cx.write_to_clipboard(ClipboardItem::new_string(paths));
    }
    fn theme(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if Theme::global(cx).is_dark() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        Theme::change(mode, Some(window), cx);
        self.save_appearance(mode.is_dark(), cx);
        cx.notify();
    }
}

fn main() {
    velopack::VelopackApp::build()
        .set_auto_apply_on_startup(false)
        .run();
    let paths: Vec<_> = std::env::args_os()
        .skip(1)
        .filter(|p| !p.to_string_lossy().starts_with('-'))
        .filter_map(|path| std::path::absolute(path).ok())
        .collect();
    let mut session = if paths.is_empty() {
        settings::session()
    } else {
        settings::Session {
            tabs: paths,
            ..Default::default()
        }
    };
    if session.tabs.is_empty() {
        session
            .tabs
            .push(std::env::home_dir().expect("No home directory"));
    }
    lang::init(settings::appearance().language.as_deref());
    gpui_kit::application()
        .with_assets(icons::Icons)
        .run(move |cx| {
            gpui_kit::init(cx);
            settings::bind(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(1080.), px(670.)), cx);
            gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(720.), px(420.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Better Files".into()),
                        appears_transparent: cfg!(target_os = "macos"),
                        traffic_light_position: cfg!(target_os = "macos")
                            .then_some(point(px(13.), px(15.))),
                    }),
                    app_owns_titlebar_drag: cfg!(target_os = "macos"),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| Browser::new(session, window, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
