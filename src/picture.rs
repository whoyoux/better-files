//! Pictures of files, drawn by the system so every format it knows works.
use anyhow::{Context, ensure};
use image::RgbaImage;
use std::{
    cell::Cell,
    collections::HashSet,
    ffi::c_int,
    fs::Metadata,
    io::{ErrorKind, Read as _},
    os::macos::fs::MetadataExt as _,
    path::{Component, Path, PathBuf},
};

// Pixels are BGRA with straight alpha, the layout GPUI draws.
type Bitmap = RgbaImage;

/// A file's own content no larger than `size` pixels, never a generic icon.
/// Blocks while the system draws it.
pub fn thumbnail(path: &Path, size: u32) -> anyhow::Result<Bitmap> {
    native::thumbnail(path, size)
}

/// The icon of an app or of a link to one, no larger than `size` pixels.
/// Fails if the icon would have to be downloaded first. Blocks while the system draws it.
pub fn icon(path: &Path, size: u32) -> anyhow::Result<Bitmap> {
    // Only the checked path is drawn, because a link may change in the meantime.
    native::icon(&local_app(path).context("No app on this Mac")?, size)
}

/// False for files whose content would have to be downloaded first.
pub fn is_local(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|meta| has_content(&meta))
}

fn has_content(meta: &Metadata) -> bool {
    const DATALESS: u32 = 0x4000_0000;
    meta.st_flags() & DATALESS == 0
}

/// The app itself, with links followed. None if it is no app or its icon would
/// have to be downloaded first.
fn local_app(path: &Path) -> Option<PathBuf> {
    without_downloads(|| {
        // Quick Look draws a link itself, not what it leads to, and any folder as well.
        let app = path.canonicalize().ok()?;
        let local = crate::files::is_app(&app, app.is_dir()) && check_icon(&app).is_ok();
        local.then_some(app)
    })
    .flatten()
}

/// Fails unless every place Quick Look may take the icon of an app from is on this Mac.
/// Lists only those folders, because links may lead out of the app to anything.
fn check_icon(app: &Path) -> anyhow::Result<()> {
    // Where the layouts of an app keep Info.plist and resources.
    const FOLDERS: [&str; 6] = [
        "",
        "Contents",
        "Contents/Resources",
        "Resources",
        "Support Files",
        "Support Files/Resources",
    ];
    // Counts files, values in Info.plist and characters. Far above any real app.
    let room = Cell::new(200_000_usize);
    let spend = |cost: usize| -> anyhow::Result<()> {
        room.set(room.get().checked_sub(cost).context("Too much to check")?);
        Ok(())
    };
    // Checks a folder with the files in it and returns its translations.
    let check = |folder: &Path| -> anyhow::Result<Vec<PathBuf>> {
        let mut translations = Vec::new();
        spend(1)?;
        if !target(folder)?.is_some_and(|meta| meta.is_dir()) {
            return Ok(translations);
        }
        for item in folder.read_dir()? {
            spend(1)?;
            let path = item?.path();
            target(&path)?;
            if path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("lproj"))
            {
                translations.push(path);
            }
        }
        Ok(translations)
    };
    // Apps made for iPhone keep their icon in the wrapped bundle.
    let bundles = [app.to_path_buf(), app.join("WrappedBundle")];
    let mut places = Vec::new();
    for folder in bundles
        .iter()
        .flat_map(|bundle| FOLDERS.map(|folder| bundle.join(folder)))
    {
        let translations = check(&folder)?;
        for translation in &translations {
            check(translation)?;
        }
        places.extend(translations);
        places.push(folder);
    }
    // An icon may also be named as a path inside those folders.
    let mut named = HashSet::new();
    for bundle in &bundles {
        for folder in ["", "Contents", "Resources", "Support Files"] {
            for info in ["Info.plist", "Info-macos.plist"] {
                let Some(info) = read_info(&bundle.join(folder).join(info))? else {
                    continue;
                };
                for name in native::icon_names(&info, &spend)? {
                    let mut folder = PathBuf::new();
                    for part in Path::new(&name).components() {
                        match part {
                            Component::Normal(part) => folder.push(part),
                            Component::ParentDir => anyhow::bail!("The icon may be anywhere"),
                            _ => {}
                        }
                    }
                    if folder.pop() && folder != Path::new("") {
                        named.insert(folder);
                    }
                }
            }
        }
    }
    for place in &places {
        for name in &named {
            check(&place.join(name))?;
        }
    }
    Ok(())
}

/// The content of an Info.plist if there is one.
fn read_info(path: &Path) -> anyhow::Result<Option<Vec<u8>>> {
    // The largest one in macOS has 400 KB.
    const BYTES: u64 = 1024 * 1024;
    let Some(meta) = target(path)? else {
        return Ok(None);
    };
    ensure!(meta.is_file(), "Not a file");
    let mut info = Vec::new();
    std::fs::File::open(path)?
        .take(BYTES + 1)
        .read_to_end(&mut info)?;
    ensure!(info.len() as u64 <= BYTES, "Too large");
    Ok(Some(info))
}

/// What a path leads to, or None if there is nothing. Fails if it is not on this Mac.
fn target(path: &Path) -> anyhow::Result<Option<Metadata>> {
    let meta = match path.metadata() {
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            return Ok(None);
        }
        meta => meta?,
    };
    ensure!(has_content(&meta), "Not on this Mac");
    Ok(Some(meta))
}

/// Runs the check so that a path leading through the cloud fails instead of
/// downloading. None if the system refuses to promise that.
fn without_downloads<T>(check: impl FnOnce() -> T) -> Option<T> {
    // From sys/resource.h, which the libc crate leaves out.
    const DATALESS_FILES: c_int = 3;
    const THREAD: c_int = 1;
    const OFF: c_int = 1;
    unsafe extern "C" {
        safe fn getiopolicy_np(kind: c_int, scope: c_int) -> c_int;
        safe fn setiopolicy_np(kind: c_int, scope: c_int, policy: c_int) -> c_int;
    }
    let before = getiopolicy_np(DATALESS_FILES, THREAD);
    if before < 0 || setiopolicy_np(DATALESS_FILES, THREAD, OFF) != 0 {
        return None;
    }
    let result = check();
    setiopolicy_np(DATALESS_FILES, THREAD, before);
    Some(result)
}

/// One page and the number of pages. Pages start at 0.
pub fn pdf_page(path: &Path, page: usize, size: (u32, u32)) -> anyhow::Result<(Bitmap, usize)> {
    native::pdf_page(path, page, size)
}

/// The whole picture in upright sRGB as plain RGBA, with no side above the limit.
pub fn decode(path: &Path, limit: Option<u32>) -> anyhow::Result<RgbaImage> {
    let mut image = native::decode(path, limit)?;
    image.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
    Ok(image)
}

/// How a camera was held, as a number from 1 to 8. HEIF turns its pictures itself.
pub fn orientation(path: &Path) -> u32 {
    let turns_itself = path.extension().is_some_and(|extension| {
        ["heic", "heif", "avif"]
            .iter()
            .any(|kind| extension.eq_ignore_ascii_case(kind))
    });
    if turns_itself {
        return 1;
    }
    std::fs::File::open(path)
        .ok()
        .and_then(|file| {
            exif::Reader::new()
                .read_from_container(&mut std::io::BufReader::new(file))
                .ok()?
                .get_field(exif::Tag::Orientation, exif::In::PRIMARY)?
                .value
                .get_uint(0)
        })
        .filter(|value| (1..=8).contains(value))
        .unwrap_or(1)
}

/// The largest size with the same shape that fits.
fn fit(shape: (f64, f64), room: (u32, u32)) -> (u32, u32) {
    let scale = (f64::from(room.0) / shape.0).min(f64::from(room.1) / shape.1);
    let side = |length: f64, room: u32| ((length * scale).round() as u32).clamp(1, room.max(1));
    (side(shape.0, room.0), side(shape.1, room.1))
}

fn straighten(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
}

mod native {
    use super::*;
    use objc2::{AnyThread, rc::autoreleasepool};
    use objc2_core_foundation::{
        CFArray, CFBoolean, CFData, CFDictionary, CFNumber, CFPropertyListCreateWithData,
        CFPropertyListMutabilityOptions, CFSet, CFString, CFType, CFURL, CGPoint, CGRect, CGSize,
    };
    use objc2_core_graphics::*;
    use objc2_foundation::{NSError, NSURL};
    use objc2_image_io::*;
    use objc2_quick_look_thumbnailing::{
        QLThumbnailGenerationRequestRepresentationTypes as Kinds, *,
    };
    use std::{sync::mpsc, time::Duration};

    fn draw(
        (width, height): (u32, u32),
        paint: impl FnOnce(&CGContext, CGRect),
    ) -> anyhow::Result<Bitmap> {
        let space = CGColorSpace::new_device_rgb().context("No color space")?;
        draw_in(&space, (width, height), paint)
    }

    fn draw_in(
        space: &CGColorSpace,
        (width, height): (u32, u32),
        paint: impl FnOnce(&CGContext, CGRect),
    ) -> anyhow::Result<Bitmap> {
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let layout = CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0;
        // SAFETY: pixels holds height rows of width * 4 bytes and outlives the context.
        let context = unsafe {
            CGBitmapContextCreate(
                pixels.as_mut_ptr().cast(),
                width as usize,
                height as usize,
                8,
                width as usize * 4,
                Some(space),
                layout,
            )
        }
        .context("Could not draw")?;
        let whole = CGRect::new(
            CGPoint::new(0., 0.),
            CGSize::new(f64::from(width), f64::from(height)),
        );
        paint(&context, whole);
        drop(context);
        straighten(&mut pixels);
        Bitmap::from_raw(width, height, pixels).context("Could not draw")
    }

    pub fn thumbnail(path: &Path, size: u32) -> anyhow::Result<Bitmap> {
        quick_look(path, size, Kinds::Thumbnail)
    }

    /// Every icon named in an Info.plist, some of them as a path inside the resources.
    /// Fails if `spend` does, which is told about every value before it is copied.
    pub fn icon_names(
        info: &[u8],
        spend: &dyn Fn(usize) -> anyhow::Result<()>,
    ) -> anyhow::Result<Vec<String>> {
        // Also with the name of a platform at the end, as in CFBundleIconFile-macos.
        const KEYS: [&str; 5] = [
            "CFBundleIconFile",
            "CFBundleIconFiles",
            "CFBundleIconFilesRightToLeft",
            "CFBundleIconName",
            "CFBundleIcons",
        ];
        let names_icon = |key: &CFString| {
            key.length() <= 64 && {
                let key = key.to_string();
                KEYS.contains(&key.split(['-', '~']).next().unwrap_or_default())
            }
        };
        // A binary file can hold one list in many places, so a few bytes may stand for
        // billions of values. CFBundle and Quick Look copy them all. Without mutable
        // containers they stay shared here, and counting each place keeps such a file
        // from both.
        // SAFETY: the format and the error may be null.
        let info = unsafe {
            CFPropertyListCreateWithData(
                None,
                Some(&CFData::from_bytes(info)),
                CFPropertyListMutabilityOptions::Immutable.0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        let mut names = Vec::new();
        let mut whole = true;
        // Each value and whether it belongs to an icon.
        let mut left: Vec<_> = info.into_iter().map(|info| (info, false)).collect();
        while let Some((value, icon)) = left.pop() {
            if let Some(name) = value.downcast_ref::<CFString>() {
                if icon {
                    spend(name.length() as usize)?;
                    names.push(name.to_string());
                }
            } else if let Some(list) = value.downcast_ref::<CFArray>() {
                spend(list.len())?;
                // SAFETY: property lists hold nothing but CF objects.
                let list = unsafe { list.cast_unchecked::<CFType>() };
                left.extend(list.iter().map(|value| (value, icon)));
            } else if let Some(group) = value.downcast_ref::<CFDictionary>() {
                spend(group.len())?;
                // SAFETY: as above, and their keys are strings.
                let group = unsafe { group.cast_unchecked::<CFString, CFType>() };
                let (keys, values) = group.to_vecs();
                for (key, value) in keys.iter().zip(values) {
                    // Icons may be grouped under any name, but only inside the icon keys.
                    let group = icon && value.downcast_ref::<CFDictionary>().is_some();
                    let icon = group || ((icon || whole) && names_icon(key));
                    left.push((value, icon));
                }
            } else {
                // Only a binary file can hold a set, which no app has a use for.
                ensure!(value.downcast_ref::<CFSet>().is_none(), "Not an Info.plist");
            }
            whole = false;
        }
        Ok(names)
    }

    pub fn icon(path: &Path, size: u32) -> anyhow::Result<Bitmap> {
        quick_look(path, size, Kinds::Icon)
    }

    fn quick_look(path: &Path, size: u32, kinds: Kinds) -> anyhow::Result<Bitmap> {
        autoreleasepool(|_| {
            let url = NSURL::from_file_path(path).context("Not a file path")?;
            let side = f64::from(size);
            let (tx, rx) = mpsc::channel();
            let done = block2::RcBlock::new(
                move |found: *mut QLThumbnailRepresentation, _: *mut NSError| {
                    // SAFETY: Quick Look passes a valid object or null.
                    let image = unsafe { found.as_ref() }.map(|found| {
                        let image = unsafe { found.CGImage() };
                        let shape = (
                            CGImage::width(Some(&image)) as u32,
                            CGImage::height(Some(&image)) as u32,
                        );
                        // Icons come in a few fixed sizes, often larger than asked for.
                        let shape = if kinds == Kinds::Icon && shape.0.max(shape.1) > size {
                            fit((f64::from(shape.0), f64::from(shape.1)), (size, size))
                        } else {
                            shape
                        };
                        draw(shape, |context, whole| {
                            CGContext::set_interpolation_quality(
                                Some(context),
                                CGInterpolationQuality::High,
                            );
                            CGContext::draw_image(Some(context), whole, Some(&image));
                        })
                    });
                    let _ = tx.send(image);
                },
            );
            // SAFETY: plain Objective-C calls with valid arguments; the generator is thread-safe.
            unsafe {
                let request =
                    QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                        QLThumbnailGenerationRequest::alloc(),
                        &url,
                        CGSize::new(side, side),
                        1.,
                        kinds,
                    );
                let generator = QLThumbnailGenerator::sharedGenerator();
                generator.generateBestRepresentationForRequest_completionHandler(&request, &done);
                match rx.recv_timeout(Duration::from_secs(20)) {
                    Ok(image) => image.context(tr!("No preview for this file"))?,
                    Err(_) => {
                        generator.cancelRequest(&request);
                        anyhow::bail!(tr!("The preview took too long"))
                    }
                }
            }
        })
    }

    pub fn decode(path: &Path, limit: Option<u32>) -> anyhow::Result<Bitmap> {
        autoreleasepool(|_| {
            let url = CFURL::from_file_path(path).context("Not a file path")?;
            let yes = CFBoolean::new(true);
            let limit = limit.map(|side| CFNumber::new_i32(side as i32));
            // SAFETY: the keys are constants, and the options hold the types Image I/O documents.
            let image = unsafe {
                let mut keys = vec![
                    kCGImageSourceCreateThumbnailFromImageAlways,
                    kCGImageSourceCreateThumbnailWithTransform,
                ];
                let mut values: Vec<&CFType> = vec![yes, yes];
                if let Some(limit) = &limit {
                    keys.push(kCGImageSourceThumbnailMaxPixelSize);
                    values.push(limit);
                }
                let options = CFDictionary::from_slices(&keys, &values);
                CGImageSource::with_url(&url, None).and_then(|source| {
                    source
                        .thumbnail_at_index(source.primary_image_index(), Some(options.as_opaque()))
                })
            }
            .context(tr!("Could not read the picture"))?;
            let shape = (
                CGImage::width(Some(&image)) as u32,
                CGImage::height(Some(&image)) as u32,
            );
            // SAFETY: a constant name.
            let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
            draw_in(
                &*space.context("No color space")?,
                shape,
                |context, whole| {
                    CGContext::draw_image(Some(context), whole, Some(&image));
                },
            )
        })
    }

    pub fn pdf_page(path: &Path, page: usize, size: (u32, u32)) -> anyhow::Result<(Bitmap, usize)> {
        autoreleasepool(|_| {
            let url = CFURL::from_file_path(path).context("Not a file path")?;
            let document =
                CGPDFDocument::with_url(Some(&url)).context(tr!("Could not read this PDF"))?;
            ensure!(
                CGPDFDocument::is_unlocked(Some(&document)),
                "This PDF needs a password"
            );
            let count = CGPDFDocument::number_of_pages(Some(&document));
            let page = CGPDFDocument::page(Some(&document), page + 1).context("No such page")?;
            let shape = CGPDFPage::box_rect(Some(&page), CGPDFBox::CropBox).size;
            let turned = CGPDFPage::rotation_angle(Some(&page)) % 180 != 0;
            let shape = if turned {
                CGSize::new(shape.height, shape.width)
            } else {
                shape
            };
            ensure!(
                shape.width > 0. && shape.height > 0.,
                tr!("This page is empty")
            );
            let pixels = fit((shape.width, shape.height), size);
            let image = draw(pixels, |context, whole| {
                let context = Some(context);
                CGContext::set_rgb_fill_color(context, 1., 1., 1., 1.);
                CGContext::fill_rect(context, whole);
                // The page transform only shrinks, so scale up separately.
                CGContext::scale_ctm(
                    context,
                    whole.size.width / shape.width,
                    whole.size.height / shape.height,
                );
                let area = CGRect::new(CGPoint::new(0., 0.), shape);
                let place =
                    CGPDFPage::drawing_transform(Some(&page), CGPDFBox::CropBox, area, 0, true);
                CGContext::concat_ctm(context, place);
                CGContext::draw_pdf_page(context, Some(&page));
            })?;
            Ok((image, count))
        })
    }
}

#[test]
fn app_icons() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let link = dir.path().join("Linked.app");
    std::os::unix::fs::symlink("/System/Applications/Calculator.app", &link)?;
    let apps = [
        Path::new("/System/Applications/Calculator.app"),
        &link,
        Path::new("/Applications/Safari.app"),
    ];
    for app in apps {
        for size in [26, 52, 88, 176, 1024] {
            let icon = icon(app, size)?;
            assert_eq!(icon.dimensions(), (size, size), "{app:?}");
            let alpha = |wanted| icon.pixels().any(|pixel| pixel.0[3] == wanted);
            assert!(alpha(0) && alpha(255), "{app:?}");
        }
    }
    assert_eq!(icon(apps[0], 52)?, icon(&link, 52)?);
    assert!(icon(&dir.path().join("Missing.app"), 52).is_err());
    let folder = dir.path().join("Folder.app");
    std::os::unix::fs::symlink("/System/Applications/Utilities", &folder)?;
    assert!(icon(&folder, 52).is_err());
    Ok(())
}

#[test]
fn icon_locality_follows_links_inside_apps() -> anyhow::Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let resources = dir.path().join("shared");
    let app = dir.path().join("X.app");
    std::fs::create_dir(&resources)?;
    assert!(local_app(&app).is_none());
    std::fs::create_dir_all(app.join("Contents"))?;
    assert!(local_app(&app).is_some());
    symlink(&resources, app.join("Contents/Resources"))?;
    std::fs::write(resources.join("a.icns"), "")?;
    symlink("a.icns", resources.join("linked.icns"))?;
    symlink("nowhere", resources.join("dangling.icns"))?;
    assert!(local_app(&app).is_some());
    // The answer names the app itself, so changing the link later has no effect.
    let link = dir.path().join("Linked.app");
    symlink(&app, &link)?;
    assert_eq!(local_app(&link), Some(app.canonicalize()?));
    // Only a missing target is harmless. Any other failure hides where it leads.
    symlink("loop.icns", resources.join("loop.icns"))?;
    assert!(local_app(&app).is_none());
    Ok(())
}

#[test]
fn icon_locality_covers_nested_resources() -> anyhow::Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    // Stands for a file that cannot be reached without a download.
    let lost = dir.path().join("lost.icns");
    symlink(&lost, &lost)?;
    // The icon in Info.plist, the folder with a lost file and whether that is harmless.
    let cases = [
        ("test.icns", "Contents/Resources", false),
        ("test.icns", "Contents/Resources/en.lproj", false),
        ("icons/test.icns", "Contents/Resources/icons", false),
        ("/icons//./test", "Contents/Resources/icons", false),
        (
            "icons/test.icns",
            "Contents/Resources/en.lproj/icons",
            false,
        ),
        ("a/b/test.icns", "Contents/Resources/a/b", false),
        ("icons/test.icns", "icons", false),
        ("icons/test.icns", "Resources/icons", false),
        (
            "icons/test.icns",
            "WrappedBundle/Contents/Resources/icons",
            false,
        ),
        // Through a link back up to Contents.
        ("up/Frameworks/test.icns", "Contents/Frameworks", false),
        // Quick Look takes no icons from here.
        ("test.icns", "Contents/Frameworks", true),
        ("test.icns", "Contents/Resources/icons", true),
    ];
    let make = |name: &str, icon: &str| -> anyhow::Result<PathBuf> {
        let app = dir.path().join(name);
        std::fs::create_dir_all(app.join("Contents/Resources"))?;
        symlink("..", app.join("Contents/Resources/up"))?;
        let info = format!(
            r#"<plist version="1.0"><dict><key>CFBundleIconFile</key><string>{icon}</string></dict></plist>"#
        );
        std::fs::write(app.join("Contents/Info.plist"), info)?;
        Ok(app)
    };
    for (number, (icon, folder, harmless)) in cases.into_iter().enumerate() {
        let app = make(&format!("{number}.app"), icon)?;
        std::fs::create_dir_all(app.join(folder))?;
        assert!(local_app(&app).is_some(), "{icon} {folder}");
        symlink(&lost, app.join(folder).join("test.icns"))?;
        assert_eq!(local_app(&app).is_some(), harmless, "{icon} {folder}");
    }
    assert!(local_app(&make("Up.app", "up/../test.icns")?).is_none());
    Ok(())
}

#[test]
fn icon_locality_leaves_other_folders_alone() -> anyhow::Result<()> {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir()?;
    let resources = dir.path().join("X.app/Contents/Resources");
    let adjacent = dir.path().join("adjacent");
    std::fs::create_dir_all(&resources)?;
    std::fs::create_dir(&adjacent)?;
    symlink("loop", adjacent.join("loop"))?;
    symlink(&adjacent, resources.join("unrelated"))?;
    assert!(local_app(&dir.path().join("X.app")).is_some());
    // The same folder counts once the icon lies in it.
    let info = r#"<plist version="1.0"><dict><key>CFBundleIconFiles</key><array><string>unrelated/a</string></array></dict></plist>"#;
    std::fs::write(dir.path().join("X.app/Contents/Info.plist"), info)?;
    assert!(local_app(&dir.path().join("X.app")).is_none());
    Ok(())
}

#[test]
fn icon_names_cost_little() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let app = dir.path().join("X.app");
    std::fs::create_dir_all(app.join("Contents"))?;
    let info = app.join("Contents/Info.plist");
    // A binary property list where each list holds the next one twice.
    let shared = |key: &str, lists: u8| {
        let text = |text: &str| [&[0x5f, 0x10, text.len() as u8], text.as_bytes()].concat();
        let mut objects = vec![vec![0xd1, 1, 2], text(key)];
        objects.extend((0..lists).map(|list| vec![0xa2, list + 3, list + 3]));
        objects.push(text("icons/a.icns"));
        let mut plist = b"bplist00".to_vec();
        let mut offsets = Vec::new();
        for object in &objects {
            offsets.extend((plist.len() as u16).to_be_bytes());
            plist.extend(object);
        }
        let table = plist.len() as u64;
        plist.extend(offsets);
        plist.extend([0, 0, 0, 0, 0, 0, 2, 1]);
        for number in [objects.len() as u64, 0, table] {
            plist.extend(number.to_be_bytes());
        }
        plist
    };
    std::fs::write(&info, shared("CFBundleIconFiles", 3))?;
    assert_eq!(
        native::icon_names(&std::fs::read(&info)?, &|_| Ok(()))?,
        ["icons/a.icns"; 8]
    );
    assert!(local_app(&app).is_some());
    // Quick Look would copy all 2^40 names, whatever they are for.
    for key in ["CFBundleIconFiles", "Other"] {
        std::fs::write(&info, shared(key, 40))?;
        assert!(local_app(&app).is_none(), "{key}");
    }
    // The same hidden in a set.
    let mut set = shared("Other", 1);
    let list = set.iter().position(|byte| *byte == 0xa2);
    set[list.context("No list")?] = 0xc2;
    std::fs::write(&info, set)?;
    assert!(local_app(&app).is_none());
    let long = "x".repeat(200_000);
    let plist = |entries: &str| format!(r#"<plist version="1.0"><dict>{entries}</dict></plist>"#);
    std::fs::write(
        &info,
        plist(&format!(
            "<key>CFBundleIconFile</key><string>{long}</string>"
        )),
    )?;
    assert!(local_app(&app).is_none());
    // Too large to be read at all.
    std::fs::write(&info, plist(&" ".repeat(1024 * 1024)))?;
    assert!(local_app(&app).is_none());
    Ok(())
}

#[test]
fn only_icon_keys_name_icons() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let app = dir.path().join("X.app");
    std::fs::create_dir_all(app.join("Contents"))?;
    let info = r#"<plist version="1.0"><dict>
        <key>CFBundleIconFile</key><string>a</string>
        <key>CFBundleIconFile-macos</key><string>b</string>
        <key>MyIconPreferences</key><string>../config</string>
        <key>Mine</key><dict><key>CFBundleIconFile</key><string>../config</string></dict>
        <key>CFBundleIcons~ipad</key><dict><key>CFBundlePrimaryIcon</key><dict>
            <key>MyIcon</key><string>../config</string>
            <key>CFBundleIconFiles</key><array><string>c</string></array>
        </dict></dict>
    </dict></plist>"#;
    let mut names = native::icon_names(info.as_bytes(), &|_| Ok(()))?;
    names.sort_unstable();
    assert_eq!(names, ["a", "b", "c"]);
    std::fs::write(app.join("Contents/Info.plist"), info)?;
    assert!(local_app(&app).is_some());
    // The variant for a Mac counts as well.
    let info = info.replace("MyIconPreferences", "CFBundleIconFile~mac");
    std::fs::write(app.join("Contents/Info-macos.plist"), info)?;
    assert!(local_app(&app).is_none());
    Ok(())
}
