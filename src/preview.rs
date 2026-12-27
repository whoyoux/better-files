//! The preview panel, opened with Space.
use super::*;
use gpui_kit::{
    component::{
        IconName,
        input::{Editor, EditorState},
    },
    prelude::FluentBuilder,
};
use std::{io::Read, path::Path, time::Duration};
use view::{Colors, line, tool};

/// Text beyond this is left out.
const TEXT_LIMIT: usize = 1024 * 1024;
/// Laying out one endless line would freeze the window.
const LINE_LIMIT: usize = 10_000;
const MARGIN: f32 = 40.;
const HEADER: f32 = 46.;
/// In pixels. An app icon need not fill the panel.
const ICON: u32 = 512;

enum Loaded {
    Text { text: String, cut: bool },
    Picture(Arc<RenderImage>),
    Page(Arc<RenderImage>, usize),
    Note(String),
}

enum Shown {
    Loading,
    Text(Entity<EditorState>, bool),
    Picture(Arc<RenderImage>),
    Note(String),
}

pub(super) struct Preview {
    path: PathBuf,
    detail: String,
    shown: Shown,
    /// Current page and page count of a PDF.
    pages: Option<(usize, usize)>,
    /// Loading is announced only once it takes a noticeable time.
    slow: bool,
    serial: u64,
}

pub(super) fn frame(bitmap: image::RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![image::Frame::new(bitmap)]))
}

/// None if the bytes do not start with a UTF-16 mark.
pub(super) fn utf16(bytes: &[u8]) -> Option<String> {
    let decode = match bytes {
        [0xff, 0xfe, ..] => u16::from_le_bytes,
        [0xfe, 0xff, ..] => u16::from_be_bytes,
        _ => return None,
    };
    let units: Vec<_> = bytes[2..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| decode(*pair))
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// None if the bytes do not look like text.
fn text(mut bytes: Vec<u8>) -> Option<(String, bool)> {
    let mut cut = bytes.len() > TEXT_LIMIT;
    bytes.truncate(TEXT_LIMIT);
    let text = if let Some(text) = utf16(&bytes) {
        text
    } else if bytes.contains(&0) {
        return None;
    } else {
        let text = String::from_utf8_lossy(&bytes);
        // Older encodings lose a few letters; binary data loses far more.
        let lost = text.chars().filter(|c| *c == char::REPLACEMENT_CHARACTER);
        if lost.count() * 4 > text.chars().count() {
            return None;
        }
        text.trim_start_matches('\u{feff}').to_owned()
    };
    if text.lines().all(|line| line.len() <= LINE_LIMIT) {
        return Some((text, cut));
    }
    let mut short = String::new();
    for line in text.lines() {
        let end = line.floor_char_boundary(LINE_LIMIT);
        cut |= end < line.len();
        short.push_str(&line[..end]);
        short.push('\n');
    }
    Some((short, cut))
}

pub(super) fn svg(
    bytes: &[u8],
    room: (u32, u32),
    renderer: &SvgRenderer,
) -> Option<Arc<RenderImage>> {
    let natural = renderer.render_single_frame(bytes, 1.).ok()?.size(0);
    let [width, height] = [natural.width.0, natural.height.0].map(|side| side.max(1) as f32);
    let scale = (room.0 as f32 / width).min(room.1 as f32 / height);
    renderer.render_single_frame(bytes, scale).ok()
}

fn load(
    path: &Path,
    page: usize,
    room: (u32, u32),
    renderer: &SvgRenderer,
) -> anyhow::Result<Loaded> {
    let meta = std::fs::metadata(path)?;
    if files::is_app(path, meta.is_dir()) {
        let side = ICON.min(room.0).min(room.1);
        return Ok(match picture::icon(path, side) {
            Ok(image) => Loaded::Picture(frame(image)),
            Err(_) => Loaded::Note(tr!("No preview for this kind of file").into()),
        });
    }
    if meta.is_dir() {
        let count = std::fs::read_dir(path)?.count() as u64;
        let items = lang::count(count, lang::Noun::Item);
        return Ok(Loaded::Note(tr!("Folder · {}", items)));
    }
    // Reading a pipe or device could wait forever.
    if !meta.is_file() {
        return Ok(Loaded::Note(tr!("No preview for this kind of file").into()));
    }
    if meta.len() == 0 {
        return Ok(Loaded::Note(tr!("This file is empty").into()));
    }
    let mut bytes = Vec::new();
    let limit = TEXT_LIMIT as u64 + 1;
    std::fs::File::open(path)?
        .take(limit)
        .read_to_end(&mut bytes)?;
    if bytes.starts_with(b"%PDF") {
        let (image, count) = picture::pdf_page(path, page, room)?;
        return Ok(Loaded::Page(frame(image), count));
    }
    let is_svg = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
    if is_svg
        && meta.len() < limit
        && let Some(image) = svg(&bytes, room, renderer)
    {
        return Ok(Loaded::Picture(image));
    }
    if let Some((text, cut)) = text(bytes) {
        return Ok(Loaded::Text { text, cut });
    }
    Ok(match picture::thumbnail(path, room.0.max(room.1)) {
        Ok(image) => Loaded::Picture(frame(image)),
        Err(_) => Loaded::Note(tr!("No preview for this kind of file").into()),
    })
}

impl Browser {
    pub(super) fn press_space(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        // A space can also be part of a name being typed.
        if !self.typed.0.is_empty() && self.typed.1.elapsed() < Duration::from_secs(1) {
            self.type_to_select(" ", cx);
        } else {
            self.show_preview(0, w, cx);
        }
    }

    fn preview_room(w: &Window) -> Size<Pixels> {
        let view = w.viewport_size();
        size(
            (view.width - px(2. * MARGIN)).max(px(1.)),
            (view.height - px(2. * MARGIN + HEADER)).max(px(1.)),
        )
    }

    pub(super) fn show_preview(&mut self, page: usize, w: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab();
        let Some(row) = tab.cursor() else { return };
        let entry = tab.row(row);
        let path = entry.path.clone();
        let wanted = entry.hit.as_ref().and_then(|_| search::pattern(&tab.query));
        let detail = match entry.size {
            Some(size) => format!("{} · {}", lang::t(&entry.kind), files::bytes(size)),
            None => lang::t(&entry.kind).to_owned(),
        };
        self.serial += 1;
        let serial = self.serial;
        // Turning a page keeps the old one on screen until the new one is ready.
        let turning = self
            .preview
            .as_mut()
            .filter(|open| page > 0 || open.pages.is_some_and(|(page, _)| page > 0))
            .filter(|open| open.path == path);
        if let Some(open) = turning {
            open.serial = serial;
        } else {
            self.forget_preview(w, cx);
            self.preview = Some(Preview {
                path: path.clone(),
                detail,
                shown: Shown::Loading,
                pages: None,
                slow: false,
                serial,
            });
        }
        let scale = w.scale_factor();
        let room = Self::preview_room(w).map(|side| ((f32::from(side) * scale) as u32).min(4096));
        let renderer = cx.svg_renderer();
        let task = cx.background_executor().spawn({
            let path = path.clone();
            async move { load(&path, page, (room.width, room.height), &renderer) }
        });
        cx.spawn_in(w, async move |weak, cx| {
            let loaded = task.await;
            let _ = weak.update_in(cx, |this, w, cx| {
                let Some(open) = this.preview.as_mut().filter(|open| open.serial == serial) else {
                    return;
                };
                let old = std::mem::replace(
                    &mut open.shown,
                    match loaded {
                        Ok(Loaded::Text { text, cut }) => {
                            let language = path
                                .extension()
                                .or(path.file_name())
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned();
                            let found = wanted
                                .and_then(|wanted| wanted.find(text.as_bytes()))
                                .map(|found| found.range());
                            let editor = cx.new(|cx| {
                                let mut editor = EditorState::new(w, cx)
                                    .language(language)
                                    .line_number(true)
                                    .folding(false)
                                    .soft_wrap(true)
                                    .default_value(text);
                                if let Some(found) = found {
                                    editor.set_selected_range(found, cx);
                                }
                                editor
                            });
                            Shown::Text(editor, cut)
                        }
                        Ok(Loaded::Picture(image)) => Shown::Picture(image),
                        Ok(Loaded::Page(image, count)) => {
                            open.pages = Some((page, count));
                            Shown::Picture(image)
                        }
                        Ok(Loaded::Note(note)) => Shown::Note(note),
                        Err(error) => Shown::Note(format!("{error:#}")),
                    },
                );
                if let Shown::Picture(image) = old {
                    cx.drop_image(image, Some(w));
                }
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Some(open) = this.preview.as_mut().filter(|open| open.serial == serial) {
                    open.slow = true;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Frees the picture, which GPUI would otherwise keep in video memory.
    pub(super) fn forget_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(Preview {
            shown: Shown::Picture(image),
            ..
        }) = self.preview.take()
        {
            cx.drop_image(image, Some(w));
        }
    }

    pub(super) fn close_preview(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.forget_preview(w, cx);
        self.focus.focus(w, cx);
        cx.notify();
    }

    fn pages(&self) -> Option<(usize, usize)> {
        self.preview.as_ref().and_then(|open| open.pages)
    }

    fn turn_page(&mut self, back: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some((page, count)) = self.pages() else {
            return;
        };
        let next = if back {
            page.saturating_sub(1)
        } else {
            (page + 1).min(count - 1)
        };
        if next != page {
            self.show_preview(next, w, cx);
        }
    }

    pub(super) fn preview_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        match key {
            "escape" | "space" => self.close_preview(w, cx),
            // Otherwise the keys belong to the text.
            _ if !self.focus.is_focused(w) => {}
            "left" | "pageup" if self.pages().is_some() => self.turn_page(true, w, cx),
            "right" | "pagedown" if self.pages().is_some() => self.turn_page(false, w, cx),
            "up" | "down" | "left" | "right" => {
                let before = self.tab().cursor();
                self.step(key, false, cx);
                if self.tab().cursor() != before {
                    self.show_preview(0, w, cx);
                }
            }
            "enter" => {
                self.close_preview(w, cx);
                self.open(w, cx);
            }
            _ => {}
        }
    }

    pub(super) fn preview_panel(
        &self,
        open: &Preview,
        c: Colors,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let room = Self::preview_room(w);
        let name = open.path.file_name().unwrap_or(open.path.as_os_str());
        let note = |text: String| {
            line()
                .size_full()
                .justify_center()
                .text_color(c.low)
                .child(text)
                .into_any_element()
        };
        let body = match &open.shown {
            Shown::Loading if open.slow => note(tr!("Loading…").into()),
            Shown::Loading => div().into_any_element(),
            Shown::Note(text) => note(text.clone()),
            Shown::Text(editor, _) => Editor::new(editor)
                .readonly(true)
                .appearance(false)
                .bordered(false)
                .h(relative(1.))
                .into_any_element(),
            Shown::Picture(image) => {
                let pixels = image.size(0);
                let [width, height] = [pixels.width.0, pixels.height.0]
                    .map(|side| side.max(1) as f32 / w.scale_factor());
                let shrink = (f32::from(room.width) / width)
                    .min(f32::from(room.height) / height)
                    .min(1.);
                line()
                    .size_full()
                    .justify_center()
                    .child(
                        img(image.clone())
                            .w(px(width * shrink))
                            .h(px(height * shrink)),
                    )
                    .into_any_element()
            }
        };
        let cut = matches!(open.shown, Shown::Text(_, true));
        let header = line()
            .h(px(HEADER))
            .flex_shrink_0()
            .px_3()
            .gap_3()
            .border_b_1()
            .border_color(c.line)
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.to_string_lossy().into_owned()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(12.))
                    .text_color(c.low)
                    .child(if cut {
                        tr!("{} · Showing the beginning", open.detail)
                    } else {
                        open.detail.clone()
                    }),
            )
            .child(div().flex_1())
            .when_some(open.pages, |s, (page, count)| {
                s.child(
                    tool(tr!("Previous page"), IconName::ChevronLeft, c)
                        .when(page == 0, |s| s.opacity(0.35))
                        .on_click(cx.listener(|this, _, w, cx| this.turn_page(true, w, cx))),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .child(tr!("{} of {}", page + 1, count)),
                )
                .child(
                    tool(tr!("Next page"), IconName::ChevronRight, c)
                        .when(page + 1 == count, |s| s.opacity(0.35))
                        .on_click(cx.listener(|this, _, w, cx| this.turn_page(false, w, cx))),
                )
            })
            .child(
                line()
                    .id("preview-open")
                    .flex_shrink_0()
                    .cursor_pointer()
                    .text_color(c.ink)
                    .child(tr!("Open"))
                    .on_click(cx.listener(|this, _, w, cx| {
                        this.close_preview(w, cx);
                        this.open(w, cx);
                    })),
            )
            .child(
                tool(tr!("Close"), IconName::Close, c)
                    .on_click(cx.listener(|this, _, w, cx| this.close_preview(w, cx))),
            );
        let panel = div()
            .id("preview")
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded_lg()
            .shadow_xl()
            .bg(c.bg)
            .border_1()
            .border_color(c.line)
            .child(header)
            .child(div().flex_1().min_h_0().child(body));
        div()
            .id("preview-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .p(px(MARGIN))
            .bg(rgba(0x00000055))
            .on_click(cx.listener(|this, _, w, cx| this.close_preview(w, cx)))
            .child(panel)
    }
}
