use super::*;
use gpui_kit::assets::IconName as L;
use gpui_kit::{
    component::{Icon, IconName},
    prelude::FluentBuilder,
};
use std::{cell::OnceCell, collections::BTreeSet, path::Path};
use view::{Colors, folder, line};

/// The value GPUI carries. The paths resolve when the pointer starts moving.
pub(super) struct DraggedFiles(pub(super) OnceCell<FileDragPaths>);

pub(super) struct Drag {
    /// Empty for files arriving from another app.
    paths: BTreeSet<PathBuf>,
    over: Option<PathBuf>,
    /// Some of the items can become favorites.
    pub(super) folders: bool,
    /// The pointer is where a drop adds favorites.
    pub(super) favorite: bool,
}

fn copying(w: &Window) -> bool {
    let m = w.modifiers();
    m.alt
}

/// Dropping a folder into itself, or moving items to where they already are, does nothing.
fn accepts(paths: &BTreeSet<PathBuf>, folder: &Path, copy: bool) -> bool {
    !folder.ancestors().any(|p| paths.contains(p))
        && (copy || paths.is_empty() || paths.iter().any(|p| p.parent() != Some(folder)))
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

impl Browser {
    /// Runs in the capture phase, so the innermost target can set `over` afterwards.
    pub(super) fn drag_moved(
        &mut self,
        e: &DragMoveEvent<DraggedFiles>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &mut self.drag {
            Some(drag) if !drag.paths.is_empty() => {
                drag.over = None;
                drag.favorite = false;
            }
            _ => {
                let files = e.drag(cx).0.get();
                let folders = files.is_some_and(|files| {
                    let mut entries = files.entries().iter();
                    entries.any(|(path, folder)| {
                        *folder && !files::is_app(path, true) && !self.favorites.contains(path)
                    })
                });
                self.drag = Some(Drag {
                    paths: files
                        .into_iter()
                        .flat_map(|f| f.entries().iter().map(|(path, _)| path.clone()))
                        .collect(),
                    over: None,
                    folders,
                    favorite: false,
                });
            }
        }
        cx.notify();
    }

    pub(super) fn external_drag_moved(
        &mut self,
        _: &DragMoveEvent<ExternalPaths>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drag = Some(Drag {
            paths: BTreeSet::new(),
            over: None,
            folders: true,
            favorite: false,
        });
        cx.notify();
    }

    /// The one folder that would receive the files if the pointer were released now.
    pub(super) fn update_landing(&mut self, w: &Window, cx: &App) {
        if !cx.has_active_drag() {
            self.drag = None;
        }
        self.landing = self
            .drag
            .as_ref()
            .filter(|_| !self.busy && !self.restarting)
            .and_then(|drag| {
                let over = drag.over.as_ref()?;
                accepts(&drag.paths, over, copying(w)).then(|| over.clone())
            });
    }

    pub(super) fn is_dragged(&self, path: &Path) -> bool {
        self.drag.as_ref().is_some_and(|d| d.paths.contains(path))
    }

    pub(super) fn drop_target(
        &self,
        element: Stateful<Div>,
        path: PathBuf,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let over = path.clone();
        let incoming = path.clone();
        element
            .relative()
            .when(self.landing.as_ref() == Some(&path), |s| {
                s.child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_md()
                        .border_2()
                        .border_color(c.ink)
                        .bg(c.ink.alpha(0.16)),
                )
            })
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if cx.has_active_drag()
                    && let Some(drag) = &mut this.drag
                {
                    drag.over = Some(over.clone());
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(move |this, files: &DraggedFiles, w, cx| {
                cx.stop_propagation();
                this.drag = None;
                let Some(files) = files.0.get() else {
                    return;
                };
                let paths: BTreeSet<_> = files.entries().iter().map(|(p, _)| p.clone()).collect();
                let copy = copying(w);
                if accepts(&paths, &path, copy) {
                    this.transfer(paths.into_iter().collect(), path.clone(), !copy, w, cx);
                }
            }))
            .on_drop(cx.listener(move |this, files: &ExternalPaths, w, cx| {
                cx.stop_propagation();
                this.drag = None;
                this.transfer(files.paths().to_vec(), incoming.clone(), false, w, cx);
            }))
    }
}

/// Follows the pointer and says what is moving and where it would land.
pub(super) struct DragPreview {
    pub(super) browser: WeakEntity<Browser>,
    pub(super) label: String,
    pub(super) directory: bool,
    pub(super) app: bool,
    pub(super) count: usize,
    /// Pointer position within the dragged element, where GPUI anchors this view.
    pub(super) grab: Point<Pixels>,
}

impl Render for DragPreview {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        const WIDTH: f32 = 250.;
        const HEIGHT: f32 = 54.;
        let c = Colors::new(Theme::global(cx).is_dark());
        let (landing, busy, favorite) = self
            .browser
            .read_with(cx, |b, _| {
                let favorite = b.drag.as_ref().is_some_and(|drag| drag.favorite);
                (b.landing.clone(), b.busy, favorite)
            })
            .unwrap_or_default();
        let hint = match &landing {
            Some(path) if copying(w) => tr!("Copy to {}", folder_name(path)),
            Some(path) => tr!("Move to {}", folder_name(path)),
            None if favorite => tr!("Add to Favorites").into(),
            None if busy => tr!("Wait for the current operation").into(),
            None => tr!("Drop on a folder").into(),
        };
        // Stay clear of the name under the pointer, and inside the window.
        let (mouse, view) = (w.mouse_position(), w.viewport_size());
        let x = if mouse.x + px(WIDTH + 20.) > view.width {
            px(-WIDTH - 12.)
        } else {
            px(16.)
        };
        let y = if mouse.y + px(HEIGHT + 24.) > view.height {
            px(-HEIGHT - 12.)
        } else {
            px(20.)
        };
        div()
            .pl((self.grab.x + x).max(px(0.)))
            .pt((self.grab.y + y).max(px(0.)))
            .ml((self.grab.x + x).min(px(0.)))
            .mt((self.grab.y + y).min(px(0.)))
            .child(
                line()
                    .max_w(px(WIDTH))
                    .h(px(HEIGHT))
                    .px_3()
                    .gap_3()
                    .rounded_lg()
                    .shadow_lg()
                    .border_1()
                    .border_color(if landing.is_some() { c.ink } else { c.line })
                    .bg(c.bg)
                    .text_size(px(13.))
                    .text_color(c.fg)
                    .child(if self.count > 1 {
                        line()
                            .flex_shrink_0()
                            .justify_center()
                            .min_w(px(24.))
                            .h(px(24.))
                            .px_1()
                            .rounded_md()
                            .bg(c.ink)
                            .text_color(c.bg)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.count.to_string())
                            .into_any_element()
                    } else if self.directory && !self.app {
                        folder(1.).into_any_element()
                    } else {
                        let icon = if self.app {
                            Icon::new(L::AppWindow)
                        } else {
                            Icon::new(IconName::FileText)
                        };
                        icon.size(px(17.)).text_color(c.ink).into_any_element()
                    })
                    .child(
                        div()
                            .min_w_0()
                            .child(div().truncate().child(if self.count > 1 {
                                lang::count(self.count as u64, lang::Noun::Item)
                            } else {
                                self.label.clone()
                            }))
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(if landing.is_some() { c.ink } else { c.low })
                                    .when(landing.is_some(), |s| s.font_weight(FontWeight::MEDIUM))
                                    .child(hint),
                            ),
                    ),
            )
    }
}
