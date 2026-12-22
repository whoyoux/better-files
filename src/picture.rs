//! Pictures of files, drawn by the system so every format it knows works.
use image::RgbaImage;
use std::path::Path;

// Pixels are BGRA with straight alpha, the layout GPUI draws.
type Bitmap = RgbaImage;

/// A file's own content no larger than `size` pixels, never a generic icon.
/// Blocks while the system draws it.
pub fn thumbnail(path: &Path, size: u32) -> anyhow::Result<Bitmap> {
    native::thumbnail(path, size)
}

/// False for files whose content would have to be downloaded first.
pub fn is_local(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    const DATALESS: u32 = 0x4000_0000;
    std::os::macos::fs::MetadataExt::st_flags(&meta) & DATALESS == 0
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
    use anyhow::{Context, ensure};
    use objc2::{AnyThread, rc::autoreleasepool};
    use objc2_core_foundation::{
        CFBoolean, CFDictionary, CFNumber, CFType, CFURL, CGPoint, CGRect, CGSize,
    };
    use objc2_core_graphics::*;
    use objc2_foundation::{NSError, NSURL};
    use objc2_image_io::*;
    use objc2_quick_look_thumbnailing::*;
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
                        draw(shape, |context, whole| {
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
                        QLThumbnailGenerationRequestRepresentationTypes::Thumbnail,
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
