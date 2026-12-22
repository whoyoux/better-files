//! Opening a known folder by typing a part of its name.
use super::*;
use gpui_kit::{
    component::{Icon, IconName as I, input::Input},
    prelude::FluentBuilder,
};
use std::collections::BTreeSet;
use view::{Colors, folder, line};

const REMEMBERED: usize = 200;
const SHOWN: usize = 9;

pub(super) struct Jump {
    input: Entity<InputState>,
    /// Folders to choose from, the most recent first.
    places: Vec<PathBuf>,
    found: Vec<PathBuf>,
    row: usize,
}

/// How well a folder fits the lowercase words, the best being 0.
fn rank(name: &str, path: &str, query: &str) -> Option<u8> {
    let words = || query.split_whitespace();
    if name.starts_with(query) {
        Some(0)
    } else if words().all(|word| name.contains(word)) {
        Some(1)
    } else if words().all(|word| path.contains(word)) {
        Some(2)
    } else {
        // Letters in the right order, so "btf" finds "better-files".
        let mut name = name.chars();
        let mut letters = words().flat_map(str::chars);
        letters
            .all(|letter| name.any(|other| other == letter))
            .then_some(3)
    }
}

fn find(places: &[PathBuf], query: &str) -> Vec<PathBuf> {
    let query = query.trim().to_lowercase();
    let mut found: Vec<_> = places
        .iter()
        .filter_map(|path| {
            let name = path.file_name().unwrap_or(path.as_os_str());
            let [name, whole] = [name, path.as_os_str()].map(|s| s.to_string_lossy());
            let rank = rank(&name.to_lowercase(), &whole.to_lowercase(), &query)?;
            Some((rank, path))
        })
        .collect();
    found.sort_by_key(|(rank, _)| *rank);
    let best = found.into_iter().take(SHOWN);
    best.map(|(_, path)| path.clone()).collect()
}

impl Browser {
    /// Remembers a folder that has just been opened.
    pub(super) fn visited(&mut self, path: &std::path::Path, cx: &App) {
        if self.recent.first().is_some_and(|last| last == path) {
            return;
        }
        self.recent.retain(|known| known != path);
        self.recent.insert(0, path.to_owned());
        self.recent.truncate(REMEMBERED);
        self.save_recent(cx);
    }

    pub(super) fn save_recent(&self, cx: &App) {
        if let Ok(value) = serde_json::to_value(&self.recent) {
            settings::save("recent.json", value, cx);
        }
    }

    pub(super) fn begin_jump(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.jump.is_some() {
            self.end_jump(w, cx);
            return;
        }
        if self.naming.is_some()
            || self.batch.is_some()
            || self.info.is_some()
            || self.preview.is_some()
            || self.converter.open()
        {
            return;
        }
        let input = cx
            .new(|cx| InputState::new(w, cx).placeholder(tr!("Go to a recent or favorite folder")));
        input.update(cx, |input, cx| input.focus(w, cx));
        cx.subscribe_in(&input, w, |this, input, event, w, cx| match event {
            InputEvent::Change => {
                let query = input.read(cx).value();
                if let Some(jump) = &mut this.jump {
                    jump.found = find(&jump.places, &query);
                    jump.row = 0;
                    cx.notify();
                }
            }
            InputEvent::PressEnter { secondary, .. } => {
                let path = this.jump.as_ref().and_then(|jump| jump.found.get(jump.row));
                if let Some(path) = path.cloned() {
                    this.jump_to(path, *secondary, w, cx);
                }
            }
            _ => {}
        })
        .detach();
        let mut known = BTreeSet::from([self.tab().path.clone()]);
        let standard = self.standard.iter().map(|(_, path)| path);
        let places: Vec<_> = self
            .recent
            .iter()
            .chain(&self.favorites)
            .chain(standard)
            .filter(|path| known.insert((*path).clone()))
            .cloned()
            .collect();
        // Folders that are gone, or on a disk that is away, drop out a moment later.
        let check = cx.background_executor().spawn({
            let mut places = places.clone();
            async move {
                places.retain(|path| path.is_dir());
                places
            }
        });
        cx.spawn(async move |weak, cx| {
            let places = check.await;
            let _ = weak.update(cx, |this, cx| {
                if let Some(jump) = &mut this.jump {
                    let chosen = jump.found.get(jump.row).cloned();
                    jump.found = find(&places, &jump.input.read(cx).value());
                    jump.places = places;
                    let row = jump
                        .found
                        .iter()
                        .position(|path| Some(path) == chosen.as_ref());
                    jump.row = row.unwrap_or(0);
                    cx.notify();
                }
            });
        })
        .detach();
        self.jump = Some(Jump {
            input,
            found: find(&places, ""),
            places,
            row: 0,
        });
        cx.notify();
    }

    fn jump_to(&mut self, path: PathBuf, tab: bool, w: &mut Window, cx: &mut Context<Self>) {
        self.jump = None;
        if tab {
            self.open_tab(path, w, cx);
        } else {
            self.navigate(path, w, cx);
        }
    }

    pub(super) fn end_jump(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.jump = None;
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(super) fn jump_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let Some(jump) = &mut self.jump else { return };
        let count = jump.found.len().max(1);
        match key {
            "escape" => self.end_jump(w, cx),
            "down" => jump.row = (jump.row + 1) % count,
            "up" => jump.row = (jump.row + count - 1) % count,
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn jump_panel(
        &self,
        jump: &Jump,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = jump.found.iter().enumerate().map(|(i, path)| {
            let parent = path.parent().unwrap_or(path);
            let parent = match parent.strip_prefix(&self.home) {
                Ok(rest) => std::path::Path::new("~").join(rest),
                Err(_) => parent.to_owned(),
            };
            let target = path.clone();
            line()
                .id(("jump", i))
                .h(px(34.))
                .flex_shrink_0()
                .px_2()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .when(i == jump.row, |s| s.bg(c.pick))
                .when(i != jump.row, |s| s.hover(move |s| s.bg(c.hover)))
                .child(folder(1.))
                .child(
                    div()
                        .flex_shrink_0()
                        .max_w(px(260.))
                        .truncate()
                        .child(self.place_name(path)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(c.low)
                        .child(parent.display().to_string()),
                )
                .when(self.favorites.contains(path), |s| {
                    s.child(
                        Icon::new(gpui_kit::assets::IconName::Star)
                            .size(px(13.))
                            .text_color(c.low),
                    )
                })
                .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                    let tab = event.modifiers().platform;
                    this.jump_to(target.clone(), tab, w, cx);
                }))
        });
        let panel = div()
            .id("jump")
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .w(px(520.))
            .flex()
            .flex_col()
            .p_2()
            .rounded_lg()
            .shadow_xl()
            .bg(c.bg)
            .border_1()
            .border_color(c.line)
            .child(Input::new(&jump.input).prefix(Icon::new(I::Search).size(px(15.))))
            .child(div().h(px(6.)))
            .children(rows)
            .when(jump.found.is_empty(), |s| {
                s.child(
                    div()
                        .p_2()
                        .text_color(c.low)
                        .child(tr!("No such folder among the recent ones")),
                )
            });
        div()
            .id("jump-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .pt(px(96.))
            .flex()
            .justify_center()
            .items_start()
            .bg(rgba(0x00000033))
            .on_click(cx.listener(|this, _, w, cx| this.end_jump(w, cx)))
            .child(panel)
    }
}
