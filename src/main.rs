#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod files;
mod settings;
mod view;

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
}
impl Page {
    fn new(path: PathBuf) -> Self {
        Self {
            tab: Tab::new(path),
            scroll: UniformListScrollHandle::new(),
            cancel: Arc::default(),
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
    serial: u64,
    hidden: bool,
    focus: FocusHandle,
    address: Entity<InputState>,
    filter: Entity<InputState>,
    editing: bool,
    locations: Vec<(String, PathBuf)>,
}

impl Browser {
    fn new(path: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let home = std::env::home_dir().unwrap_or_else(|| path.clone());
        let mut locations = vec![("Home".into(), home.clone())];
        if let Some(dirs) = directories::UserDirs::new() {
            for (name, dir) in [
                ("Desktop", dirs.desktop_dir()),
                ("Downloads", dirs.download_dir()),
                ("Documents", dirs.document_dir()),
                ("Pictures", dirs.picture_dir()),
            ] {
                if let Some(dir) = dir {
                    locations.push((name.into(), dir.to_owned()));
                }
            }
        }
        #[cfg(target_os = "macos")]
        locations.extend([
            ("Applications".into(), "/Applications".into()),
            ("Volumes".into(), "/Volumes".into()),
            ("Macintosh HD".into(), "/".into()),
        ]);
        #[cfg(windows)]
        locations.push((
            "System drive".into(),
            PathBuf::from(std::env::var("SystemDrive").unwrap_or("C:".into()) + "\\"),
        ));
        let address = cx.new(|cx| InputState::new(window, cx).placeholder("Go to folder"));
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files"));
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
                    let query = input.read(cx).value().to_string();
                    let hidden = this.hidden;
                    let page = &mut this.tabs[this.active];
                    if page.tab.query != query {
                        page.tab.query = query;
                        page.tab.rebuild(hidden);
                        page.scroll.scroll_to_item(0, ScrollStrategy::Top);
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    this.focus.focus(window, cx);
                    this.step(false, cx);
                }
                _ => {}
            },
        )
        .detach();
        let mut browser = Self {
            home,
            tabs: vec![Page::new(path)],
            active: 0,
            serial: 0,
            hidden: true,
            focus,
            address,
            filter,
            editing: false,
            locations,
        };
        browser.reload(cx);
        browser
    }
    fn tab(&self) -> &Tab {
        &self.tabs[self.active].tab
    }
    fn current(&mut self) -> &mut Tab {
        &mut self.tabs[self.active].tab
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        self.serial += 1;
        let serial = self.serial;
        let page = &mut self.tabs[self.active];
        page.cancel.store(true, Ordering::Relaxed);
        page.cancel = Arc::default();
        let cancel = page.cancel.clone();
        let tab = &mut page.tab;
        tab.generation = serial;
        tab.loading = true;
        tab.error = None;
        let path = tab.path.clone();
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
                    let Some(page) = this.tabs.iter_mut().find(|p| p.tab.generation == serial)
                    else {
                        return;
                    };
                    let tab = &mut page.tab;
                    tab.loading = !done;
                    match result {
                        Ok(entries) => tab.entries = entries,
                        Err(err) => {
                            tab.entries.clear();
                            tab.error = Some(err.to_string());
                        }
                    }
                    tab.rebuild(this.hidden);
                    if let Some(row) = tab.cursor() {
                        page.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
    fn reset_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = false;
        self.focus.focus(window, cx);
        let query = self.tab().query.clone();
        self.filter
            .update(cx, |input, cx| input.set_value(query, window, cx));
        cx.notify();
    }
    fn switch_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.current();
        t.selected = t
            .path
            .parent()
            .filter(|parent| *parent == path)
            .map(|_| t.path.clone());
        t.path = path;
        t.entries.clear();
        t.visible.clear();
        t.query.clear();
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
        self.tabs.push(Page::new(self.tab().path.clone()));
        self.active = self.tabs.len() - 1;
        self.reset_view(window, cx);
        self.reload(cx);
    }
    fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() == 1 {
            window.remove_window();
            return;
        }
        self.tabs.remove(i);
        if i < self.active || self.active == self.tabs.len() {
            self.active -= 1;
        }
        self.reset_view(window, cx);
    }
    fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = true;
        let path = self.tab().path.to_string_lossy().to_string();
        self.address.update(cx, |input, cx| {
            input.set_value(path, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }
    fn step(&mut self, up: bool, cx: &mut Context<Self>) {
        let t = self.tab();
        if t.visible.is_empty() {
            return;
        }
        let row = match t.cursor() {
            None => 0,
            Some(i) if up => i.saturating_sub(1),
            Some(i) => (i + 1).min(t.visible.len() - 1),
        };
        self.current().selected = Some(t.row(row).path.clone());
        self.tabs[self.active]
            .scroll
            .scroll_to_item(row, ScrollStrategy::Nearest);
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
                            this.current().error = Some(format!("Open failed: {e}"));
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
        for page in &mut self.tabs {
            page.tab.rebuild(self.hidden);
        }
        cx.notify();
    }
    fn copy(&self, cx: &mut Context<Self>) {
        let path = self.tab().selected.as_ref().unwrap_or(&self.tab().path);
        cx.write_to_clipboard(ClipboardItem::new_string(
            path.to_string_lossy().into_owned(),
        ));
    }
    fn theme(&self, window: &mut Window, cx: &mut Context<Self>) {
        let mode = if Theme::global(cx).is_dark() {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        Theme::change(mode, Some(window), cx);
        cx.notify();
    }
}

fn main() {
    velopack::VelopackApp::build()
        .set_auto_apply_on_startup(false)
        .run();
    let path = std::env::args_os()
        .skip(1)
        .find(|p| !p.to_string_lossy().starts_with('-'))
        .and_then(|path| std::path::absolute(path).ok())
        .or_else(std::env::home_dir)
        .expect("No home directory");
    gpui_kit::application()
        .with_assets(assets::Assets)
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
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                move |window, cx| cx.new(|cx| Browser::new(path, window, cx)),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
