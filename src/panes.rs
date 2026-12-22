//! Two tabs side by side. Everything outside the lists belongs to the active one.
use super::*;

pub(super) struct Split {
    /// The visible tab that is not active.
    pub(super) other: usize,
    /// The active tab is on the right.
    pub(super) right: bool,
}

/// Where the split goes when a tab closes. None ends it.
fn without(split: Split, active: usize, closed: usize) -> Option<Split> {
    (closed != split.other && closed != active).then(|| Split {
        other: split.other - usize::from(split.other > closed),
        ..split
    })
}

impl Browser {
    /// Visible tabs from left to right.
    pub(super) fn panes(&self) -> Vec<usize> {
        match &self.split {
            None => vec![self.active],
            Some(split) if split.right => vec![split.other, self.active],
            Some(split) => vec![self.active, split.other],
        }
    }

    pub(super) fn toggle_split(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.split.take().is_none() {
            let recent = self.previous.filter(|&tab| tab != self.active);
            let neighbor = (0..self.tabs.len()).rfind(|&tab| tab != self.active);
            let other = recent.or(neighbor).unwrap_or_else(|| {
                let page = Page::new(self.tab().path.clone());
                self.tabs.push(page);
                self.reload_page(self.tabs.len() - 1, cx);
                self.tabs.len() - 1
            });
            self.split = Some(Split {
                other,
                right: false,
            });
        }
        self.reset_view(w, cx);
    }

    /// Show a tab in the active pane, or move to the other pane if it is there.
    pub(super) fn activate(&mut self, tab: usize, w: &mut Window, cx: &mut Context<Self>) {
        if tab != self.active {
            match &mut self.split {
                Some(split) if split.other == tab => {
                    split.other = self.active;
                    split.right = !split.right;
                }
                _ => self.previous = Some(self.active),
            }
            self.active = tab;
        }
        self.reset_view(w, cx);
    }

    pub(super) fn split_without(&mut self, closed: usize) {
        if let Some(split) = self.split.take() {
            // The pane that stays open becomes the active one.
            if closed == self.active {
                self.previous = Some(split.other);
            }
            self.split = without(split, self.active, closed);
        }
    }
}
