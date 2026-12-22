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
    #[cfg(target_os = "macos")]
    {
        const DATALESS: u32 = 0x4000_0000;
        std::os::macos::fs::MetadataExt::st_flags(&meta) & DATALESS == 0
    }
    #[cfg(windows)]
    {
        const OFFLINE_OR_RECALL: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
        std::os::windows::fs::MetadataExt::file_attributes(&meta) & OFFLINE_OR_RECALL == 0
    }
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

/// Applies the eight ways a camera can be held.
#[cfg(windows)]
fn upright(image: Bitmap, orientation: u32) -> Bitmap {
    use image::imageops::*;
    match orientation {
        2 => flip_horizontal(&image),
        3 => rotate180(&image),
        4 => flip_vertical(&image),
        5 => flip_horizontal(&rotate90(&image)),
        6 => rotate90(&image),
        7 => flip_horizontal(&rotate270(&image)),
        8 => rotate270(&image),
        _ => image,
    }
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

#[cfg(target_os = "macos")]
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

#[cfg(windows)]
mod native {
    use super::*;
    use anyhow::{Context, ensure};
    use windows::{
        Data::Pdf::{PdfDocument, PdfPageRenderOptions},
        Storage::{
            StorageFile,
            Streams::{DataReader, InMemoryRandomAccessStream},
        },
        Win32::{
            Foundation::{GENERIC_READ, SIZE},
            Graphics::Gdi::{
                BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS,
                DeleteDC, DeleteObject, GetDIBits, GetObjectW, HBITMAP,
            },
            Graphics::Imaging::*,
            System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            System::Com::{COINIT, COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED},
            System::Com::{CoInitializeEx, CoUninitialize},
            UI::Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
            },
        },
        core::{HSTRING, Interface},
    };

    /// Shell handlers need a COM apartment, which GPUI's shared workers must not get.
    fn with_com<T: Send>(
        kind: COINIT,
        task: impl FnOnce() -> anyhow::Result<T> + Send,
    ) -> anyhow::Result<T> {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    // SAFETY: a fresh thread, balanced below after every COM object is gone.
                    unsafe { CoInitializeEx(None, kind) }.ok()?;
                    let result = task();
                    unsafe { CoUninitialize() };
                    result
                })
                .join()
        })
        .map_err(|_| anyhow::anyhow!(tr!("Preview failed")))?
    }

    pub fn thumbnail(path: &Path, size: u32) -> anyhow::Result<Bitmap> {
        let name = HSTRING::from(path.as_os_str());
        with_com(COINIT_APARTMENTTHREADED, || {
            let side = size as i32;
            // SAFETY: name is a valid string and the bitmap is freed exactly once.
            unsafe {
                let item: IShellItemImageFactory = SHCreateItemFromParsingName(&name, None)?;
                let bitmap = item.GetImage(SIZE { cx: side, cy: side }, SIIGBF_THUMBNAILONLY)?;
                let image = read(bitmap);
                let _ = DeleteObject(bitmap.into());
                image
            }
        })
    }

    unsafe fn read(bitmap: HBITMAP) -> anyhow::Result<Bitmap> {
        unsafe {
            let mut shape = BITMAP::default();
            let length = size_of::<BITMAP>() as i32;
            ensure!(
                GetObjectW(bitmap.into(), length, Some((&raw mut shape).cast())) != 0
                    && shape.bmWidth > 0
                    && shape.bmHeight > 0,
                tr!("Could not read the picture")
            );
            let (width, height) = (shape.bmWidth, shape.bmHeight);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    // Negative means rows from the top.
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = vec![0u8; width as usize * height as usize * 4];
            let screen = CreateCompatibleDC(None);
            let rows = GetDIBits(
                screen,
                bitmap,
                0,
                height as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(screen);
            ensure!(rows == height, tr!("Could not read the picture"));
            // Opaque pictures often come with an unused, zeroed alpha channel.
            if pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
            }
            straighten(&mut pixels);
            Bitmap::from_raw(width as u32, height as u32, pixels)
                .context(tr!("Could not read the picture"))
        }
    }

    pub fn decode(path: &Path, limit: Option<u32>) -> anyhow::Result<Bitmap> {
        let name = HSTRING::from(path.as_os_str());
        let orientation = orientation(path);
        with_com(COINIT_MULTITHREADED, || {
            // SAFETY: plain COM calls with valid arguments; the buffer has room for every row.
            unsafe {
                let factory: IWICImagingFactory =
                    CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
                let frame = factory
                    .CreateDecoderFromFilename(
                        &name,
                        None,
                        GENERIC_READ,
                        WICDecodeMetadataCacheOnDemand,
                    )
                    .and_then(|decoder| decoder.GetFrame(0))
                    .context(tr!("Windows cannot read this kind of picture"))?;
                let format = |source: &IWICBitmapSource| -> windows::core::Result<_> {
                    let converter = factory.CreateFormatConverter()?;
                    converter.Initialize(
                        source,
                        &GUID_WICPixelFormat32bppBGRA,
                        WICBitmapDitherTypeNone,
                        None,
                        0.,
                        WICBitmapPaletteTypeCustom,
                    )?;
                    converter.cast::<IWICBitmapSource>()
                };
                let source = match to_srgb(&factory, &frame) {
                    Some(source) => source,
                    None => format(&frame.cast()?)?,
                };
                let (mut width, mut height) = (0, 0);
                source.GetSize(&mut width, &mut height)?;
                ensure!(width > 0 && height > 0, tr!("Could not read the picture"));
                let shape = match limit {
                    Some(limit) if width.max(height) > limit => {
                        fit((width.into(), height.into()), (limit, limit))
                    }
                    _ => (width, height),
                };
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(
                    &source,
                    shape.0,
                    shape.1,
                    WICBitmapInterpolationModeHighQualityCubic,
                )?;
                let mut pixels = vec![0u8; shape.0 as usize * shape.1 as usize * 4];
                format(&scaler.cast()?)?.CopyPixels(std::ptr::null(), shape.0 * 4, &mut pixels)?;
                let image = Bitmap::from_raw(shape.0, shape.1, pixels)
                    .context(tr!("Could not read the picture"))?;
                Ok(upright(image, orientation))
            }
        })
    }

    /// Pictures with their own color profile. None when there is nothing to change.
    unsafe fn to_srgb(
        factory: &IWICImagingFactory,
        frame: &IWICBitmapFrameDecode,
    ) -> Option<IWICBitmapSource> {
        unsafe {
            let own = factory.CreateColorContext().ok()?;
            let mut count = 0;
            frame
                .GetColorContexts(&mut [Some(own.clone())], &mut count)
                .ok()?;
            if count == 0 {
                return None;
            }
            let srgb = factory.CreateColorContext().ok()?;
            srgb.InitializeFromExifColorSpace(1).ok()?;
            let transform = factory.CreateColorTransformer().ok()?;
            transform
                .Initialize(frame, &own, &srgb, &GUID_WICPixelFormat32bppBGRA)
                .ok()?;
            transform.cast().ok()
        }
    }

    pub fn pdf_page(path: &Path, page: usize, size: (u32, u32)) -> anyhow::Result<(Bitmap, usize)> {
        let name = HSTRING::from(path.as_os_str());
        with_com(COINIT_MULTITHREADED, || {
            let file = StorageFile::GetFileFromPathAsync(&name)?.join()?;
            let document = PdfDocument::LoadFromFileAsync(&file)?
                .join()
                .context(tr!("Could not read this PDF"))?;
            let count = document.PageCount()? as usize;
            ensure!(page < count, "No such page");
            let page = document.GetPage(page as u32)?;
            let shape = page.Size()?;
            ensure!(
                shape.Width > 0. && shape.Height > 0.,
                tr!("This page is empty")
            );
            let (width, height) = fit((shape.Width.into(), shape.Height.into()), size);
            let options = PdfPageRenderOptions::new()?;
            options.SetDestinationWidth(width)?;
            options.SetDestinationHeight(height)?;
            let stream = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&stream, &options)?
                .join()?;
            let length = stream.Size()? as u32;
            let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
            reader.LoadAsync(length)?.join()?;
            let mut bytes = vec![0; length as usize];
            reader.ReadBytes(&mut bytes)?;
            // The default output is PNG.
            let mut image = image::load_from_memory(&bytes)?.into_rgba8();
            image.pixels_mut().for_each(|pixel| pixel.0.swap(0, 2));
            Ok((image, count))
        })
    }
}
