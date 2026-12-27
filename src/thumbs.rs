//! Small pictures of the files on screen, made in the background.
use super::*;
use files::Entry;
use std::{collections::HashMap, path::Path, time::SystemTime};

/// Only kinds with something to show. Text would turn into tiny white pages.
const KINDS: &[&str] = &[
    "PNG", "JPG", "JPEG", "GIF", "WEBP", "HEIC", "HEIF", "AVIF", "BMP", "TIF", "TIFF", "ICO",
    "ICNS", "SVG", "PSD", "CR2", "CR3", "NEF", "ARW", "DNG", "PDF", "MP4", "MOV", "M4V", "MKV",
    "AVI", "WEBM",
];
const WORKERS: usize = 4;
/// Requests beyond this belong to rows that already scrolled away.
const WAITING: usize = 200;
const BYTES: usize = 64 * 1024 * 1024;

/// Tells a changed file from the one already drawn.
#[derive(Clone, Copy, Default, PartialEq)]
struct Version {
    modified: Option<SystemTime>,
    size: Option<u64>,
    bundle: Option<(SystemTime, u64)>,
}

struct Thumb {
    version: Version,
    image: Option<Arc<RenderImage>>,
    used: u64,
}

#[derive(Default)]
pub(super) struct Thumbs {
    /// Largest side of a picture in device pixels.
    pub(super) side: u32,
    known: HashMap<PathBuf, Thumb>,
    wanted: Vec<(PathBuf, Version)>,
    running: usize,
    clock: u64,
    /// Pictures no longer needed. GPUI keeps them in video memory until told.
    dropped: Vec<Arc<RenderImage>>,
}

fn weight(image: &RenderImage) -> usize {
    image.as_bytes(0).map_or(0, <[u8]>::len)
}

impl Thumbs {
    /// A new size starts over.
    pub(super) fn resize(&mut self, side: u32) {
        if self.side != side {
            self.side = side;
            self.wanted.clear();
            let known = std::mem::take(&mut self.known);
            self.dropped
                .extend(known.into_values().filter_map(|thumb| thumb.image));
        }
    }

    /// The picture if it is ready, otherwise a request for it.
    pub(super) fn get(&mut self, entry: &Entry) -> Option<Arc<RenderImage>> {
        let file = !entry.directory && !entry.link && KINDS.contains(&entry.kind.as_str());
        if !file && !entry.app {
            return None;
        }
        self.clock += 1;
        // The size of an app appears once folder sizes are known. Its icon stays the same.
        let version = Version {
            modified: entry.modified,
            size: entry.size.filter(|_| !entry.app),
            bundle: entry.bundle,
        };
        let thumb = self.known.entry(entry.path.clone()).or_insert(Thumb {
            version: Version::default(),
            image: None,
            used: 0,
        });
        if thumb.used == 0 || thumb.version != version {
            // An outdated picture stays until the new one is ready.
            thumb.version = version;
            self.wanted.push((entry.path.clone(), version));
        }
        thumb.used = self.clock;
        thumb.image.clone()
    }

    fn next(&mut self) -> Option<(PathBuf, Version)> {
        while self.wanted.len() > WAITING {
            let (path, _) = self.wanted.remove(0);
            if let Some(image) = self.known.remove(&path).and_then(|thumb| thumb.image) {
                self.dropped.push(image);
            }
        }
        // Newest first, because those rows are on screen.
        self.wanted.pop()
    }

    fn trim(&mut self) {
        let mut total: usize = self
            .known
            .values()
            .filter_map(|thumb| thumb.image.as_deref())
            .map(weight)
            .sum();
        if total <= BYTES {
            return;
        }
        let mut oldest: Vec<_> = self
            .known
            .iter()
            .filter(|(_, thumb)| thumb.image.is_some())
            .map(|(path, thumb)| (thumb.used, path.clone()))
            .collect();
        oldest.sort_unstable();
        // Free a good part at once, so this does not run for every new picture.
        for (_, path) in oldest {
            if total <= BYTES * 3 / 4 {
                break;
            }
            if let Some(image) = self.known.remove(&path).and_then(|thumb| thumb.image) {
                total -= weight(&image);
                self.dropped.push(image);
            }
        }
    }
}

fn draw(path: &Path, side: u32, renderer: &SvgRenderer) -> Option<Arc<RenderImage>> {
    // Looking at a folder must not download files that only exist in the cloud.
    if !picture::is_local(path) {
        return None;
    }
    // Files named like apps never get here.
    if files::is_app(path, true) {
        return picture::icon(path, side).ok().map(preview::frame);
    }
    let is_svg = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"));
    if is_svg {
        let small = path.metadata().is_ok_and(|meta| meta.len() < 1024 * 1024);
        let bytes = small.then(|| std::fs::read(path).ok()).flatten()?;
        return preview::svg(&bytes, (side, side), renderer);
    }
    picture::thumbnail(path, side).ok().map(preview::frame)
}

impl Browser {
    /// Call after drawing rows, which is when they ask for pictures.
    pub(super) fn load_thumbs(&mut self, cx: &mut Context<Self>) {
        let thumbs = self.thumbs.get_mut();
        thumbs.trim();
        for image in thumbs.dropped.drain(..) {
            // A window that is drawing right now still holds the picture for this frame.
            cx.defer(move |cx| cx.drop_image(image, None));
        }
        while thumbs.running < WORKERS {
            let Some((path, version)) = thumbs.next() else {
                break;
            };
            thumbs.running += 1;
            let side = thumbs.side;
            let renderer = cx.svg_renderer();
            let task = cx.background_executor().spawn({
                let path = path.clone();
                async move { draw(&path, side, &renderer) }
            });
            cx.spawn(async move |weak, cx| {
                let image = task.await;
                let _ = weak.update(cx, |this, cx| {
                    let thumbs = this.thumbs.get_mut();
                    thumbs.running -= 1;
                    let current = thumbs
                        .known
                        .get_mut(&path)
                        .filter(|thumb| thumb.version == version && thumbs.side == side);
                    let unused = match current {
                        Some(thumb) => std::mem::replace(&mut thumb.image, image),
                        None => image,
                    };
                    thumbs.dropped.extend(unused);
                    this.load_thumbs(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

#[core::prelude::v1::test]
fn app_icon_outlives_its_size() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let entry = |name: &str| {
        let path = dir.path().join(name);
        let meta = path.symlink_metadata().ok();
        Entry::new(path, meta, false)
    };
    std::fs::create_dir(dir.path().join("X.app"))?;
    std::fs::create_dir(dir.path().join("plain"))?;
    std::fs::write(dir.path().join("a.png"), "")?;
    let mut thumbs = Thumbs::default();
    for (name, requests) in [("X.app", 1), ("plain", 0), ("a.png", 2)] {
        let mut entry = entry(name);
        thumbs.get(&entry);
        entry.size = Some(123);
        thumbs.get(&entry);
        assert_eq!(thumbs.wanted.len(), requests, "{name}");
        thumbs.wanted.clear();
    }
    Ok(())
}

#[core::prelude::v1::test]
fn app_icon_follows_a_replaced_app() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let at = |name: &str| dir.path().join(name);
    std::fs::create_dir(at("X.app"))?;
    std::fs::create_dir(at("new"))?;
    std::os::unix::fs::symlink("X.app", at("Linked.app"))?;
    let mut thumbs = Thumbs::default();
    let mut requests = || {
        for name in ["X.app", "Linked.app"] {
            let meta = at(name).symlink_metadata().ok();
            thumbs.get(&Entry::new(at(name), meta, false));
        }
        thumbs.wanted.len()
    };
    assert_eq!(requests(), 2);
    assert_eq!(requests(), 2);
    // The new app may carry the same date as the old one.
    let date = at("X.app").metadata()?.modified()?;
    std::fs::File::open(at("new"))?.set_modified(date)?;
    std::fs::rename(at("X.app"), at("old"))?;
    std::fs::rename(at("new"), at("X.app"))?;
    assert_eq!(requests(), 4);
    Ok(())
}
