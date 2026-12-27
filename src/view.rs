use super::*;
use chrono::{DateTime, Datelike, Local};
use dragging::{DragPreview, DraggedFiles};
use files::{Column, Scope};
use gpui_kit::assets::IconName as L;
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::{
    component::{
        Icon, IconName as I, Sizable,
        input::Input,
        scroll::{Scrollbar, ScrollbarHandle, ScrollbarMode},
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
};
use lang::Noun;
use tree::Place;
use widths::{SIDEBAR, Widths};

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub(super) bg: Rgba,
    pub(super) fg: Rgba,
    pub(super) chrome: Rgba,
    pub(super) rail: Rgba,
    pub(super) low: Rgba,
    pub(super) line: Rgba,
    pub(super) rule: Rgba,
    pub(super) ink: Rgba,
    pub(super) pick: Rgba,
    pub(super) hover: Rgba,
}
impl Colors {
    pub(super) fn new(dark: bool) -> Self {
        let [bg, fg, chrome, rail, low, line, rule, ink, pick, hover] = if dark {
            [
                0x191e26, 0xf0f4fc, 0x10141b, 0x141922, 0xaab8ca, 0x343f4f, 0x2e3846, 0x8abaff,
                0x284568, 0x223044,
            ]
        } else {
            [
                0xffffff, 0x192334, 0xf0f3f8, 0xf6f8fb, 0x566579, 0xd7dfe9, 0xe4e9f0, 0x165bbd,
                0xddeafd, 0xedf4ff,
            ]
        }
        .map(rgb);
        Self {
            bg,
            fg,
            chrome,
            rail,
            low,
            line,
            rule,
            ink,
            pick,
            hover,
        }
    }
}
/// Room for the scrollbar, so it never covers the last column.
const SCROLLBAR: f32 = 14.;
/// Width shared by file icons and thumbnails, so names line up.
const ICON: f32 = 26.;
const TILE_PICTURE: f32 = 88.;

pub(super) fn scrollbar<H: ScrollbarHandle + Clone>(
    id: &'static str,
    handle: &H,
    c: Colors,
) -> Div {
    div().absolute().inset_0().child(
        Scrollbar::vertical(handle)
            .id(id)
            .mode(ScrollbarMode::Always)
            .styles(|s| {
                s.track(|t| t.bg(c.rail.into()).width(px(SCROLLBAR)))
                    .thumb(|t| {
                        t.bg(c.low.alpha(0.55))
                            .width(px(8.))
                            .inset(px(3.))
                            .radius(px(4.))
                    })
                    .thumb_hover(|t| t.bg(c.low.alpha(0.8)).inset(px(3.)).radius(px(4.)))
                    .thumb_active(|t| t.bg(c.low).inset(px(3.)).radius(px(4.)))
            }),
    )
}

/// An icon in a context menu.
pub(super) fn glyph(icon: L, c: Colors) -> Icon {
    Icon::new(icon).size(px(15.)).mr(px(5.)).text_color(c.ink)
}

pub(super) fn line() -> Div {
    div().flex().items_center()
}
pub(super) fn folder(scale: f32) -> Div {
    let px = |length: f32| px(length * scale);
    div()
        .w(px(19.))
        .h(px(15.))
        .flex_shrink_0()
        .rounded(px(3.))
        .bg(rgb(0xea9426))
        .child(
            div()
                .w(px(10.))
                .h(px(3.))
                .rounded_t(px(2.))
                .bg(rgb(0xea9426)),
        )
        .child(div().h(px(12.)).rounded(px(2.)).bg(rgb(0xffc34f)))
}
pub(super) fn tool(
    label: &'static str,
    icon: impl gpui_kit::component::IconNamed,
    c: Colors,
) -> Stateful<Div> {
    line()
        .id(label)
        .size(px(30.))
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .hover(move |s| s.bg(c.pick))
        .tooltip(move |w, cx| Tooltip::new(label).build(w, cx))
        .child(Icon::new(icon).size(px(16.)))
}
fn cell(col: Column, widths: Widths) -> Div {
    let base = line().px(px(12.)).overflow_hidden();
    match col {
        Column::Name => base.flex_1().min_w_0(),
        Column::Modified => base.flex_shrink_0().w(px(widths[0])),
        Column::Kind => base.flex_shrink_0().w(px(widths[1])),
        Column::Size => base.flex_shrink_0().w(px(widths[2])).justify_end(),
    }
}
fn search_status(count: usize, search: &files::Search) -> String {
    let progress = &search.progress;
    let found = if progress.full.load(Ordering::Relaxed) {
        tr!("First {} matches, type more to narrow", search::LIMIT)
    } else {
        lang::count(count as u64, Noun::Match)
    };
    let skipped = progress.skipped.load(Ordering::Relaxed);
    if search.running {
        let checked = progress.checked.load(Ordering::Relaxed);
        tr!("{}   ·   Searching, {} checked", found, checked)
    } else if skipped > 0 {
        let skipped = lang::count(skipped, Noun::Item);
        tr!("{}   ·   {} not searched", found, skipped)
    } else {
        found
    }
}

impl Browser {
    pub(super) fn picture(&self, entry: &files::Entry, side: f32, c: Colors) -> Div {
        let big = side > ICON;
        let mut thumbs = self.thumbs.borrow_mut();
        let (thumb, drawn) = (thumbs.get(entry), thumbs.side);
        drop(thumbs);
        line()
            .size(px(side))
            .flex_shrink_0()
            .justify_center()
            .child(if entry.browsable() {
                folder(if big { side / 28. } else { 1. }).into_any_element()
            } else if let Some(image) = thumb {
                let pixels = image.size(0);
                let [width, height] = [pixels.width.0, pixels.height.0].map(|n| n.max(1) as f32);
                // Small pictures keep their size.
                let scale = (side / width.max(height)).min(side / drawn as f32);
                img(image)
                    .w(px(width * scale))
                    .h(px(height * scale))
                    .rounded(px(2.))
                    // White pictures need an edge. Drawings and icons have their own shape.
                    .when(entry.kind != "SVG" && !entry.app, |s| {
                        s.border_1().border_color(c.line)
                    })
                    .into_any_element()
            } else {
                let color = match entry.kind.as_str() {
                    "RS" | "JS" | "TOML" => 0xe08e39,
                    "MD" | "TXT" | "DOCX" => 0x438bed,
                    "PNG" | "SVG" | "JPG" => 0x986cda,
                    "JSON" | "YML" => 0x25a879,
                    _ => 0x8394ae,
                };
                let icon = if entry.app {
                    Icon::new(L::AppWindow)
                } else {
                    Icon::new(I::FileText)
                };
                icon.size(px(if big { side * 0.55 } else { 17. }))
                    .text_color(rgb(color))
                    .into_any_element()
            })
    }

    /// A letter for a changed file, a dot for a folder with changes inside.
    fn git_mark(&self, tab: usize, entry: &files::Entry) -> Option<Div> {
        let status = self.repo(tab)?.status(&entry.path)?;
        let color = rgb(status.color());
        let mark = div().flex_shrink_0();
        Some(if entry.directory {
            mark.size(px(7.)).rounded_full().bg(color)
        } else {
            mark.text_size(px(11.))
                .font_weight(FontWeight::BOLD)
                .text_color(color)
                .child(status.letter())
        })
    }

    /// Lets the pointer pick the item up together with the rest of the selection.
    fn draggable(
        &self,
        at: usize,
        i: usize,
        element: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let entry = self.tabs[at].tab.row(i);
        let weak = cx.weak_entity();
        let (directory, app) = (entry.directory, entry.app);
        let origin = entry.path.clone();
        let label = entry.name.clone();
        element
            .on_drag(
                DraggedFiles(Default::default()),
                move |drag, grab, _, cx| {
                    let files = weak
                        .update(cx, |this, _| {
                            this.marquee = None;
                            if this.tab().selected.contains(&origin) {
                                this.selected_files()
                            } else {
                                vec![(origin.clone(), directory)]
                            }
                        })
                        .unwrap_or_default();
                    let count = files.len();
                    let _ = drag.0.set(FileDragPaths::new(files));
                    cx.new(|_| DragPreview {
                        browser: weak.clone(),
                        label: label.clone(),
                        directory,
                        app,
                        count,
                        grab,
                    })
                },
            )
            .external_drag_payload(|drag: &DraggedFiles, _, _| {
                drag.0.get().cloned().map(ExternalDragPayload::Files)
            })
    }

    /// Dimming, clicks and the context menu, the same in the list and the grid.
    fn item(
        &self,
        at: usize,
        i: usize,
        element: Stateful<Div>,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab = &self.tabs[at].tab;
        let entry = tab.row(i);
        let path = entry.path.clone();
        let active = at == self.active;
        let selected = self.is_marked(at, i, tab.selected.contains(&path));
        let single = !selected || tab.selected.len() == 1;
        let focus = self.focus.clone();
        let directory = entry.directory;
        let (folder, app) = (entry.browsable(), entry.app);
        let favorite = self.favorites.contains(&path);
        let archive = single && !directory && entry.kind == "ZIP";
        let searching = tab.search.is_some();
        let browser = cx.weak_entity();
        element
            .when(folder, |row| self.drop_target(row, path.clone(), c, cx))
            .when(
                self.cut
                    .as_ref()
                    .is_some_and(|(_, paths)| paths.contains(&path)),
                |s| s.opacity(0.55),
            )
            .when(self.is_dragged(&path), |s| s.opacity(0.45))
            .when(selected, |s| s.bg(if active { c.pick } else { c.line }))
            .when(!selected, |s| s.hover(move |s| s.bg(c.hover)))
            .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                if this.marquee.as_ref().is_some_and(|m| m.active) {
                    return;
                }
                this.marquee = None;
                this.focus.focus(w, cx);
                cx.stop_propagation();
                let m = event.modifiers();
                this.current().pick(i, m.platform, m.shift);
                if event.click_count() == 2 {
                    this.open(w, cx);
                }
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, w, cx| {
                    this.focus.focus(w, cx);
                    if !this.tab().selected.contains(&path) {
                        this.current().select([path.clone()]);
                        cx.notify();
                    }
                }),
            )
            .context_menu(move |menu, _, cx| {
                let media = browser
                    .read_with(cx, |this, _| this.can_convert())
                    .unwrap_or(false);
                let menu = menu.action_context(focus.clone());
                menu.when(single, |menu| {
                    menu.menu_with_icon(tr!("Open"), glyph(L::FolderOpen, c), Box::new(OpenItem))
                        .menu_with_icon(tr!("Preview"), glyph(L::Eye, c), Box::new(PreviewItem))
                        .when(app, |m| {
                            m.menu_with_icon(
                                tr!("Show Package Contents"),
                                glyph(L::PackageOpen, c),
                                Box::new(ShowContents),
                            )
                        })
                        .when(folder, |m| {
                            m.menu_with_icon(
                                tr!("Open in New Tab"),
                                glyph(L::SquarePlus, c),
                                Box::new(OpenTab),
                            )
                        })
                        .when(folder && !favorite, |m| {
                            m.menu_with_icon(
                                tr!("Add to Favorites"),
                                glyph(L::Star, c),
                                Box::new(AddFavorite),
                            )
                        })
                        .when(searching, |m| {
                            m.menu_with_icon(
                                tr!("Show in Folder"),
                                glyph(L::FolderSearch, c),
                                Box::new(ShowInFolder),
                            )
                        })
                        .separator()
                        .menu_with_icon(
                            tr!("Open in Editor"),
                            glyph(L::CodeXml, c),
                            Box::new(OpenEditor),
                        )
                        .menu_with_icon(
                            tr!("Open in Terminal"),
                            glyph(L::SquareTerminal, c),
                            Box::new(OpenTerminal),
                        )
                        .menu_with_icon(
                            tr!("Reveal in Finder"),
                            glyph(L::ExternalLink, c),
                            Box::new(Reveal),
                        )
                        .menu_with_icon(
                            tr!("Open With…"),
                            glyph(L::AppWindow, c),
                            Box::new(OpenWith),
                        )
                        .separator()
                })
                .menu_with_icon(tr!("Cut"), glyph(L::Scissors, c), Box::new(CutItems))
                .menu_with_icon(tr!("Copy"), glyph(L::Copy, c), Box::new(CopyItems))
                .when(folder && single, |m| {
                    m.menu_with_icon(
                        tr!("Paste into Folder"),
                        glyph(L::ClipboardPaste, c),
                        Box::new(PasteInto),
                    )
                })
                .menu_with_icon(
                    if single {
                        tr!("Copy Path")
                    } else {
                        tr!("Copy Paths")
                    },
                    glyph(L::Link, c),
                    Box::new(CopyPath),
                )
                .separator()
                .menu_with_icon(tr!("Rename…"), glyph(L::Pencil, c), Box::new(RenameItem))
                .when(media, |m| {
                    m.menu_with_icon(
                        tr!("Convert…"),
                        glyph(L::RefreshCw, c),
                        Box::new(ConvertItems),
                    )
                })
                .menu_with_icon(
                    tr!("Compress to ZIP"),
                    glyph(L::FolderArchive, c),
                    Box::new(CompressItems),
                )
                .when(archive, |m| {
                    m.menu_with_icon(
                        tr!("Extract Here"),
                        glyph(L::PackageOpen, c),
                        Box::new(ExtractItem),
                    )
                })
                .separator()
                .menu_with_icon(
                    tr!("Move to Trash…"),
                    glyph(L::Trash, c).text_color(rgb(0xd9534f)),
                    Box::new(TrashItems),
                )
                .separator()
                .menu_with_icon(
                    tr!("Properties"),
                    glyph(L::Info, c),
                    Box::new(ShowProperties),
                )
            })
    }

    fn row(
        &self,
        at: usize,
        i: usize,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab = &self.tabs[at].tab;
        let entry = tab.row(i);
        let sizes = tab.sizes.as_ref();
        let partial = sizes.is_some_and(|sizes| sizes.partial.contains(&entry.path));
        // Where a result lives, relative to the open folder.
        let below = entry
            .path
            .parent()
            .filter(|_| tab.search.is_some())
            .and_then(|parent| parent.strip_prefix(&tab.path).ok())
            .filter(|below| !below.as_os_str().is_empty())
            .map(|below| below.display().to_string());
        let name = line().id(("drag", i)).min_w_0().max_w_full();
        let name = self
            .draggable(at, i, name, cx)
            .gap(px(7.))
            .text_color(c.fg)
            .when(entry.hidden, |s| s.text_color(c.low))
            .child(self.picture(entry, ICON, c))
            .child(div().truncate().child(entry.name.clone()))
            .children(self.git_mark(at, entry))
            .when_some(below, |s, below| {
                s.child(
                    div()
                        .when(entry.hit.is_none(), |s| s.flex_1())
                        .min_w(px(60.))
                        .truncate()
                        .text_size(px(12.))
                        .text_color(c.low)
                        .child(below),
                )
            })
            .when_some(entry.hit.as_ref(), |s, hit| {
                let number = format!("{}: ", hit.line);
                let mark = hit.mark.start + number.len()..hit.mark.end + number.len();
                let style = HighlightStyle {
                    color: Some(c.ink.into()),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                };
                s.child(
                    div()
                        .flex_1()
                        .min_w(px(120.))
                        .truncate()
                        .text_size(px(12.))
                        .child(
                            StyledText::new(number + &hit.text).with_highlights([(mark, style)]),
                        ),
                )
            })
            .when(entry.link, |s| {
                s.child(Icon::new(I::ExternalLink).size(px(12.)))
            });
        let date = entry
            .modified
            .map(|m| {
                let date = DateTime::<Local>::from(m);
                // Like `ls`, a narrow column shows the time only within this year.
                let format = if self.fitted[0] >= 135. {
                    "%d %b %Y  %H:%M"
                } else if date.year() == Local::now().year() {
                    "%d %b  %H:%M"
                } else {
                    "%d %b %Y"
                };
                date.format(&lang::date_format(format, date.month0()))
                    .to_string()
            })
            .unwrap_or("—".into());
        let row = line()
            .id(("row", i))
            .w_full()
            .h(px(marquee::ROW_HEIGHT))
            .pr(px(SCROLLBAR))
            .border_b_1()
            .border_color(c.rule)
            .text_color(c.low)
            .child(cell(Column::Name, self.fitted).child(name))
            .child(cell(Column::Modified, self.fitted).child(date))
            .child(
                cell(Column::Kind, self.fitted)
                    .child(div().truncate().child(lang::t(&entry.kind).to_owned())),
            )
            .child(
                cell(Column::Size, self.fitted).child(match entry.size.map(files::bytes) {
                    // Not everything inside could be read.
                    Some(size) if partial => format!("≥ {size}"),
                    Some(size) => size,
                    None => "—".into(),
                }),
            );
        self.item(at, i, row, c, cx)
    }

    fn tile(
        &self,
        at: usize,
        i: usize,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let entry = self.tabs[at].tab.row(i);
        let grip = div().id(("drag", i)).flex().flex_col().items_center();
        let grip = self
            .draggable(at, i, grip, cx)
            .max_w_full()
            .gap(px(4.))
            .text_color(c.fg)
            .when(entry.hidden, |s| s.text_color(c.low))
            .child(self.picture(entry, TILE_PICTURE, c))
            .child(
                div()
                    .max_w_full()
                    .text_size(px(12.))
                    .truncate()
                    .child(entry.name.clone()),
            );
        let tile = div()
            .id(("row", i))
            .w(px(self.cells.width))
            .h(px(self.cells.height))
            .flex_shrink_0()
            .px(px(8.))
            .pt(px(8.))
            .rounded_md()
            .relative()
            .child(grip)
            .children(
                self.git_mark(at, entry)
                    .map(|mark| mark.absolute().top(px(8.)).right(px(10.))),
            );
        self.item(at, i, tile, c, cx)
    }

    fn sidebar(&self, c: Colors, cx: &mut Context<Self>) -> impl IntoElement {
        let title = |text: &'static str| {
            div()
                .mt(px(12.))
                .mb(px(6.))
                .px(px(10.))
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.low)
                .child(text)
        };
        let mut rail = div()
            .id("sidebar")
            .overflow_y_scroll()
            .track_scroll(&self.sidebar)
            .size_full()
            .p(px(8.))
            .when(self.sidebar.max_offset().y > px(0.), |s| {
                s.pr(px(SCROLLBAR + 2.))
            })
            .child(title(tr!("FAVORITES")));
        let mut serial = 0;
        for path in &self.favorites {
            let known = self.standard.iter().find(|(_, known)| known == path);
            let icon = match known.map(|(name, _)| *name) {
                Some("Home") => I::User,
                Some("Desktop") => I::LayoutDashboard,
                Some("Downloads") => I::ArrowDown,
                Some("Documents") => I::FileText,
                _ => I::Folder,
            };
            let label = self.place_name(path);
            rail = self.branch(
                rail,
                label,
                path,
                icon,
                Place::Favorite,
                0,
                &mut serial,
                c,
                cx,
            );
        }
        if self.drag.as_ref().is_some_and(|drag| drag.folders) {
            rail = rail.child(self.favorite_zone(c, cx));
        }
        rail = rail
            .child(div().mt_4().border_t_1().border_color(c.line))
            .child(title(tr!("LOCATIONS")));
        let fixed = [
            (tr!("Applications"), "/Applications", I::Frame),
            (tr!("Volumes"), volumes::FOLDER, I::Network),
            ("Macintosh HD", "/", I::HardDrive),
        ]
        .map(|(label, path, icon)| (label, path.as_ref(), icon, Place::Folder));
        let disks = self.volumes.iter().map(|volume| {
            let place = if volume.ejectable {
                Place::Disk
            } else {
                Place::Folder
            };
            (
                volume.name.as_str(),
                volume.path.as_path(),
                I::HardDrive,
                place,
            )
        });
        for (label, path, icon, place) in fixed.into_iter().chain(disks) {
            let label = label.to_owned();
            rail = self.branch(rail, label, path, icon, place, 0, &mut serial, c, cx);
        }
        div()
            .relative()
            .w(px(self.fitted[SIDEBAR]))
            .h_full()
            .flex_shrink_0()
            .bg(c.rail)
            .border_r_1()
            .border_color(c.line)
            .child(rail)
            .child(scrollbar("sidebar-scrollbar", &self.sidebar, c))
            .child(self.grip(SIDEBAR, cx))
    }
    fn name_bar(&self, c: Colors, cx: &mut Context<Self>) -> impl IntoElement {
        line()
            .h(px(51.))
            .flex_shrink_0()
            .px_4()
            .gap_3()
            .border_b_1()
            .border_color(c.line)
            .child(match &self.naming {
                Some(NameAction::Rename(_)) => tr!("Rename"),
                Some(NameAction::File) => tr!("New file"),
                _ => tr!("New folder"),
            })
            .child(div().flex_1().child(Input::new(&self.name)))
            .child(
                line()
                    .id("submit")
                    .cursor_pointer()
                    .rounded_md()
                    .px_3()
                    .h(px(30.))
                    .bg(c.ink)
                    .text_color(c.bg)
                    .child(if matches!(self.naming, Some(NameAction::Rename(_))) {
                        tr!("Rename")
                    } else {
                        tr!("Create")
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.submit_name(w, cx))),
            )
            .child(
                tool(tr!("Cancel"), I::Close, c)
                    .on_click(cx.listener(|this, _, w, cx| this.reset_view(w, cx))),
            )
    }
    fn pane(
        &self,
        at: usize,
        rectangle: Option<Bounds<Pixels>>,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let tab = &self.tabs[at].tab;
        let active = at == self.active;
        // The address bar only shows the active pane's folder.
        let title = self.split.is_some().then(|| {
            line()
                .h(px(28.))
                .flex_shrink_0()
                .px(px(12.))
                .border_b_1()
                .border_color(c.line)
                .bg(if active { c.pick } else { c.rail })
                .text_size(px(12.))
                .text_color(if active { c.ink } else { c.low })
                .font_weight(FontWeight::MEDIUM)
                .child(div().truncate().child(tab.path.display().to_string()))
        });
        let mut header = line()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .h(px(32.))
            .pr(px(SCROLLBAR))
            .flex_shrink_0()
            .bg(c.rail)
            .text_color(c.low)
            .border_b_1()
            .border_color(c.line);
        for (name, col) in [
            (tr!("Name"), Column::Name),
            (tr!("Modified"), Column::Modified),
            (tr!("Type"), Column::Kind),
            (tr!("Size"), Column::Size),
        ] {
            header = header.child(
                cell(col, self.fitted)
                    .id(name)
                    .relative()
                    .when_some(
                        match col {
                            Column::Name => None,
                            Column::Modified => Some(0),
                            Column::Kind => Some(1),
                            Column::Size => Some(2),
                        },
                        |s, index| {
                            s.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(px(8.))
                                    .bottom(px(8.))
                                    .w(px(1.))
                                    .bg(c.line),
                            )
                            .child(self.grip(index, cx))
                        },
                    )
                    .h_full()
                    .gap_1()
                    .cursor_pointer()
                    .hover(move |s| s.bg(c.hover))
                    .child(name)
                    .when(col == tab.column, |s| {
                        s.text_color(c.ink).child(
                            Icon::new(if tab.descending {
                                I::ArrowDown
                            } else {
                                I::ArrowUp
                            })
                            .size(px(13.)),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let hidden = this.hidden;
                        let t = this.current();
                        t.descending = col == t.column && !t.descending;
                        t.column = col;
                        t.rebuild(hidden);
                        cx.notify();
                    })),
            );
        }
        let count = tab.visible.len();
        let content = if count == 0 {
            let searching = tab.search.as_ref().map(|search| search.running);
            let offer = searching.is_none() && !tab.entries.is_empty() && !tab.query.is_empty();
            let msg = if searching == Some(true) {
                tr!("Searching…")
            } else if searching.is_some() {
                tr!("No matches in this folder or below")
            } else if tab.loading {
                tr!("Loading…")
            } else if tab.error.is_some() {
                tr!("Cannot read this folder")
            } else if tab.entries.is_empty() {
                tr!("This folder is empty")
            } else {
                tr!("No matching files")
            };
            line()
                .flex_1()
                .justify_center()
                .gap_3()
                .text_color(c.low)
                .child(msg)
                .when(offer, |s| {
                    s.child(
                        div()
                            .id("search-below")
                            .cursor_pointer()
                            .text_color(c.ink)
                            .child(tr!("Search subfolders"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, w, cx| {
                                cx.stop_propagation();
                                this.set_scope(Scope::Names, w, cx);
                            })),
                    )
                })
                .into_any_element()
        } else {
            uniform_list(
                "files",
                count.div_ceil(self.cells.columns),
                cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                    let count = this.tabs[at].tab.visible.len();
                    let columns = this.cells.columns;
                    let rows = range
                        .map(|row| {
                            if !this.grid {
                                return this.row(at, row, c, cx).into_any_element();
                            }
                            let first = row * columns;
                            let mut tiles = div().flex();
                            for i in first..(first + columns).min(count) {
                                tiles = tiles.child(this.tile(at, i, c, cx));
                            }
                            tiles.into_any_element()
                        })
                        .collect();
                    this.load_thumbs(cx);
                    rows
                }),
            )
            .track_scroll(&self.tabs[at].scroll)
            .size_full()
            .into_any_element()
        };
        let content = div()
            .flex()
            .flex_col()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::start_marquee))
            .child(content)
            .when(at == self.active, |s| {
                s.child(Self::marquee_overlay(rectangle, c.ink, cx))
            })
            // An empty list leaves the size of the previous one behind.
            .when(count > 0, |s| {
                s.child(scrollbar("files-scrollbar", &self.tabs[at].scroll, c))
            });
        let list_focus = self.focus.clone();
        div()
            .id(("pane", at))
            // Runs before anything inside reacts, so all of it can rely on the active tab.
            .capture_any_mouse_down(cx.listener(move |this, _, w, cx| {
                if this.active != at {
                    this.activate(at, w, cx);
                }
            }))
            .on_click(cx.listener(|this, _, w, cx| {
                if this.marquee.as_ref().is_some_and(|m| m.active) {
                    return;
                }
                this.focus.focus(w, cx);
                this.current().select([]);
                cx.notify();
            }))
            .flex()
            .flex_col()
            .flex_1()
            // Equal halves, however long the names are.
            .w(px(0.))
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .when(self.panes().get(1) == Some(&at), |s| {
                s.border_l_1().border_color(c.line)
            })
            .children(title)
            .child(header)
            .child(content)
            .map(|s| self.drop_target(s, tab.path.clone(), c, cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, w, cx| {
                    this.focus.focus(w, cx);
                    this.current().select([]);
                    cx.notify();
                }),
            )
            .context_menu(move |m, _, _| {
                m.action_context(list_focus.clone())
                    .menu_with_icon(
                        tr!("New Folder…"),
                        glyph(L::FolderPlus, c),
                        Box::new(NewFolder),
                    )
                    .menu_with_icon(tr!("New File…"), glyph(L::FilePlus, c), Box::new(NewFile))
                    .separator()
                    .menu_with_icon(
                        tr!("Open in Editor"),
                        glyph(L::CodeXml, c),
                        Box::new(OpenEditor),
                    )
                    .menu_with_icon(
                        tr!("Open in Terminal"),
                        glyph(L::SquareTerminal, c),
                        Box::new(OpenTerminal),
                    )
                    .separator()
                    .menu_with_icon(tr!("Undo"), glyph(L::Undo2, c), Box::new(UndoItems))
                    .menu_with_icon(
                        tr!("Paste"),
                        glyph(L::ClipboardPaste, c),
                        Box::new(PasteItems),
                    )
                    .menu_with_icon(
                        tr!("Copy Folder Path"),
                        glyph(L::Link, c),
                        Box::new(CopyPath),
                    )
                    .separator()
                    .menu_with_icon(
                        tr!("Select All"),
                        glyph(L::ListChecks, c),
                        Box::new(SelectItems),
                    )
                    .menu_with_icon(tr!("Refresh"), glyph(L::RefreshCw, c), Box::new(Reload))
                    .menu_with_icon(
                        tr!("Calculate Folder Sizes"),
                        glyph(L::ChartPie, c),
                        Box::new(MeasureFolders),
                    )
                    .separator()
                    .menu_with_icon(
                        tr!("Properties"),
                        glyph(L::Info, c),
                        Box::new(ShowProperties),
                    )
            })
    }
    fn toolbar(&self, c: Colors, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab();
        let mut crumbs = line()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .h(px(32.))
            .rounded_md()
            .px_1()
            .border_1()
            .border_color(c.line)
            .bg(c.bg);
        for (i, path) in tab
            .path
            .ancestors()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .enumerate()
        {
            let path = path.to_owned();
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .to_string();
            crumbs = crumbs
                .when(i > 0, |s| {
                    s.child(Icon::new(I::ChevronRight).size(px(13.)).text_color(c.low))
                })
                .child(
                    line()
                        .id(("crumb", i))
                        .map(|s| self.drop_target(s, path.clone(), c, cx))
                        .h(px(24.))
                        .min_w_0()
                        .rounded_sm()
                        .px_1()
                        .cursor_pointer()
                        .hover(move |s| s.bg(c.pick))
                        .child(div().truncate().child(name))
                        .on_click(
                            cx.listener(move |this, _, w, cx| this.navigate(path.clone(), w, cx)),
                        ),
                );
        }
        crumbs = crumbs.child(
            div()
                .id("edit")
                .flex_1()
                .min_w(px(15.))
                .h_full()
                .cursor_text()
                .on_click(cx.listener(|this, _, w, cx| this.edit(w, cx))),
        );
        line()
            .h(px(51.))
            .flex_shrink_0()
            .px(px(10.))
            .gap(px(4.))
            .border_b_1()
            .border_color(c.line)
            .child(
                tool(tr!("Back"), I::ArrowLeft, c)
                    .when(tab.back.is_empty(), |s| s.opacity(0.35))
                    .on_click(cx.listener(|this, _, w, cx| this.back(false, w, cx))),
            )
            .child(
                tool(tr!("Forward"), I::ArrowRight, c)
                    .when(tab.forward.is_empty(), |s| s.opacity(0.35))
                    .on_click(cx.listener(|this, _, w, cx| this.back(true, w, cx))),
            )
            .child(
                tool(tr!("Parent folder"), I::ArrowUp, c)
                    .on_click(cx.listener(|this, _, w, cx| this.up(w, cx))),
            )
            .child(
                tool(tr!("Refresh"), I::RefreshCw, c)
                    .mr_1()
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(if self.editing {
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.address))
                    .into_any_element()
            } else {
                crumbs.into_any_element()
            })
            .child(
                div().ml_1().w(px(200.)).child(
                    Input::new(&self.filter)
                        .prefix(Icon::new(I::Search).small())
                        .cleanable(true),
                ),
            )
            .child(
                tool(tr!("Search subfolders"), L::FolderTree, c)
                    .when(tab.scope == Scope::Names, |s| {
                        s.bg(c.pick).text_color(c.ink)
                    })
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_scope(Scope::Names, w, cx))),
            )
            .child(
                tool(
                    tr!("Search in files, except those Git ignores"),
                    L::TextSearch,
                    c,
                )
                .when(tab.scope == Scope::Contents, |s| {
                    s.bg(c.pick).text_color(c.ink)
                })
                .on_click(cx.listener(|this, _, w, cx| this.toggle_scope(Scope::Contents, w, cx))),
            )
    }
    fn tab_bar(&self, c: Colors, dark: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let mut tabs = line().id("tabs").overflow_x_scroll().min_w_0().gap_1();
        let other = self.split.as_ref().map(|split| split.other);
        for (i, page) in self.tabs.iter().enumerate() {
            let path = &page.tab.path;
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .to_string();
            tabs = tabs.child(
                line()
                    .id(("tab", i))
                    .map(|s| self.drop_target(s, path.clone(), c, cx))
                    .gap_2()
                    .px_2()
                    .h(px(31.))
                    .w(px(155.))
                    .flex_shrink_0()
                    .rounded_md()
                    .cursor_pointer()
                    .when(i == self.active, |s| s.bg(c.bg).shadow_sm())
                    .when(i != self.active, |s| s.hover(move |s| s.bg(c.hover)))
                    .when(other == Some(i), |s| s.bg(c.hover))
                    .child(folder(1.))
                    .child(div().flex_1().truncate().child(name))
                    .child(
                        line()
                            .id(("close", i))
                            .size(px(18.))
                            .rounded_sm()
                            .justify_center()
                            .hover(move |s| s.bg(c.pick))
                            .child(Icon::new(I::Close).size(px(12.)))
                            .on_click(cx.listener(move |this, _, w, cx| {
                                cx.stop_propagation();
                                this.close_tab(i, w, cx);
                            })),
                    )
                    .on_click(cx.listener(move |this, _, w, cx| {
                        this.activate(i, w, cx);
                    })),
            );
        }
        let bar =
            line()
                .w_full()
                .min_w_0()
                .h(px(45.))
                .flex_shrink_0()
                .px(px(10.))
                .gap_1()
                .bg(c.chrome)
                .child(tabs)
                .child(
                    tool(tr!("New tab"), I::Plus, c)
                        .on_click(cx.listener(|this, _, w, cx| this.new_tab(w, cx))),
                )
                .child(div().flex_1())
                .child(tool(tr!("New folder"), L::FolderPlus, c).on_click(
                    cx.listener(|this, _, w, cx| this.begin_name(NameAction::Folder, w, cx)),
                ))
                .child(
                    tool(tr!("Copy path"), I::Copy, c)
                        .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                )
                .child(
                    tool(
                        tr!("Toggle hidden files"),
                        if self.hidden { I::Eye } else { I::EyeOff },
                        c,
                    )
                    .when(self.hidden, |s| s.text_color(c.ink))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_hidden(cx))),
                )
                .child(
                    tool(
                        if self.grid {
                            tr!("Show as list")
                        } else {
                            tr!("Show as grid")
                        },
                        if self.grid { L::List } else { L::LayoutGrid },
                        c,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_grid(cx))),
                )
                .child(
                    tool(tr!("Two panes"), L::Columns2, c)
                        .when(self.split.is_some(), |s| s.text_color(c.ink))
                        .on_click(cx.listener(|this, _, w, cx| this.toggle_split(w, cx))),
                )
                .child(
                    tool(tr!("Change theme"), if dark { I::Sun } else { I::Moon }, c)
                        .on_click(cx.listener(|this, _, w, cx| this.theme(w, cx))),
                );
        gpui_kit::component::TitleBar::new()
            .h(px(46.))
            .pl(px(80.))
            .bg(c.chrome)
            .border_color(c.line)
            .child(bar)
    }
}
impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rectangle = self.preview_marquee(window);
        self.update_landing(window, cx);
        let view = f32::from(window.viewport_size().width);
        let panes = self.panes().len();
        self.fitted = widths::fit(self.widths, view, panes, SCROLLBAR);
        let list = (view - self.fitted[SIDEBAR]) / panes as f32 - SCROLLBAR;
        self.name_width = list - self.fitted[..SIDEBAR].iter().sum::<f32>();
        if self
            .cut
            .as_ref()
            .is_some_and(|(seq, _)| *seq != clipboard::sequence())
        {
            self.cut = None;
        }
        self.cells = marquee::Cells::new(self.grid, list);
        let side = if self.grid { TILE_PICTURE } else { ICON };
        let side = (side * window.scale_factor()).round() as u32;
        self.thumbs.get_mut().resize(side);
        let dark = Theme::global(cx).is_dark();
        let c = Colors::new(dark);
        let tab = self.tab();
        let count = tab.visible.len();
        let panes: Vec<_> = self
            .panes()
            .into_iter()
            .map(|at| self.pane(at, rectangle, c, cx).into_any_element())
            .collect();
        let details = div()
            .id("details")
            .track_focus(&self.focus)
            // Shortcuts must not reach the list behind an open panel.
            .when(
                self.info.is_none()
                    && self.preview.is_none()
                    && self.jump.is_none()
                    && self.batch.is_none()
                    && !self.converter.open(),
                |s| s.key_context("FileList"),
            )
            .on_action(cx.listener(|this, _: &ConvertItems, _, cx| this.begin_convert(cx)))
            .on_action(cx.listener(|this, _: &CompressItems, _, cx| this.compress(cx)))
            .on_action(cx.listener(|this, _: &ExtractItem, _, cx| this.extract(cx)))
            .on_action(cx.listener(|this, _: &PreviewItem, w, cx| this.press_space(w, cx)))
            .on_action(cx.listener(|this, _: &OpenWith, _, cx| this.launch(system::open_with, cx)))
            .on_action(cx.listener(|this, _: &OpenTerminal, _, cx| {
                this.launch(system::open_in_terminal, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenEditor, _, cx| this.launch(system::open_in_editor, cx)),
            )
            .on_action(cx.listener(|this, _: &MeasureFolders, _, cx| this.measure_folders(cx)))
            .on_action(cx.listener(|this, _: &ShowProperties, _, cx| this.show_properties(cx)))
            .on_action(cx.listener(|this, _: &OpenItem, w, cx| this.open(w, cx)))
            .on_action(cx.listener(|this, _: &ShowContents, w, cx| this.show_contents(w, cx)))
            .on_action(cx.listener(|this, _: &ShowInFolder, w, cx| this.show_in_folder(w, cx)))
            .on_action(cx.listener(|this, _: &OpenTab, w, cx| {
                if let Some(path) = this.selected_place() {
                    this.open_tab(path, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &AddFavorite, _, cx| {
                let folder = this.selected_place();
                this.add_favorites(folder, cx);
            }))
            .on_action(cx.listener(|this, _: &Reveal, _, cx| {
                if let Some(path) = this.tab().selected.first() {
                    cx.reveal_path(path);
                }
            }))
            .on_action(cx.listener(|this, _: &PasteInto, w, cx| {
                if let Some(path) = this.selected_place() {
                    this.paste(path, w, cx);
                }
            }))
            .on_action(
                cx.listener(|this, _: &NewFile, _w, cx| this.begin_name(NameAction::File, _w, cx)),
            )
            .on_action(cx.listener(|this, _: &CutItems, _w, cx| this.copy_items(true, cx)))
            .on_action(
                cx.listener(|this, _: &PasteItems, w, cx| {
                    this.paste(this.tab().path.clone(), w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CopyItems, _w, cx| this.copy_items(false, cx)))
            .on_action(cx.listener(|this, _: &TrashItems, w, cx| this.trash(w, cx)))
            .on_action(cx.listener(|this, _: &RenameItem, w, cx| this.rename_selected(w, cx)))
            .on_action(
                cx.listener(|this, _: &SwitchPane, w, cx| match &this.split {
                    Some(split) => this.activate(split.other, w, cx),
                    None => cx.propagate(),
                }),
            )
            .on_action(cx.listener(|this, _: &UndoItems, _, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &SelectItems, _, cx| {
                this.current().select_all();
                cx.notify();
            }))
            .flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .children(panes);
        let marked = self.marked_count();
        let status = self
            .message
            .clone()
            .or_else(|| tab.error.clone())
            .unwrap_or_else(|| {
                let mut parts = vec![match &tab.search {
                    Some(search) => search_status(count, search),
                    None => lang::count(count as u64, Noun::Item),
                }];
                if tab.loading {
                    parts.push(tr!("Loading…").into());
                }
                if let Some(sizes) = &tab.sizes {
                    parts.push(if sizes.running {
                        let done = sizes.found.len();
                        tr!("Measuring folders, {} of {}", done, sizes.total)
                    } else {
                        let sizes = tab.rows().iter().filter_map(|entry| entry.size);
                        tr!("{} in total", files::bytes(sizes.sum()))
                    });
                }
                if marked > 0 {
                    parts.push(tr!("{} selected", marked));
                }
                parts.join("   ·   ")
            });
        div()
            .key_context("Browser")
            .on_mouse_move(cx.listener(|this, e, w, cx| {
                if !this.move_grip(e, cx) {
                    this.move_marquee(e, w, cx);
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| this.end_resize(cx)))
            .on_drag_move(cx.listener(Self::drag_moved))
            .on_drag_move(cx.listener(Self::external_drag_moved))
            .on_modifiers_changed(cx.listener(|this, _, _, cx| {
                if this.drag.is_some() {
                    cx.notify();
                }
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(c.bg)
            .text_color(c.fg)
            .text_size(px(13.))
            .on_action(cx.listener(|this, _: &Quit, w, cx| {
                if this.may_quit(w, cx) {
                    cx.quit();
                }
            }))
            .on_action(
                cx.listener(|this, _: &NewFolder, w, cx| {
                    this.begin_name(NameAction::Folder, w, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &Address, w, cx| this.edit(w, cx)))
            .on_action(cx.listener(|this, _: &JumpTo, w, cx| this.begin_jump(w, cx)))
            .on_action(cx.listener(|this, _: &Filter, w, cx| {
                if this.naming.is_some() {
                    return;
                }
                this.filter.update(cx, |input, cx| {
                    input.focus(w, cx);
                    input.select_all(w, cx);
                })
            }))
            .on_action(cx.listener(|this, _: &SearchBelow, w, cx| {
                if this.naming.is_none() {
                    this.set_scope(Scope::Names, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SearchContents, w, cx| {
                if this.naming.is_none() {
                    this.set_scope(Scope::Contents, w, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleHidden, _, cx| this.toggle_hidden(cx)))
            .on_action(cx.listener(|this, _: &ToggleGrid, _, cx| this.toggle_grid(cx)))
            .on_action(cx.listener(|this, _: &ToggleSplit, w, cx| this.toggle_split(w, cx)))
            .on_action(cx.listener(|this, _: &ToggleTheme, w, cx| this.theme(w, cx)))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &Reload, _, cx| this.refresh(cx)))
            .on_action(cx.listener(|this, _: &GoUp, w, cx| this.up(w, cx)))
            .on_action(cx.listener(|this, _: &GoBack, w, cx| this.back(false, w, cx)))
            .on_action(cx.listener(|this, _: &GoForward, w, cx| this.back(true, w, cx)))
            .on_action(cx.listener(|this, _: &NewTab, w, cx| this.new_tab(w, cx)))
            .on_action(cx.listener(|this, _: &ReopenTab, w, cx| this.reopen_tab(w, cx)))
            .on_action(cx.listener(|this, _: &CloseTab, w, cx| this.close_tab(this.active, w, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, w, cx| {
                if this.info.is_some() {
                    if event.keystroke.key == "escape" {
                        this.close_properties(w, cx);
                    }
                    return;
                }
                if this.jump.is_some() {
                    this.jump_key(&event.keystroke.key, w, cx);
                    return;
                }
                if this.batch.is_some() {
                    if event.keystroke.key == "escape" {
                        this.end_batch(w, cx);
                    }
                    return;
                }
                if this.preview.is_some() {
                    this.preview_key(&event.keystroke.key, w, cx);
                    return;
                }
                if this.converter.open() {
                    this.converter_key(&event.keystroke.key, w, cx);
                    return;
                }
                if event.keystroke.key == "escape" {
                    if cx.stop_active_drag(w) {
                        cx.notify();
                        return;
                    }
                    if let Some(drag) = this.marquee.as_mut() {
                        drag.cancelled = true;
                        cx.notify();
                        return;
                    }
                    if this.cut.take().is_some() && !this.busy {
                        this.message = None;
                    }
                    if this.naming.is_some() {
                        this.message = None;
                        this.reset_view(w, cx);
                        return;
                    }
                    if this.focus.is_focused(w) {
                        this.current().select([]);
                    }
                    if !this.editing {
                        // Programmatic input edits do not emit InputEvent::Change.
                        this.set_filter(String::new(), cx);
                        this.filter.update(cx, |s, cx| s.set_value("", w, cx));
                    }
                    this.editing = false;
                    this.focus.focus(w, cx);
                    cx.notify();
                } else if this.focus.is_focused(w) {
                    match event.keystroke.key.as_str() {
                        key @ ("down" | "up" | "left" | "right" | "home" | "end") => {
                            this.step(key, event.keystroke.modifiers.shift, cx)
                        }
                        "enter" => this.open(w, cx),
                        "backspace" => this.up(w, cx),
                        _ => {
                            let m = event.keystroke.modifiers;
                            if let Some(text) = &event.keystroke.key_char
                                && !m.platform
                                && (!m.control || m.alt)
                            {
                                this.type_to_select(text, cx);
                            }
                        }
                    }
                }
            }))
            .child(self.tab_bar(c, dark, cx))
            .child(if self.naming.is_some() {
                self.name_bar(c, cx).into_any_element()
            } else {
                self.toolbar(c, cx).into_any_element()
            })
            .child(
                line()
                    .flex_1()
                    .min_h_0()
                    .child(self.sidebar(c, cx))
                    .child(details),
            )
            .child(
                line()
                    .h(px(28.))
                    .flex_shrink_0()
                    .bg(c.rail)
                    .px(px(14.))
                    .gap_3()
                    .text_size(px(12.))
                    .text_color(c.low)
                    .border_t_1()
                    .border_color(c.line)
                    .when(self.update.is_some() || self.restarting, |s| {
                        s.child(
                            line()
                                .id("update")
                                .cursor_pointer()
                                .text_color(c.ink)
                                .child(if self.restarting {
                                    tr!("Restarting…")
                                } else if self.converter.running() || self.converter.open() {
                                    tr!("Waiting for the conversion…")
                                } else if self.busy
                                    || self.naming.is_some()
                                    || self.editing
                                    || self.tabs.iter().any(|t| t.tab.loading)
                                {
                                    tr!("Waiting for tabs…")
                                } else {
                                    tr!("Restart and Update")
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.restart(cx))),
                        )
                    })
                    .when(self.updating.load(Ordering::Relaxed) != update::IDLE, |s| {
                        let percent = self.updating.load(Ordering::Relaxed).min(100);
                        s.child(
                            div()
                                .flex_shrink_0()
                                .text_color(c.ink)
                                .child(tr!("Downloading update {}%", percent)),
                        )
                    })
                    .child(div().truncate().child(status))
                    .when(
                        self.undo_offer.is_some() && self.undo_offer == self.message,
                        |s| {
                            s.child(
                                line()
                                    .id("undo")
                                    .flex_shrink_0()
                                    .cursor_pointer()
                                    .text_color(c.ink)
                                    .child(tr!("Undo"))
                                    .on_click(cx.listener(|this, _, w, cx| {
                                        this.focus.focus(w, cx);
                                        this.undo(cx)
                                    })),
                            )
                        },
                    )
                    .when_some(self.transfer.clone(), |s, control| {
                        s.when_some(control.fraction(), |s, fraction| {
                            let [copied, total] = [&control.copied, &control.total]
                                .map(|n| files::bytes(n.load(Ordering::Relaxed)));
                            s.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(140.))
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(c.line)
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded_full()
                                            .bg(c.ink)
                                            .w(relative(fraction)),
                                    ),
                            )
                            .child(div().flex_shrink_0().child(tr!(
                                "{}% · {} of {}",
                                format!("{:.0}", fraction * 100.),
                                copied,
                                total
                            )))
                        })
                        .child(
                            line()
                                .id("cancel-transfer")
                                .text_color(c.ink)
                                .cursor_pointer()
                                .child(tr!("Cancel"))
                                .on_click(move |_, _, _| {
                                    control.cancel.store(true, Ordering::Relaxed)
                                }),
                        )
                    })
                    .children(self.converter_chip(c, cx))
                    .child(div().flex_1())
                    .when_some(
                        self.repo(self.active)
                            .filter(|repo| !repo.branch.is_empty()),
                        |s, repo| {
                            s.child(
                                line()
                                    .flex_shrink_0()
                                    .max_w(px(220.))
                                    .gap_1()
                                    .child(Icon::new(L::GitBranch).size(px(12.)))
                                    .child(div().truncate().child(repo.branch.clone())),
                            )
                        },
                    )
                    .child(
                        div()
                            .truncate()
                            .child(tab.path.to_string_lossy().to_string()),
                    ),
            )
            .children(
                self.info
                    .as_ref()
                    .map(|info| self.properties_panel(info, c, cx)),
            )
            .children(
                self.preview
                    .as_ref()
                    .map(|open| self.preview_panel(open, c, window, cx)),
            )
            .children(self.jump.as_ref().map(|jump| self.jump_panel(jump, c, cx)))
            .children(
                self.batch
                    .as_ref()
                    .map(|batch| self.batch_panel(batch, c, cx)),
            )
            .children(self.converter_panel(c, cx))
    }
}
