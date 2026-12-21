use super::*;
use std::ops::Range;

pub(super) const ROW_HEIGHT: f32 = 36.;

pub(super) struct Marquee {
    down: Point<Pixels>,
    start_y: Pixels,
    pointer: Point<Pixels>,
    extend: bool,
    pub(super) active: bool,
    pub(super) cancelled: bool,
    rows: Range<usize>,
}

impl Marquee {
    fn update_rows(&mut self, y: Pixels, top: Pixels, offset: Pixels, count: usize) {
        let end_y = y - top - offset;
        let first = (self.start_y.min(end_y) / px(ROW_HEIGHT)).floor() as usize;
        let last = (self.start_y.max(end_y) / px(ROW_HEIGHT)).ceil() as usize;
        self.rows = first.min(count)..last.min(count);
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
            start_y: e.position.y - scroll.bounds().top() - scroll.offset().y,
            pointer: e.position,
            extend: m.shift || if cfg!(windows) { m.control } else { m.platform },
            active: false,
            cancelled: false,
            rows: 0..0,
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
        drag.update_rows(y, bounds.top(), next, count);
        let start = (drag.start_y + bounds.top() + next).clamp(bounds.top(), bounds.bottom());
        let x = pointer.x.clamp(bounds.left(), bounds.right());
        Some(Bounds::from_corners(
            point(drag.down.x.min(x), start.min(y)),
            point(drag.down.x.max(x), start.max(y)),
        ))
    }

    pub(super) fn is_marked(&self, row: usize, selected: bool) -> bool {
        match self.marquee.as_ref().filter(|m| m.active && !m.cancelled) {
            Some(m) => m.rows.contains(&row) || (m.extend && selected),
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
                        + m.rows
                            .clone()
                            .filter(|&i| !tab.selected.contains(&tab.row(i).path))
                            .count()
                } else {
                    m.rows.len()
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
        drag.update_rows(
            position.y.clamp(bounds.top(), bounds.bottom()),
            bounds.top(),
            scroll.offset().y,
            self.tab().visible.len(),
        );
        let tab = self.current();
        let mut selected = if drag.extend {
            std::mem::take(&mut tab.selected)
        } else {
            Default::default()
        };
        selected.extend(drag.rows.map(|row| tab.row(row).path.clone()));
        tab.select(selected);
        cx.notify();
    }
}
