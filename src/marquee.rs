use super::*;
use std::ops::Range;

pub(super) const ROW_HEIGHT: f32 = 36.;

/// How items are laid out. A list is a single column.
#[derive(Clone, Copy)]
pub(super) struct Cells {
    pub(super) columns: usize,
    pub(super) width: f32,
    pub(super) height: f32,
}

impl Cells {
    pub(super) fn new(grid: bool, room: f32) -> Self {
        let (columns, height) = if grid {
            (((room / 120.) as usize).max(1), 128.)
        } else {
            (1, ROW_HEIGHT)
        };
        Self {
            columns,
            width: room / columns as f32,
            height,
        }
    }

    /// Rows or columns touched between two positions.
    fn span(a: Pixels, b: Pixels, size: f32, count: usize) -> Range<usize> {
        let first = (a.min(b) / px(size)).floor() as usize;
        let last = (a.max(b) / px(size)).ceil() as usize;
        first.min(count)..last.min(count)
    }
}

pub(super) struct Marquee {
    down: Point<Pixels>,
    /// Counted from the first item, so scrolling does not move it.
    start: Point<Pixels>,
    pointer: Point<Pixels>,
    extend: bool,
    pub(super) active: bool,
    pub(super) cancelled: bool,
    rows: Range<usize>,
    columns: Range<usize>,
    cells: Cells,
    count: usize,
}

impl Marquee {
    fn update(&mut self, end: Point<Pixels>, count: usize) {
        let Cells {
            columns,
            width,
            height,
        } = self.cells;
        self.count = count;
        self.rows = Cells::span(self.start.y, end.y, height, count.div_ceil(columns));
        self.columns = if columns == 1 {
            0..1
        } else {
            Cells::span(self.start.x, end.x, width, columns)
        };
    }

    fn contains(&self, item: usize) -> bool {
        let columns = self.cells.columns;
        self.rows.contains(&(item / columns)) && self.columns.contains(&(item % columns))
    }

    fn items(&self) -> impl Iterator<Item = usize> + use<> {
        let (columns, count) = (self.columns.clone(), self.count);
        let width = self.cells.columns;
        self.rows
            .clone()
            .flat_map(move |row| columns.clone().map(move |column| row * width + column))
            .filter(move |&item| item < count)
    }
}

impl Browser {
    fn list_scroll(&self) -> ScrollHandle {
        self.tabs[self.active].scroll.0.borrow().base_handle.clone()
    }

    pub(super) fn start_marquee(
        &mut self,
        e: &MouseDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(w, cx);
        if !self.busy {
            self.message = None;
        }
        let scroll = self.list_scroll();
        let m = e.modifiers;
        self.marquee = Some(Marquee {
            down: e.position,
            start: e.position - scroll.bounds().origin - point(px(0.), scroll.offset().y),
            pointer: e.position,
            extend: m.shift || if cfg!(windows) { m.control } else { m.platform },
            active: false,
            cancelled: false,
            rows: 0..0,
            columns: 0..0,
            cells: self.cells,
            count: 0,
        });
        cx.notify();
    }

    pub(super) fn move_marquee(
        &mut self,
        e: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.marquee.as_mut() else {
            return;
        };
        if !e.dragging() || cx.has_active_drag() {
            self.marquee = None;
        } else {
            drag.pointer = e.position;
            drag.active |= (e.position - drag.down).magnitude() > 4.;
        }
        cx.notify();
    }

    // Only the visible rows need painting. Build the final set of paths once, on release.
    pub(super) fn preview_marquee(&mut self, w: &mut Window) -> Option<Bounds<Pixels>> {
        let drag = self.marquee.as_mut().filter(|m| m.active && !m.cancelled)?;
        let page = &self.tabs[self.active];
        let count = page.tab.visible.len();
        let scroll = page.scroll.0.borrow().base_handle.clone();
        let bounds = scroll.bounds();
        let pointer = drag.pointer;
        let offset = scroll.offset();
        let y = pointer.y.clamp(bounds.top(), bounds.bottom());
        let delta =
            (y - bounds.top() - px(24.)).min(px(0.)) + (y - bounds.bottom() + px(24.)).max(px(0.));
        let next = (offset.y - delta * 0.45).clamp(-scroll.max_offset().y, px(0.));
        if next != offset.y {
            scroll.set_offset(point(offset.x, next));
            w.request_animation_frame();
        }
        let x = pointer.x.clamp(bounds.left(), bounds.right());
        let end = point(x, y) - bounds.origin - point(px(0.), next);
        drag.update(end, count);
        let start = (drag.start.y + bounds.top() + next).clamp(bounds.top(), bounds.bottom());
        Some(Bounds::from_corners(
            point(drag.down.x.min(x), start.min(y)),
            point(drag.down.x.max(x), start.max(y)),
        ))
    }

    pub(super) fn is_marked(&self, tab: usize, row: usize, selected: bool) -> bool {
        let marquee = self.marquee.as_ref().filter(|_| tab == self.active);
        match marquee.filter(|m| m.active && !m.cancelled) {
            Some(m) => m.contains(row) || (m.extend && selected),
            None => selected,
        }
    }

    pub(super) fn marked_count(&self) -> usize {
        let tab = self.tab();
        self.marquee
            .as_ref()
            .filter(|m| m.active && !m.cancelled)
            .map_or(tab.selected.len(), |m| {
                if m.extend {
                    tab.selected.len()
                        + m.items()
                            .filter(|&i| !tab.selected.contains(&tab.row(i).path))
                            .count()
                } else {
                    m.items().count()
                }
            })
    }

    pub(super) fn marquee_overlay(
        rectangle: Option<Bounds<Pixels>>,
        color: Rgba,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let weak = cx.weak_entity();
        canvas(
            |_, _, _| (),
            move |_, _, w, _| {
                if let Some(bounds) = rectangle {
                    w.paint_quad(fill(bounds, color.alpha(0.15)));
                    w.paint_quad(outline(bounds, color, BorderStyle::Solid));
                }
                // Capture releases even outside the list. Let click handlers distinguish
                // an ordinary click from a completed drag before clearing the gesture.
                w.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() && e.button == MouseButton::Left {
                        let weak = weak.clone();
                        let position = e.position;
                        cx.defer(move |cx| {
                            let _ = weak.update(cx, |this, cx| this.finish_marquee(position, cx));
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn finish_marquee(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(mut drag) = self.marquee.take().filter(|m| m.active && !m.cancelled) else {
            return;
        };
        let scroll = self.list_scroll();
        let bounds = scroll.bounds();
        let end = position.clamp(&bounds.origin, &bounds.bottom_right());
        drag.update(
            end - bounds.origin - point(px(0.), scroll.offset().y),
            self.tab().visible.len(),
        );
        let tab = self.current();
        let mut selected = if drag.extend {
            std::mem::take(&mut tab.selected)
        } else {
            Default::default()
        };
        selected.extend(drag.items().map(|row| tab.row(row).path.clone()));
        tab.select(selected);
        cx.notify();
    }
}
