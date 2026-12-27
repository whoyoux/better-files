//! Column and sidebar widths the user can drag.
use super::*;

/// Modified, Type, Size, sidebar.
pub(super) type Widths = [f32; 4];
pub(super) const DEFAULT: Widths = [166., 100., 102., 182.];
/// The default before apps had their own kind, too narrow for its name.
const OLD_DEFAULT: Widths = [166., 88., 102., 182.];
pub(super) const SIDEBAR: usize = 3;
const MIN: Widths = [70., 60., 60., 140.];
const NAME: f32 = 160.;

pub(super) struct Resize {
    index: usize,
    from: Pixels,
    width: f32,
}

/// Any change of appearance saves the widths too, even ones the user never touched.
pub(super) fn initial(saved: Option<Widths>) -> Widths {
    saved
        .filter(|widths| *widths != OLD_DEFAULT)
        .unwrap_or(DEFAULT)
}

/// Fit saved widths into the window so the Name column never disappears.
pub(super) fn fit(mut widths: Widths, window: f32, panes: usize, scrollbar: f32) -> Widths {
    for (width, min) in widths.iter_mut().zip(MIN) {
        *width = if width.is_finite() {
            width.clamp(min, 600.)
        } else {
            min
        };
    }
    widths[SIDEBAR] = widths[SIDEBAR].min((window * 0.45).max(MIN[SIDEBAR]));
    let room = (window - widths[SIDEBAR]) / panes as f32 - scrollbar - NAME;
    let columns: f32 = widths[..SIDEBAR].iter().sum();
    if columns > room {
        for width in &mut widths[..SIDEBAR] {
            *width *= (room / columns).max(0.3);
        }
    }
    widths
}

impl Browser {
    pub(super) fn grip(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let grip = div()
            .id(("grip", index))
            .absolute()
            .top_0()
            .bottom_0()
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.resize = Some(Resize {
                        index,
                        from: e.position.x,
                        width: this.fitted[index],
                    });
                }),
            );
        if index == SIDEBAR {
            grip.right_0().w(px(5.))
        } else {
            grip.left_0().w(px(9.))
        }
    }

    /// Returns whether the pointer was resizing something.
    pub(super) fn move_grip(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some(resize) = &self.resize else {
            return false;
        };
        if !e.dragging() {
            self.end_resize(cx);
            return true;
        }
        let delta = f32::from(e.position.x - resize.from);
        // Columns hang off the right edge, so their left edge moves the other way.
        let wanted = if resize.index == SIDEBAR {
            resize.width + delta
        } else {
            resize.width - delta
        };
        let index = resize.index;
        let spare = if index == SIDEBAR {
            f32::MAX
        } else {
            // Take room from Name only.
            self.fitted[index] + (self.name_width - NAME).max(0.)
        };
        self.widths = self.fitted;
        self.widths[index] = wanted.min(spare).clamp(MIN[index], 600.);
        cx.notify();
        true
    }

    pub(super) fn end_resize(&mut self, cx: &mut Context<Self>) {
        if self.resize.take().is_some() {
            self.save_appearance(Theme::global(cx).is_dark(), cx);
            cx.notify();
        }
    }
}

#[core::prelude::v1::test]
fn untouched_old_widths_become_the_new_default() {
    assert_eq!(initial(None), DEFAULT);
    assert_eq!(initial(Some(OLD_DEFAULT)), DEFAULT);
    let chosen = [166., 88., 140., 182.];
    assert_eq!(initial(Some(chosen)), chosen);
}
