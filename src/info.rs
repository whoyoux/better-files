//! The Properties panel.
use super::*;
use gpui_kit::{component::IconName, prelude::FluentBuilder};
use properties::Totals;
use view::{Colors, line, tool};

pub(super) struct Info {
    rows: Vec<(&'static str, String)>,
    totals: Arc<Totals>,
    measuring: bool,
}

impl Drop for Info {
    fn drop(&mut self) {
        self.totals.cancel.store(true, Ordering::Relaxed);
    }
}

impl Browser {
    pub(super) fn show_properties(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let paths: Vec<_> = if tab.selected.is_empty() {
            vec![tab.path.clone()]
        } else {
            tab.selected.iter().cloned().collect()
        };
        let totals = Arc::<Totals>::default();
        let read = cx.background_executor().spawn({
            let paths = paths.clone();
            async move { properties::read(&paths) }
        });
        cx.spawn(async move |weak, cx| {
            let read = read.await;
            let shown = weak.update(cx, |this, cx| {
                cx.notify();
                match read {
                    Ok(found) => {
                        this.info = Some(Info {
                            rows: found.rows,
                            totals: totals.clone(),
                            measuring: true,
                        });
                        true
                    }
                    Err(error) => {
                        this.message = Some(format!("{error:#}"));
                        false
                    }
                }
            });
            if !shown.unwrap_or(false) {
                return;
            }
            let (done, finished) = async_channel::bounded::<()>(1);
            cx.background_executor()
                .spawn({
                    let totals = totals.clone();
                    async move {
                        properties::measure(&paths, &totals);
                        drop(done);
                    }
                })
                .detach();
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
                let measuring = !finished.is_closed();
                let open = weak.update(cx, |this, cx| {
                    // Closed, or replaced by another item's panel.
                    let Some(info) = this
                        .info
                        .as_mut()
                        .filter(|info| Arc::ptr_eq(&info.totals, &totals))
                    else {
                        return false;
                    };
                    info.measuring = measuring;
                    cx.notify();
                    true
                });
                if !measuring || !open.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn close_properties(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.info = None;
        self.focus.focus(w, cx);
        cx.notify();
    }

    pub(super) fn properties_panel(
        &self,
        info: &Info,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let row = |label: &'static str, value: String| {
            div()
                .flex()
                .py(px(5.))
                .child(
                    div()
                        .w(px(104.))
                        .flex_shrink_0()
                        .text_color(c.low)
                        .child(lang::t(label)),
                )
                .child(div().flex_1().min_w_0().child(value))
        };
        let [bytes, files, folders, unreadable] = [
            &info.totals.bytes,
            &info.totals.files,
            &info.totals.folders,
            &info.totals.unreadable,
        ]
        .map(|n| n.load(Ordering::Relaxed));
        let has_size = info.rows.iter().any(|(label, _)| *label == "Size");
        let panel = div()
            .id("properties")
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .w(px(440.))
            .max_h_full()
            .overflow_y_scroll()
            .p_4()
            .rounded_lg()
            .shadow_xl()
            .bg(c.bg)
            .border_1()
            .border_color(c.line)
            .child(
                line()
                    .mb_2()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tr!("Properties")),
                    )
                    .child(
                        tool(tr!("Close"), IconName::Close, c)
                            .on_click(cx.listener(|this, _, w, cx| this.close_properties(w, cx))),
                    ),
            )
            .children(
                info.rows
                    .iter()
                    .map(|(label, value)| row(label, value.clone())),
            )
            .when(!has_size, |s| {
                let more = if info.measuring {
                    tr!("  Counting…")
                } else {
                    ""
                };
                s.child(row("Size", format!("{}{more}", files::bytes(bytes))))
                    .child(row(
                        "Contains",
                        format!(
                            "{}, {}",
                            lang::count(files, lang::Noun::File),
                            lang::count(folders, lang::Noun::Folder)
                        ),
                    ))
                    .when(unreadable > 0, |s| {
                        s.child(row(
                            "Not readable",
                            lang::count(unreadable, lang::Noun::Item),
                        ))
                    })
            });
        div()
            .id("properties-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .p_8()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x00000055))
            .on_click(cx.listener(|this, _, w, cx| this.close_properties(w, cx)))
            .child(panel)
    }
}
