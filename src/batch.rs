//! Renaming several items at once.
use super::*;
use converter::{button, red, setting};
use gpui_kit::{
    component::{IconName as I, input::Input},
    prelude::FluentBuilder,
};
use jobs::{Job, Kind};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use view::{Colors, line, scrollbar, tool};

const ROW: f32 = 28.;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Replace,
    Number,
}

struct Item {
    path: PathBuf,
    /// The part of the name that changes, and the extension with its dot.
    stem: String,
    extension: String,
}

impl Item {
    fn new(path: PathBuf, directory: bool) -> Self {
        let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
        let extension = path.extension().filter(|_| !directory).map(text);
        Self {
            stem: text(if directory {
                path.file_name().unwrap_or_default()
            } else {
                path.file_stem().unwrap_or_default()
            }),
            extension: extension.map_or(String::new(), |extension| format!(".{extension}")),
            path,
        }
    }
}

/// The new name of one item, and what is wrong with it.
struct Plan {
    name: String,
    changed: bool,
    problem: Option<&'static str>,
}

/// Disks usually ignore the case of letters in names.
type Name = (PathBuf, String);

pub(super) struct Batch {
    items: Vec<Item>,
    mode: Mode,
    find: Entity<InputState>,
    replace: Entity<InputState>,
    base: Entity<InputState>,
    start: Entity<InputState>,
    /// Names in the same folders that belong to other items.
    taken: HashSet<Name>,
    plan: Vec<Plan>,
    /// Items that change, or all of them before any does.
    shown: Vec<usize>,
    scroll: UniformListScrollHandle,
}

fn key(path: &Path) -> Name {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    (
        path.parent().unwrap_or(path).to_owned(),
        name.to_lowercase(),
    )
}

/// Other items in the folders of the given ones. An unreadable folder has none,
/// and the renaming itself still never replaces anything.
fn neighbors(paths: &[PathBuf]) -> HashSet<Name> {
    let own: HashSet<_> = paths.iter().map(|path| key(path)).collect();
    jobs::parents(paths.iter().map(PathBuf::as_path))
        .iter()
        .filter_map(|folder| std::fs::read_dir(folder).ok())
        .flatten()
        .filter_map(|item| Some(key(&item.ok()?.path())))
        .filter(|name| !own.contains(name))
        .collect()
}

impl Batch {
    fn update(&mut self, cx: &App) {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let start: u64 = text(&self.start).trim().parse().unwrap_or(1);
        let last = start.saturating_add(self.items.len() as u64 - 1);
        let digits = last.to_string().len();
        let (find, replace, base) = (text(&self.find), text(&self.replace), text(&self.base));
        let stems = self
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| match self.mode {
                Mode::Replace if find.is_empty() => item.stem.clone(),
                Mode::Replace => item.stem.replace(&find, &replace),
                Mode::Number => {
                    let number = start.saturating_add(i as u64);
                    format!("{base}{number:0digits$}")
                }
            });
        self.plan = stems
            .zip(&self.items)
            .map(|(stem, item)| {
                let name = format!("{stem}{}", item.extension);
                let valid = !stem.trim().is_empty()
                    && !name.contains('\0')
                    && Path::new(&name).file_name() == Some(name.as_ref());
                Plan {
                    changed: stem != item.stem,
                    problem: (!valid).then(|| tr!("Not a valid name")),
                    name,
                }
            })
            .collect();
        let mut wanted: HashMap<Name, usize> = HashMap::new();
        let keys: Vec<_> = self.targets().map(|path| key(&path)).collect();
        for key in &keys {
            *wanted.entry(key.clone()).or_default() += 1;
        }
        for (plan, key) in self.plan.iter_mut().zip(&keys) {
            if plan.changed && plan.problem.is_none() {
                plan.problem = if wanted[key] > 1 {
                    Some(tr!("Same name twice"))
                } else if self.taken.contains(key) {
                    Some(tr!("Name already taken"))
                } else {
                    None
                };
            }
        }
        let all = self.changed() == 0;
        let shown = |i: &usize| all || self.plan[*i].changed;
        self.shown = (0..self.items.len()).filter(shown).collect();
    }

    fn changed(&self) -> usize {
        self.plan.iter().filter(|plan| plan.changed).count()
    }

    fn targets(&self) -> impl Iterator<Item = PathBuf> {
        let items = self.items.iter().zip(&self.plan);
        items.map(|(item, plan)| item.path.with_file_name(&plan.name))
    }

    fn ready(&self) -> bool {
        self.plan.iter().any(|plan| plan.changed)
            && self.plan.iter().all(|plan| plan.problem.is_none())
    }
}

impl Browser {
    pub(super) fn begin_batch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.restarting {
            return;
        }
        let tab = self.tab();
        // Numbers follow the order on the screen.
        let items: Vec<_> = (0..tab.visible.len())
            .map(|i| tab.row(i))
            .filter(|entry| tab.selected.contains(&entry.path))
            .map(|entry| Item::new(entry.path.clone(), entry.directory && !entry.link))
            .collect();
        let Some(first) = items.first() else { return };
        let base = first.stem.trim_end_matches(|c: char| c.is_ascii_digit());
        let base = if base.trim().is_empty() {
            format!("{} ", tr!("Item"))
        } else {
            base.to_owned()
        };
        let [find, replace, base, start] =
            [String::new(), String::new(), base, "1".into()].map(|value| {
                let input = cx.new(|cx| InputState::new(w, cx).default_value(value));
                cx.subscribe_in(&input, w, |this, _, event, w, cx| match event {
                    InputEvent::Change => this.update_batch(cx),
                    InputEvent::PressEnter { .. } => this.submit_batch(w, cx),
                    _ => {}
                })
                .detach();
                input
            });
        find.update(cx, |input, cx| input.focus(w, cx));
        let paths: Vec<_> = items.iter().map(|item| item.path.clone()).collect();
        let names = cx
            .background_executor()
            .spawn(async move { neighbors(&paths) });
        cx.spawn(async move |weak, cx| {
            let names = names.await;
            let _ = weak.update(cx, |this, cx| {
                if let Some(batch) = &mut this.batch {
                    batch.taken = names;
                    this.update_batch(cx);
                }
            });
        })
        .detach();
        self.message = None;
        self.batch = Some(Batch {
            items,
            mode: Mode::Replace,
            find,
            replace,
            base,
            start,
            taken: HashSet::new(),
            plan: Vec::new(),
            shown: Vec::new(),
            scroll: UniformListScrollHandle::new(),
        });
        self.update_batch(cx);
    }

    fn update_batch(&mut self, cx: &mut Context<Self>) {
        if let Some(batch) = &mut self.batch {
            batch.update(cx);
            cx.notify();
        }
    }

    pub(super) fn end_batch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.batch = None;
        self.focus.focus(w, cx);
        cx.notify();
    }

    fn submit_batch(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(batch) = self.batch.as_ref().filter(|batch| batch.ready()) else {
            return;
        };
        if self.busy {
            return;
        }
        let pairs: Vec<_> = batch
            .items
            .iter()
            .map(|item| item.path.clone())
            .zip(batch.targets())
            .filter(|(from, to)| from != to)
            .collect();
        self.end_batch(w, cx);
        self.run_job(
            Job {
                label: tr!("Renaming…"),
                done: Some(tr!("Renamed").into()),
                kind: Kind::Move,
                folders: jobs::parents(pairs.iter().map(|(from, _)| from.as_path())),
                undoing: None,
            },
            Arc::default(),
            move |_| rename::rename_all(pairs),
            cx,
        );
    }

    pub(super) fn batch_panel(
        &self,
        batch: &Batch,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let choice = |mode: Mode, label: &'static str| {
            line()
                .id(label)
                .flex_1()
                .h(px(28.))
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .when(batch.mode == mode, |s| {
                    s.bg(c.bg).shadow_sm().text_color(c.ink)
                })
                .child(label)
                .on_click(cx.listener(move |this, _, w, cx| {
                    if let Some(batch) = &mut this.batch {
                        batch.mode = mode;
                        let input = match mode {
                            Mode::Replace => &batch.find,
                            Mode::Number => &batch.base,
                        };
                        input.clone().update(cx, |input, cx| input.focus(w, cx));
                    }
                    this.update_batch(cx);
                }))
        };
        let modes = line()
            .mt_3()
            .p(px(3.))
            .gap_1()
            .rounded_lg()
            .bg(c.chrome)
            .child(choice(Mode::Replace, tr!("Replace text")))
            .child(choice(Mode::Number, tr!("Number")));
        let fields = match batch.mode {
            Mode::Replace => [
                (tr!("Find"), &batch.find),
                (tr!("Replace with"), &batch.replace),
            ],
            Mode::Number => [(tr!("Name"), &batch.base), (tr!("Start at"), &batch.start)],
        }
        .map(|(label, input)| setting(label, Input::new(input), c));
        let count = batch.items.len();
        let list = uniform_list(
            "new-names",
            batch.shown.len(),
            cx.processor(move |this, range: std::ops::Range<usize>, _, _| {
                let Some(batch) = &this.batch else {
                    return Vec::new();
                };
                let rows = batch.shown.get(range).unwrap_or_default().iter();
                rows.map(|&i| {
                    let (item, plan) = (&batch.items[i], &batch.plan[i]);
                    let old = format!("{}{}", item.stem, item.extension);
                    line()
                        .w_full()
                        .h(px(ROW))
                        .pr(px(18.))
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .w(px(0.))
                                .truncate()
                                .text_color(c.low)
                                .child(old),
                        )
                        .child(
                            gpui_kit::component::Icon::new(I::ArrowRight)
                                .size(px(12.))
                                .text_color(c.low),
                        )
                        .child(
                            div()
                                .flex_1()
                                .w(px(0.))
                                .truncate()
                                .when(!plan.changed, |s| s.text_color(c.low))
                                .when(plan.problem.is_some(), |s| s.text_color(red(c)))
                                .child(match plan.problem {
                                    Some(problem) => format!("{} · {problem}", plan.name),
                                    None => plan.name.clone(),
                                }),
                        )
                })
                .collect()
            }),
        )
        .track_scroll(&batch.scroll)
        .size_full();
        let panel = div()
            .id("batch")
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .w(px(600.))
            .p_5()
            .rounded_lg()
            .shadow_xl()
            .bg(c.bg)
            .border_1()
            .border_color(c.line)
            .child(
                line()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr!(
                                "Rename {}",
                                lang::count(count as u64, lang::Noun::Item)
                            )),
                    )
                    .child(
                        tool(tr!("Close"), I::Close, c)
                            .on_click(cx.listener(|this, _, w, cx| this.end_batch(w, cx))),
                    ),
            )
            .child(modes)
            .children(fields)
            .child(
                div()
                    .relative()
                    .mt_4()
                    .pt_2()
                    .border_t_1()
                    .border_color(c.rule)
                    .h(px(ROW * (count as f32).min(8.) + 9.))
                    .child(list)
                    .when(batch.shown.len() > 8, |s| {
                        s.child(scrollbar("new-names-scrollbar", &batch.scroll, c))
                    }),
            )
            .child(
                line()
                    .mt_4()
                    .gap_2()
                    .child(div().flex_1().text_color(c.low).child(tr!(
                        "{} of {} will change",
                        batch.changed(),
                        count
                    )))
                    .child(
                        button(tr!("Cancel"), false, true, c)
                            .on_click(cx.listener(|this, _, w, cx| this.end_batch(w, cx))),
                    )
                    .child(
                        button(tr!("Rename"), true, batch.ready(), c)
                            .on_click(cx.listener(|this, _, w, cx| this.submit_batch(w, cx))),
                    ),
            );
        line()
            .id("batch-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .p_6()
            .justify_center()
            .bg(rgba(0x00000055))
            .child(panel)
    }
}
