//! The window for converting photos and videos, and the queue behind it.
use super::*;
use convert::{Media, Options, PhotoFormat, PhotoOptions, Progress, VideoFormat, VideoOptions};
use gpui_kit::{
    assets::IconName as L,
    component::{
        Disableable, Icon, IconName, Sizable,
        button::Button,
        menu::{DropdownMenu, PopupMenuItem},
        slider::{Slider, SliderEvent, SliderState},
    },
    prelude::FluentBuilder,
};
use lang::Noun;
use std::time::{Duration, Instant};
use view::{Colors, line, scrollbar, tool};

/// Encoding a photo takes one core, but whole pictures take memory.
const PHOTOS_AT_ONCE: usize = 4;
const ROW: f32 = 64.;

struct Source {
    entry: files::Entry,
    video: bool,
    /// None until it has been read.
    media: Option<Result<Media, String>>,
}

pub(super) struct Setup {
    sources: Vec<Source>,
    video: VideoOptions,
    photo: PhotoOptions,
    sliders: [Entity<SliderState>; 2],
    /// None saves each result beside its source.
    folder: Option<PathBuf>,
    /// Not every Windows computer can make H.265.
    hevc: bool,
}

impl Setup {
    /// Everything has been read, and something can be converted.
    fn ready(&self) -> bool {
        self.sources.iter().all(|source| source.media.is_some())
            && self.sources.iter().any(|s| matches!(s.media, Some(Ok(_))))
    }
}

enum State {
    Waiting,
    Running(Instant),
    Done { path: PathBuf, bytes: u64 },
    Failed(String),
    Canceled,
}

struct Task {
    entry: files::Entry,
    media: Option<Media>,
    options: Options,
    folder: Option<PathBuf>,
    progress: Arc<Progress>,
    state: State,
}

pub(super) struct Queue {
    tasks: Vec<Task>,
    /// Hidden means the window is minimized to the status bar.
    shown: bool,
    started: Instant,
    took: Option<Duration>,
    scroll: UniformListScrollHandle,
}

pub(super) struct Converter {
    setup: Option<Setup>,
    queue: Option<Queue>,
    /// The last choices, offered again next time.
    video: VideoOptions,
    photo: PhotoOptions,
    quitting: bool,
}

impl Default for Converter {
    fn default() -> Self {
        Self {
            setup: None,
            queue: None,
            video: VideoOptions {
                format: VideoFormat::H264,
                side: Some(1080),
                quality: 70,
                rate: None,
                audio: Some(160),
            },
            photo: PhotoOptions {
                format: PhotoFormat::Jpeg,
                side: None,
                quality: 80,
                metadata: true,
            },
            quitting: false,
        }
    }
}

impl Converter {
    /// Its window is open, so the file list must not get keys.
    pub(super) fn open(&self) -> bool {
        self.setup.is_some() || self.queue.as_ref().is_some_and(|queue| queue.shown)
    }

    /// Drops the results of a finished conversion, which Undo may be about to remove.
    pub(super) fn forget(&mut self) {
        if !self.running() {
            self.queue = None;
        }
    }

    pub(super) fn running(&self) -> bool {
        self.queue
            .as_ref()
            .is_some_and(|queue| queue.took.is_none())
    }
}

impl Task {
    fn video(&self) -> bool {
        matches!(self.options, Options::Video(_))
    }

    fn fraction(&self) -> f32 {
        match self.state {
            State::Waiting => 0.,
            State::Running(_) => self.progress.done.load(Ordering::Relaxed) as f32 / 1000.,
            _ => 1.,
        }
    }

    /// The final size, or the best guess so far.
    fn size(&self) -> Option<u64> {
        let guess = convert::estimate(self.media.as_ref()?, &self.options, &self.entry);
        match &self.state {
            State::Done { bytes, .. } => Some(*bytes),
            State::Failed(_) | State::Canceled => None,
            State::Running(_) if self.video() && self.fraction() > 0.1 => {
                let written = self.progress.written.load(Ordering::Relaxed) as f32;
                let projected = (written / self.fraction()) as u64;
                // Some formats write little until late, which would look far too good.
                if self.fraction() > 0.3 || projected > guess / 2 {
                    Some(projected)
                } else {
                    Some(guess)
                }
            }
            _ => Some(guess),
        }
    }

    fn status(&self) -> String {
        match &self.state {
            State::Waiting => tr!("Waiting").into(),
            State::Running(since) => {
                let done = self.fraction();
                let percent = format!("{:.0}%", done * 100.);
                let passed = since.elapsed();
                if self.video() && done > 0.02 && passed > Duration::from_secs(2) {
                    let left = passed.mul_f32((1. - done) / done);
                    tr!("{} · {} left", percent, clock(left))
                } else if self.video() {
                    percent
                } else {
                    tr!("Converting…").into()
                }
            }
            State::Done { .. } => tr!("Done").into(),
            State::Failed(error) => error.clone(),
            State::Canceled => tr!("Canceled").into(),
        }
    }
}

impl Queue {
    fn fraction(&self) -> f32 {
        // A minute of video counts as much as a hundred photos.
        let weight = |task: &Task| match &task.media {
            Some(Media::Video(video)) => (video.seconds as f32).max(1.),
            _ => 0.6,
        };
        let total: f32 = self.tasks.iter().map(weight).sum();
        let done: f32 = self.tasks.iter().map(|t| weight(t) * t.fraction()).sum();
        done / total.max(0.1)
    }

    fn count(&self, matches: impl Fn(&State) -> bool) -> usize {
        self.tasks.iter().filter(|t| matches(&t.state)).count()
    }

    fn done(&self) -> usize {
        self.count(|state| matches!(state, State::Done { .. }))
    }

    /// "Converting 2 of 3" or how it ended.
    fn title(&self) -> String {
        let total = self.tasks.len();
        match self.took {
            None => {
                let left = self.count(|s| matches!(s, State::Waiting | State::Running(_)));
                tr!("Converting {} of {}", total - left + 1, total)
            }
            Some(took) if self.done() == total => tr!("Finished in {}", clock(took)),
            Some(_) => tr!("Converted {} of {}", self.done(), total),
        }
    }

    /// Sizes of the finished files before and after.
    fn sizes(&self) -> (u64, u64) {
        self.tasks
            .iter()
            .fold((0, 0), |sum, task| match task.state {
                State::Done { bytes, .. } => (sum.0 + task.entry.size.unwrap_or(0), sum.1 + bytes),
                _ => sum,
            })
    }
}

/// "0:18" or "1:02:03".
fn clock(time: Duration) -> String {
    let seconds = time.as_secs_f32().round() as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// "−87%", only for a difference worth telling.
fn change(before: u64, after: u64) -> Option<String> {
    let percent = (after as f64 / before.max(1) as f64 - 1.) * 100.;
    match percent.round() {
        0. => None,
        less if less < 0. => Some(format!("−{:.0}%", -less)),
        more => Some(format!("+{more:.0}%")),
    }
}

fn green(c: Colors) -> Rgba {
    if c.bg.r > 0.5 {
        rgb(0x1b7f4b)
    } else {
        rgb(0x5fd39a)
    }
}

fn red(c: Colors) -> Rgba {
    if c.bg.r > 0.5 {
        rgb(0xc0392b)
    } else {
        rgb(0xff8a80)
    }
}

pub(super) fn bar(fraction: f32, color: Rgba, c: Colors) -> Div {
    div().h(px(5.)).rounded_full().bg(c.line).child(
        div()
            .h_full()
            .rounded_full()
            .bg(color)
            .w(relative(fraction.clamp(0., 1.))),
    )
}

fn button(label: &'static str, primary: bool, enabled: bool, c: Colors) -> Stateful<Div> {
    line()
        .id(label)
        .h(px(32.))
        .px_4()
        .rounded_md()
        .border_1()
        .border_color(if primary { c.ink } else { c.line })
        .when(primary, |s| {
            s.bg(c.ink)
                .text_color(c.bg)
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!enabled, |s| s.opacity(0.5))
        .when(enabled, |s| {
            s.cursor_pointer().hover(move |s| {
                if primary {
                    s.opacity(0.9)
                } else {
                    s.bg(c.hover)
                }
            })
        })
        .child(label)
}

fn setting(label: &'static str, control: impl IntoElement, c: Colors) -> Div {
    line()
        .h(px(32.))
        .mt_2()
        .child(
            div()
                .w(px(98.))
                .flex_shrink_0()
                .text_color(c.low)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
}

/// A button with a menu of choices.
fn choice<T: Copy + PartialEq + 'static>(
    id: &'static str,
    current: T,
    choices: Vec<(T, String)>,
    enabled: bool,
    set: fn(&mut Setup, T),
    cx: &mut Context<Browser>,
) -> impl IntoElement + use<T> {
    let label = choices
        .iter()
        .find(|(value, _)| *value == current)
        .map_or("", |(_, label)| label)
        .to_owned();
    let weak = cx.weak_entity();
    Button::new(id)
        .outline()
        .small()
        .w_full()
        .justify_between()
        .label(if enabled { label } else { "–".into() })
        .dropdown_caret(true)
        .disabled(!enabled)
        .dropdown_menu(move |menu, _, _| {
            choices
                .iter()
                .fold(menu.min_w(px(170.)), |menu, (value, label)| {
                    let (weak, value) = (weak.clone(), *value);
                    menu.item(
                        PopupMenuItem::new(label.clone())
                            .checked(value == current)
                            .on_click(move |_, _, cx| {
                                let _ = weak.update(cx, |this, cx| {
                                    if let Some(setup) = &mut this.converter.setup {
                                        set(setup, value);
                                    }
                                    cx.notify();
                                });
                            }),
                    )
                })
        })
}

impl Browser {
    /// Whether any marked file can be converted.
    pub(super) fn can_convert(&self) -> bool {
        let tab = self.tab();
        tab.rows()
            .iter()
            .filter(|entry| tab.selected.contains(&entry.path))
            .any(|entry| !entry.directory && convert::is_video(&entry.kind).is_some())
    }

    pub(super) fn begin_convert(&mut self, cx: &mut Context<Self>) {
        let tab = self.tab();
        let sources: Vec<_> = tab
            .rows()
            .iter()
            .filter(|entry| tab.selected.contains(&entry.path) && !entry.directory)
            .filter_map(|entry| {
                Some(Source {
                    entry: entry.clone(),
                    video: convert::is_video(&entry.kind)?,
                    media: None,
                })
            })
            .collect();
        if sources.is_empty() {
            self.message = Some(tr!("Select photos or videos to convert").into());
            cx.notify();
            return;
        }
        if self.converter.quitting || self.restarting {
            return;
        }
        let (video, photo) = (self.converter.video, self.converter.photo);
        let sliders = [video.quality, photo.quality].map(|quality| {
            cx.new(|_| {
                SliderState::new()
                    .min(1.)
                    .max(100.)
                    .step(1.)
                    .default_value(f32::from(quality))
            })
        });
        for (index, slider) in sliders.iter().enumerate() {
            cx.subscribe(slider, move |this, _, event, cx| {
                let (SliderEvent::Change(value) | SliderEvent::Release(value)) = event;
                if let Some(setup) = &mut this.converter.setup {
                    let quality = value.start() as u8;
                    if index == 0 {
                        setup.video.quality = quality;
                    } else {
                        setup.photo.quality = quality;
                    }
                }
                cx.notify();
            })
            .detach();
        }
        let files: Vec<_> = sources
            .iter()
            .map(|source| (source.entry.path.clone(), source.video))
            .collect();
        self.converter.setup = Some(Setup {
            sources,
            video,
            photo,
            sliders,
            folder: None,
            hevc: cfg!(target_os = "macos"),
        });
        cx.notify();

        let (tx, rx) = async_channel::unbounded();
        cx.background_executor()
            .spawn(async move {
                for (path, video) in files {
                    let media = convert::probe(&path, video).map_err(|error| error.to_string());
                    // Closing the window ends the reading.
                    if tx.send((path, media)).await.is_err() {
                        break;
                    }
                }
            })
            .detach();
        cx.spawn(async move |weak, cx| {
            while let Ok((path, media)) = rx.recv().await {
                let open = weak.update(cx, |this, cx| {
                    let setup = this.converter.setup.as_mut()?;
                    let mut sources = setup.sources.iter_mut();
                    sources.find(|source| source.entry.path == path)?.media = Some(media);
                    cx.notify();
                    Some(())
                });
                if !matches!(open, Ok(Some(()))) {
                    break;
                }
            }
        })
        .detach();
        if cfg!(windows) {
            let works = cx
                .background_executor()
                .spawn(async { convert::can_encode(VideoFormat::Hevc) });
            cx.spawn(async move |weak, cx| {
                let works = works.await;
                let _ = weak.update(cx, |this, cx| {
                    if let Some(setup) = &mut this.converter.setup {
                        setup.hevc = works;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn converter_key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        match key {
            "escape" => self.leave_converter(w, cx),
            "enter" if self.converter.setup.is_some() => self.start_convert(w, cx),
            _ => {}
        }
    }

    /// Closes the window. A running conversion goes on in the status bar.
    fn leave_converter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.converter.setup.take().is_none() {
            if self.converter.running() {
                if let Some(queue) = &mut self.converter.queue {
                    queue.shown = false;
                }
            } else {
                self.converter.queue = None;
            }
        }
        self.focus.focus(w, cx);
        cx.notify();
    }

    fn start_convert(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.converter.setup.take_if(|setup| setup.ready()) else {
            return;
        };
        self.converter.video = setup.video;
        self.converter.photo = setup.photo;
        let tasks = setup.sources.into_iter().map(|source| {
            let options = if source.video {
                Options::Video(setup.video)
            } else {
                Options::Photo(setup.photo)
            };
            let (media, state) = match source.media {
                Some(Ok(media)) => (Some(media), State::Waiting),
                Some(Err(error)) => (None, State::Failed(error)),
                None => (None, State::Canceled),
            };
            Task {
                entry: source.entry,
                media,
                options,
                folder: setup.folder.clone(),
                progress: Arc::default(),
                state,
            }
        });
        match &mut self.converter.queue {
            Some(queue) if queue.took.is_none() => {
                queue.tasks.extend(tasks);
                queue.shown = true;
            }
            queue => {
                *queue = Some(Queue {
                    tasks: tasks.collect(),
                    shown: true,
                    started: Instant::now(),
                    took: None,
                    scroll: UniformListScrollHandle::new(),
                });
                cx.spawn(async move |weak, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(200))
                            .await;
                        let running = weak.update(cx, |this, cx| {
                            cx.notify();
                            this.converter.running()
                        });
                        if !running.unwrap_or(false) {
                            break;
                        }
                    }
                })
                .detach();
            }
        }
        self.focus.focus(w, cx);
        self.run_queue(cx);
    }

    /// Starts what may start now, and wraps up when nothing is left.
    fn run_queue(&mut self, cx: &mut Context<Self>) {
        let Some(queue) = self.converter.queue.as_mut().filter(|q| q.took.is_none()) else {
            return;
        };
        // One video already keeps the whole computer busy.
        let running = |queue: &Queue, video: bool| {
            let tasks = queue.tasks.iter().filter(|task| task.video() == video);
            tasks
                .filter(|task| matches!(task.state, State::Running(_)))
                .count()
        };
        for (video, most) in [(true, 1), (false, PHOTOS_AT_ONCE)] {
            let free = most - running(queue, video).min(most);
            let waiting = queue
                .tasks
                .iter_mut()
                .filter(|task| task.video() == video && matches!(task.state, State::Waiting));
            for task in waiting.take(free) {
                let Some(media) = task.media.clone() else {
                    continue;
                };
                task.state = State::Running(Instant::now());
                let source = task.entry.path.clone();
                let (options, folder) = (task.options, task.folder.clone());
                let progress = task.progress.clone();
                let work =
                    cx.background_executor().spawn({
                        let progress = progress.clone();
                        async move {
                            convert::run(&source, &media, &options, folder.as_deref(), &progress)
                        }
                    });
                cx.spawn(async move |weak, cx| {
                    let result = work.await;
                    let _ = weak.update(cx, |this, cx| {
                        let tasks = this.converter.queue.iter_mut().flat_map(|q| &mut q.tasks);
                        for task in tasks.filter(|t| Arc::ptr_eq(&t.progress, &progress)) {
                            task.state = match &result {
                                Ok(output) => State::Done {
                                    path: output.path.clone(),
                                    bytes: output.bytes,
                                },
                                Err(_) if progress.canceled() => State::Canceled,
                                Err(error) => State::Failed(format!("{error:#}")),
                            };
                        }
                        this.run_queue(cx);
                    });
                })
                .detach();
            }
        }
        if queue.count(|state| matches!(state, State::Waiting | State::Running(_))) == 0 {
            self.finish_queue(cx);
        }
        cx.notify();
    }

    fn finish_queue(&mut self, cx: &mut Context<Self>) {
        if self.converter.quitting {
            cx.quit();
            return;
        }
        let Some(queue) = &mut self.converter.queue else {
            return;
        };
        queue.took = Some(queue.started.elapsed());
        let made = queue.made();
        if made.is_empty() {
            return;
        }
        if !self.busy {
            let (before, after) = queue.sizes();
            let count = lang::count(made.len() as u64, Noun::File);
            self.message = Some(if after < before {
                tr!(
                    "Converted {} · {} saved",
                    count,
                    files::bytes(before - after)
                )
            } else {
                tr!("Converted {}", count)
            });
            self.undo_offer = self.message.clone();
        }
        self.remember(jobs::Undo::Create(made));
    }

    fn cancel_queue(&mut self, cx: &mut Context<Self>) {
        for task in self.converter.queue.iter_mut().flat_map(|q| &mut q.tasks) {
            task.cancel();
        }
        self.run_queue(cx);
    }

    /// False while something would be lost. Asks when that is a conversion.
    pub(super) fn may_quit(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy || self.converter.quitting {
            return false;
        }
        if !self.converter.running() {
            return true;
        }
        let answer = w.prompt(
            PromptLevel::Warning,
            tr!("Stop converting and quit?"),
            Some(tr!("Files that are already finished stay.")),
            &[
                PromptButton::new(tr!("Stop and Quit")),
                PromptButton::cancel(tr!("Cancel")),
            ],
            cx,
        );
        cx.spawn(async move |weak, cx| {
            if answer.await == Ok(0) {
                let _ = weak.update(cx, |this, cx| {
                    // It may have finished while the question was open.
                    if this.converter.running() {
                        this.converter.quitting = true;
                        this.cancel_queue(cx);
                    } else {
                        cx.quit();
                    }
                });
            }
        })
        .detach();
        false
    }

    fn show_converted(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let made = match &self.converter.queue {
            Some(queue) => queue.made(),
            None => return,
        };
        let Some(folder) = made.first().and_then(|path| path.parent()) else {
            return;
        };
        let folder = folder.to_owned();
        self.leave_converter(w, cx);
        if self.tab().path != folder {
            self.open_tab(folder.clone(), w, cx);
        }
        let here = made.into_iter().filter(|p| p.parent() == Some(&folder));
        self.current().select(here);
        self.reload_page(self.active, cx);
    }

    fn choose_output(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(tr!("Save Here").into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = answer.await else {
                return;
            };
            let _ = weak.update(cx, |this, cx| {
                if let Some(setup) = &mut this.converter.setup {
                    setup.folder = paths.into_iter().next();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The open window, if any.
    pub(super) fn converter_panel(&self, c: Colors, cx: &mut Context<Self>) -> Option<AnyElement> {
        let content = if let Some(setup) = &self.converter.setup {
            self.setup_panel(setup, c, cx)
        } else {
            let queue = self.converter.queue.as_ref().filter(|queue| queue.shown)?;
            self.queue_panel(queue, c, cx)
        };
        let panel = content
            .id("converter")
            .occlude()
            .on_click(|_, _, cx| cx.stop_propagation())
            .w(px(660.))
            .p_5()
            .rounded_lg()
            .shadow_xl()
            .bg(c.bg)
            .border_1()
            .border_color(c.line);
        Some(
            line()
                .id("converter-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .p_6()
                .justify_center()
                .bg(rgba(0x00000055))
                .on_click(cx.listener(|this, _, w, cx| {
                    // Choices are easy to lose with a click that missed.
                    if this.converter.setup.is_none() {
                        this.leave_converter(w, cx);
                    }
                }))
                .child(panel)
                .into_any_element(),
        )
    }

    fn heading(&self, title: String, c: Colors, cx: &mut Context<Self>) -> Div {
        let (label, icon) = if self.converter.setup.is_none() && self.converter.running() {
            (tr!("Minimize"), IconName::Minus)
        } else {
            (tr!("Close"), IconName::Close)
        };
        let videos = self
            .converter
            .setup
            .as_ref()
            .is_some_and(|setup| setup.sources.iter().any(|source| source.video));
        line()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(videos, |s| {
                s.child(
                    tool(
                        tr!("Videos are converted by ffmpeg. Show its license"),
                        IconName::Info,
                        c,
                    )
                    .text_color(c.low)
                    .on_click(|_, _, cx| {
                        let show = || {
                            let path = std::env::temp_dir().join("ffmpeg-license.txt");
                            std::fs::write(&path, include_str!("../assets/LICENSE-FFMPEG.txt"))?;
                            open::that(path)
                        };
                        cx.background_executor()
                            .spawn(async move {
                                let _ = show();
                            })
                            .detach();
                    }),
                )
            })
            .child(
                tool(label, icon, c)
                    .on_click(cx.listener(|this, _, w, cx| this.leave_converter(w, cx))),
            )
    }

    fn setup_panel(&self, setup: &Setup, c: Colors, cx: &mut Context<Self>) -> Div {
        let count = |video: bool| setup.sources.iter().filter(|s| s.video == video).count();
        let (videos, photos) = (count(true), count(false));
        let column = |title: &'static str, count: usize| {
            div().flex_1().min_w_0().child(
                line()
                    .gap_2()
                    .pb_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title)
                    .child(div().text_color(c.low).child(count.to_string())),
            )
        };
        let quality = |value: u8, slider: &Entity<SliderState>, enabled: bool| {
            line()
                .gap_3()
                .when(!enabled, |s| s.opacity(0.4))
                .child(
                    div()
                        .flex_1()
                        .child(Slider::new(slider).disabled(!enabled).bg(c.ink)),
                )
                .child(div().w(px(24.)).text_right().child(if enabled {
                    value.to_string()
                } else {
                    "–".into()
                }))
        };
        let sides = |sides: &[u32], label: fn(u32) -> String| {
            let mut choices = vec![(None, tr!("No change").to_owned())];
            choices.extend(sides.iter().map(|&side| (Some(side), label(side))));
            choices
        };

        let video = setup.video;
        let picture = video.format != VideoFormat::Audio;
        let mut formats = vec![(VideoFormat::H264, "MP4 · H.264".to_owned())];
        if setup.hevc {
            formats.push((VideoFormat::Hevc, "MP4 · H.265".into()));
        }
        formats.push((VideoFormat::Vp9, "WebM · VP9".into()));
        formats.push((VideoFormat::Gif, "GIF".into()));
        formats.push((VideoFormat::Audio, tr!("Sound only · M4A").into()));
        let videos_column = column(tr!("Videos"), videos)
            .child(setting(
                tr!("Format"),
                choice(
                    "video-format",
                    video.format,
                    formats,
                    true,
                    |setup, format| {
                        let options = &mut setup.video;
                        options.format = format;
                        // A GIF of a whole film in full size would be enormous.
                        if format == VideoFormat::Gif {
                            options.side = Some(options.side.unwrap_or(480).min(480));
                            options.rate = Some(options.rate.unwrap_or(15).min(15));
                        }
                        if format == VideoFormat::Audio && options.audio.is_none() {
                            options.audio = Some(160);
                        }
                    },
                    cx,
                ),
                c,
            ))
            .child(setting(
                tr!("Resolution"),
                choice(
                    "video-side",
                    video.side,
                    sides(&[2160, 1440, 1080, 720, 480, 360], |side| match side {
                        2160 => "4K".into(),
                        side => format!("{side}p"),
                    }),
                    picture,
                    |setup, side| setup.video.side = side,
                    cx,
                ),
                c,
            ))
            .child(setting(
                tr!("Quality"),
                quality(
                    video.quality,
                    &setup.sliders[0],
                    picture && video.format != VideoFormat::Gif,
                ),
                c,
            ))
            .child(setting(
                tr!("Frame rate"),
                choice(
                    "video-rate",
                    video.rate,
                    sides(&[60, 30, 25, 24, 15, 10], |rate| tr!("{} fps", rate)),
                    picture,
                    |setup, rate| setup.video.rate = rate,
                    cx,
                ),
                c,
            ))
            .child(setting(
                tr!("Sound"),
                choice(
                    "video-sound",
                    video.audio,
                    {
                        let mut choices: Vec<_> = [256, 160, 96]
                            .map(|rate| (Some(rate), format!("{rate} kb/s")))
                            .into();
                        if picture {
                            choices.push((None, tr!("No sound").into()));
                        }
                        choices
                    },
                    video.format != VideoFormat::Gif,
                    |setup, audio| setup.video.audio = audio,
                    cx,
                ),
                c,
            ));

        let photo = setup.photo;
        let photos_column = column(tr!("Photos"), photos)
            .child(setting(
                tr!("Format"),
                choice(
                    "photo-format",
                    photo.format,
                    [PhotoFormat::Jpeg, PhotoFormat::Webp, PhotoFormat::Png]
                        .map(|format| (format, format.name().to_owned()))
                        .into(),
                    true,
                    |setup, format| setup.photo.format = format,
                    cx,
                ),
                c,
            ))
            .child(setting(
                tr!("Resolution"),
                choice(
                    "photo-side",
                    photo.side,
                    sides(&[3840, 2560, 2048, 1280, 800], |side| {
                        tr!("Up to {} px", side)
                    }),
                    true,
                    |setup, side| setup.photo.side = side,
                    cx,
                ),
                c,
            ))
            .child(setting(
                tr!("Quality"),
                quality(
                    photo.quality,
                    &setup.sliders[1],
                    photo.format != PhotoFormat::Png,
                ),
                c,
            ))
            .child(setting(
                tr!("Metadata"),
                choice(
                    "photo-metadata",
                    photo.metadata,
                    vec![
                        (true, tr!("Keep date and place").into()),
                        (false, tr!("Remove").into()),
                    ],
                    true,
                    |setup, keep| setup.photo.metadata = keep,
                    cx,
                ),
                c,
            ));

        let mut before = 0;
        let mut after = 0;
        let mut reading = false;
        for source in &setup.sources {
            match &source.media {
                None => reading = true,
                Some(Ok(media)) => {
                    before += source.entry.size.unwrap_or(0);
                    after += convert::estimate(
                        media,
                        &if source.video {
                            Options::Video(video)
                        } else {
                            Options::Photo(photo)
                        },
                        &source.entry,
                    );
                }
                Some(Err(_)) => {}
            }
        }
        // One file alone tells its own format and size.
        let single = match &setup.sources[..] {
            [source] => source.media.as_ref().and_then(|m| m.as_ref().ok()),
            _ => None,
        };
        let unreadable = setup
            .sources
            .iter()
            .filter(|source| matches!(source.media, Some(Err(_))))
            .count();
        let weak = cx.weak_entity();
        let folder = setup.folder.as_ref().map_or_else(
            || tr!("Same folder as the original").to_owned(),
            |folder| folder.display().to_string(),
        );
        let output = Button::new("output-folder")
            .outline()
            .small()
            .max_w_full()
            .label(folder)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let (same, other) = (weak.clone(), weak.clone());
                menu.item(
                    PopupMenuItem::new(tr!("Same folder as the original")).on_click(
                        move |_, _, cx| {
                            let _ = same.update(cx, |this, cx| {
                                if let Some(setup) = &mut this.converter.setup {
                                    setup.folder = None;
                                    cx.notify();
                                }
                            });
                        },
                    ),
                )
                .item(
                    PopupMenuItem::new(tr!("Another folder…")).on_click(move |_, _, cx| {
                        let _ = other.update(cx, |this, cx| this.choose_output(cx));
                    }),
                )
            });
        let total = setup.sources.len() as u64;
        let title = match &setup.sources[..] {
            [source] => tr!("Convert “{}”", source.entry.name),
            _ => tr!("Convert {}", lang::count(total, Noun::Item)),
        };
        div()
            .child(self.heading(title, c, cx))
            .children(single.map(|media| div().text_color(c.low).child(convert::describe(media))))
            .child(
                div()
                    .flex()
                    .mt_4()
                    .gap_6()
                    .when(videos > 0, |s| s.child(videos_column))
                    .when(photos > 0, |s| s.child(photos_column)),
            )
            .child(
                div()
                    .mt_4()
                    .pt_2()
                    .border_t_1()
                    .border_color(c.rule)
                    .child(setting(tr!("Save in"), output, c)),
            )
            .when(unreadable > 0, |s| {
                s.child(div().mt_2().text_color(red(c)).child(tr!(
                    "Cannot be read: {}",
                    lang::count(unreadable as u64, Noun::File)
                )))
            })
            .child(
                line()
                    .mt_4()
                    .gap_2()
                    .child(line().flex_1().gap_2().map(|s| {
                        if reading {
                            return s.text_color(c.low).child(tr!("Reading files…"));
                        }
                        if !setup.ready() {
                            return s;
                        }
                        let color = if after < before { green(c) } else { c.low };
                        s.child(files::bytes(before))
                            .child(Icon::new(L::ArrowRight).size(px(13.)).text_color(c.low))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(tr!("about {}", files::bytes(after))),
                            )
                            .children(
                                change(before, after)
                                    .map(|text| div().text_color(color).child(text)),
                            )
                    }))
                    .child(
                        button(tr!("Cancel"), false, true, c)
                            .on_click(cx.listener(|this, _, w, cx| this.leave_converter(w, cx))),
                    )
                    .child(
                        button(tr!("Convert"), true, setup.ready(), c)
                            .on_click(cx.listener(|this, _, w, cx| this.start_convert(w, cx))),
                    ),
            )
    }

    fn task_row(&self, index: usize, task: &Task, c: Colors, cx: &mut Context<Self>) -> Div {
        let before = task.entry.size.unwrap_or(0);
        let failed = matches!(task.state, State::Failed(_));
        let finished = matches!(task.state, State::Done { .. });
        let active = matches!(task.state, State::Waiting | State::Running(_));
        let color = if failed {
            red(c)
        } else if finished {
            green(c)
        } else {
            c.low
        };
        let mut info = task
            .media
            .as_ref()
            .map(convert::describe)
            .unwrap_or_default();
        if !task.video() {
            info = format!("{info} {}", task.entry.kind);
        }
        let after = task.media.as_ref().zip(task.size()).map(|(media, size)| {
            let bytes = files::bytes(size);
            let size_text = if finished {
                bytes
            } else {
                tr!("about {}", bytes)
            };
            let text = convert::describe_result(media, &task.options);
            (format!("{text} · {size_text}"), change(before, size))
        });
        line()
            .w_full()
            .h(px(ROW))
            .gap_3()
            .pr(px(16.))
            .border_b_1()
            .border_color(c.rule)
            .child(self.picture(&task.entry, 40., c))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        line()
                            .gap_3()
                            .child(div().flex_1().truncate().child(task.entry.name.clone()))
                            .child(
                                div()
                                    .max_w(relative(0.6))
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(color)
                                    .child(task.status()),
                            ),
                    )
                    .child(
                        bar(task.fraction(), if active { c.ink } else { color }, c)
                            .my(px(4.))
                            .when(failed, |s| s.opacity(0.4)),
                    )
                    .child(
                        line()
                            .gap(px(6.))
                            .text_size(px(11.5))
                            .text_color(c.low)
                            .child(format!("{} · {}", info.trim(), files::bytes(before)))
                            .when_some(after, |s, (text, change)| {
                                let color = if change.as_ref().is_some_and(|t| t.starts_with('−'))
                                {
                                    green(c)
                                } else {
                                    c.low
                                };
                                s.child(Icon::new(L::ArrowRight).size(px(11.)))
                                    .child(div().truncate().text_color(c.fg).child(text))
                                    .children(change.map(|t| div().text_color(color).child(t)))
                            }),
                    ),
            )
            .child(div().w(px(24.)).flex_shrink_0().when(active, |s| {
                s.child(
                    tool(tr!("Cancel"), IconName::Close, c)
                        .id(("cancel-task", index))
                        .size(px(24.))
                        .text_color(c.low)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let queue = this.converter.queue.as_mut();
                            if let Some(task) = queue.and_then(|q| q.tasks.get_mut(index)) {
                                task.cancel();
                            }
                            this.run_queue(cx);
                        })),
                )
            }))
    }

    fn queue_panel(&self, queue: &Queue, c: Colors, cx: &mut Context<Self>) -> Div {
        let count = queue.tasks.len();
        let running = queue.took.is_none();
        let (before, after) = queue.sizes();
        let speed = queue
            .tasks
            .iter()
            .filter(|task| matches!(task.state, State::Running(_)))
            .map(|task| task.progress.speed.load(Ordering::Relaxed))
            .max()
            .unwrap_or(0);
        let summary = if running {
            let mut text = tr!("Total {}%", format!("{:.0}", queue.fraction() * 100.));
            if speed > 0 {
                text += &format!(" · {}", tr!("{} fps", speed));
            }
            line().text_color(c.low).child(text)
        } else if queue.done() == 0 {
            line()
        } else {
            line()
                .gap_2()
                .child(files::bytes(before))
                .child(Icon::new(L::ArrowRight).size(px(13.)).text_color(c.low))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(files::bytes(after)),
                )
                .children(change(before, after).map(|text| {
                    let color = if after < before { green(c) } else { c.low };
                    div().text_color(color).child(text)
                }))
        };
        let list = uniform_list(
            "conversions",
            count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let rows = match &this.converter.queue {
                    Some(queue) => range
                        .filter_map(|index| Some((index, queue.tasks.get(index)?)))
                        .map(|(index, task)| this.task_row(index, task, c, cx))
                        .collect(),
                    None => Vec::new(),
                };
                this.load_thumbs(cx);
                rows
            }),
        )
        .track_scroll(&queue.scroll)
        .size_full();
        div()
            .child(self.heading(queue.title(), c, cx))
            .when(running, |s| s.child(bar(queue.fraction(), c.ink, c).mt_2()))
            .child(
                div()
                    .relative()
                    .mt_2()
                    .h(px(ROW * (count as f32).min(5.4)))
                    .child(list)
                    .when(count > 5, |s| {
                        s.child(scrollbar("conversions-scrollbar", &queue.scroll, c))
                    }),
            )
            .child(line().mt_4().gap_2().child(summary.flex_1()).map(|s| {
                if running {
                    s.child(
                        button(tr!("Stop"), false, true, c)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_queue(cx))),
                    )
                    .child(
                        button(tr!("Minimize"), true, true, c)
                            .on_click(cx.listener(|this, _, w, cx| this.leave_converter(w, cx))),
                    )
                } else {
                    let any = queue.done() > 0;
                    s.when(any, |s| {
                        s.child(
                            button(tr!("Show files"), false, true, c)
                                .on_click(cx.listener(|this, _, w, cx| this.show_converted(w, cx))),
                        )
                    })
                    .child(
                        button(tr!("Close"), true, true, c)
                            .on_click(cx.listener(|this, _, w, cx| this.leave_converter(w, cx))),
                    )
                }
            }))
    }

    /// The minimized window on the status bar.
    pub(super) fn converter_chip(
        &self,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let queue = self.converter.queue.as_ref().filter(|queue| !queue.shown)?;
        let running = queue.took.is_none();
        Some(
            line()
                .id("conversion")
                .flex_shrink_0()
                .gap_2()
                .px_2()
                .h(px(20.))
                .rounded_md()
                .cursor_pointer()
                .bg(c.pick)
                .text_color(c.fg)
                .hover(|s| s.opacity(0.85))
                .child(Icon::new(L::RefreshCw).size(px(12.)).text_color(c.ink))
                .child(queue.title())
                .when(running, |s| {
                    s.child(bar(queue.fraction(), c.ink, c).w(px(110.)).bg(c.bg))
                        .child(format!("{:.0}%", queue.fraction() * 100.))
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    if let Some(queue) = &mut this.converter.queue {
                        queue.shown = true;
                    }
                    cx.notify();
                })),
        )
    }
}

impl Queue {
    fn made(&self) -> Vec<PathBuf> {
        self.tasks
            .iter()
            .filter_map(|task| match &task.state {
                State::Done { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect()
    }
}

impl Task {
    fn cancel(&mut self) {
        match self.state {
            State::Waiting => self.state = State::Canceled,
            State::Running(_) => self.progress.cancel(),
            _ => {}
        }
    }
}
