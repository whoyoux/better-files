//! Turns photos and videos into other formats. Videos go through the bundled ffmpeg.
use crate::{archive, picture};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use std::{
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
};

const VIDEOS: &[&str] = &[
    "MP4", "MOV", "M4V", "MKV", "AVI", "WEBM", "WMV", "FLV", "MPG", "MPEG", "M2TS", "MTS", "3GP",
    "OGV", "GIF",
];
const PHOTOS: &[&str] = &[
    "PNG", "JPG", "JPEG", "WEBP", "HEIC", "HEIF", "AVIF", "BMP", "TIF", "TIFF", "CR2", "CR3",
    "NEF", "ARW", "DNG",
];

/// Video or photo, told by the upper-case extension. None for anything else.
pub fn is_video(kind: &str) -> Option<bool> {
    if VIDEOS.contains(&kind) {
        Some(true)
    } else {
        PHOTOS.contains(&kind).then_some(false)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum VideoFormat {
    H264,
    Hevc,
    Vp9,
    Gif,
    Audio,
}

impl VideoFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::H264 | Self::Hevc => "mp4",
            Self::Vp9 => "webm",
            Self::Gif => "gif",
            Self::Audio => "m4a",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "H.265",
            Self::Vp9 => "VP9",
            Self::Gif => "GIF",
            Self::Audio => "M4A",
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum PhotoFormat {
    Jpeg,
    Png,
    Webp,
}

impl PhotoFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "JPG",
            Self::Png => "PNG",
            Self::Webp => "WebP",
        }
    }
}

#[derive(Clone, Copy)]
pub struct VideoOptions {
    pub format: VideoFormat,
    /// Limit for the shorter side, so 1080 also suits vertical videos.
    pub side: Option<u32>,
    /// From 1 to 100.
    pub quality: u8,
    pub rate: Option<u32>,
    /// In kb/s. None leaves the sound out.
    pub audio: Option<u32>,
}

#[derive(Clone, Copy)]
pub struct PhotoOptions {
    pub format: PhotoFormat,
    /// Limit for the longer side.
    pub side: Option<u32>,
    /// From 1 to 100. PNG ignores it.
    pub quality: u8,
    pub metadata: bool,
}

#[derive(Clone, Copy)]
pub enum Options {
    Video(VideoOptions),
    Photo(PhotoOptions),
}

#[derive(Clone, Debug)]
pub struct Video {
    /// The name ffmpeg uses, such as "hevc".
    pub codec: String,
    /// As shown, after turning phone videos upright.
    pub size: (u32, u32),
    pub rate: f64,
    pub seconds: f64,
    /// Of the whole file, in kb/s.
    pub bitrate: Option<f64>,
    /// The curve of an HDR video, by its ffmpeg name.
    pub hdr: Option<&'static str>,
    pub audio: bool,
}

#[derive(Clone, Debug)]
pub enum Media {
    Video(Video),
    Photo((u32, u32)),
}

/// "4K HEVC" or "4032×3024".
pub fn describe(media: &Media) -> String {
    match media {
        Media::Video(video) => {
            let codec = match video.codec.as_str() {
                "h264" => "H.264".to_owned(),
                "hevc" => "H.265".to_owned(),
                other => other.to_uppercase(),
            };
            format!("{} {codec}", lines(video.size))
        }
        Media::Photo((width, height)) => format!("{width}×{height}"),
    }
}

fn lines((width, height): (u32, u32)) -> String {
    match width.min(height) {
        2160 => "4K".into(),
        side => format!("{side}p"),
    }
}

pub fn describe_result(media: &Media, options: &Options) -> String {
    match (media, options) {
        (Media::Video(_), Options::Video(o)) if o.format == VideoFormat::Audio => {
            o.format.name().into()
        }
        (Media::Video(video), Options::Video(o)) => {
            format!("{} {}", lines(shrink(video.size, o.side)), o.format.name())
        }
        (Media::Photo(size), Options::Photo(o)) => {
            let (width, height) = limit(*size, o.side);
            format!("{width}×{height} {}", o.format.name())
        }
        _ => String::new(),
    }
}

/// Video encoders need even sides.
fn shrink((width, height): (u32, u32), side: Option<u32>) -> (u32, u32) {
    let short = width.min(height).max(1);
    let scale = side.map_or(1., |side| (f64::from(side) / f64::from(short)).min(1.));
    let even = |length: u32| ((f64::from(length) * scale / 2.).round() as u32 * 2).max(2);
    (even(width), even(height))
}

fn limit((width, height): (u32, u32), side: Option<u32>) -> (u32, u32) {
    match side {
        Some(side) if width.max(height) > side => {
            let scale = f64::from(side) / f64::from(width.max(height));
            let fit = |length: u32| ((f64::from(length) * scale).round() as u32).max(1);
            (fit(width), fit(height))
        }
        _ => (width, height),
    }
}

/// How many bits a codec needs next to H.264 for the same look.
fn weight(codec: &str) -> f64 {
    match codec {
        "hevc" => 0.6,
        "vp9" => 0.6,
        "av1" => 0.5,
        "h264" => 1.,
        // Older codecs and those for editing. Their files can always get smaller.
        _ => 2.,
    }
}

/// In kb/s. Never more than the source is worth.
fn video_bitrate(video: &Video, options: &VideoOptions) -> f64 {
    let area = |(width, height): (u32, u32)| f64::from(width) * f64::from(height);
    let size = area(shrink(video.size, options.side));
    let codec = match options.format {
        VideoFormat::Hevc => "hevc",
        VideoFormat::Vp9 => "vp9",
        _ => "h264",
    };
    let rate = options
        .rate
        .map_or(video.rate, |rate| video.rate.min(rate.into()));
    let full_hd = 800. * (0.032 * f64::from(options.quality)).exp();
    let wanted = full_hd
        * (size / (1920. * 1080.)).powf(0.85)
        * (rate / 30.).max(0.2).powf(0.6)
        * weight(codec);
    let worth = video.bitrate.map_or(f64::MAX, |bitrate| {
        bitrate * weight(codec) / weight(&video.codec) * (size / area(video.size)).powf(0.85)
    });
    wanted.min(worth).max(60.)
}

/// About how large the result will be.
pub fn estimate(media: &Media, options: &Options, source: &crate::files::Entry) -> u64 {
    match (media, options) {
        (Media::Video(video), Options::Video(o)) => {
            let sound = o.audio.filter(|_| video.audio).unwrap_or(0);
            let bitrate = match o.format {
                VideoFormat::Audio => f64::from(sound),
                VideoFormat::Gif => {
                    let (width, height) = shrink(video.size, o.side);
                    let rate = o
                        .rate
                        .map_or(video.rate, |rate| video.rate.min(rate.into()));
                    f64::from(width) * f64::from(height) * rate * 3. / 1000.
                }
                _ => video_bitrate(video, o) + f64::from(sound),
            };
            (bitrate * video.seconds * 1000. / 8.) as u64
        }
        (Media::Photo(size), Options::Photo(o)) => {
            let (width, height) = limit(*size, o.side);
            let lossy = 0.35 * (0.02 * f64::from(o.quality)).exp();
            let bits = match o.format {
                PhotoFormat::Jpeg => lossy,
                PhotoFormat::Webp => lossy * 0.65,
                PhotoFormat::Png => 12.,
            };
            let guess = f64::from(width) * f64::from(height) * bits / 8.;
            // A compressed source tells how much detail there is to keep.
            let room = match (source.kind.as_str(), o.format) {
                (_, PhotoFormat::Png) => f64::MAX,
                ("JPG" | "JPEG", PhotoFormat::Jpeg) => 1.,
                ("JPG" | "JPEG", PhotoFormat::Webp) => 0.8,
                ("HEIC" | "HEIF" | "AVIF" | "WEBP", _) => 1.8,
                _ => f64::MAX,
            };
            let area = |(width, height): (u32, u32)| f64::from(width) * f64::from(height);
            let kept = area((width, height)) / area(*size).max(1.);
            guess.min(source.size.unwrap_or(0) as f64 * kept * room) as u64
        }
        _ => 0,
    }
}

/// Shared between the worker and the window.
#[derive(Default)]
pub struct Progress {
    cancel: AtomicBool,
    child: Mutex<Option<Child>>,
    /// Out of 1000.
    pub done: AtomicU32,
    /// Frames per second.
    pub speed: AtomicU32,
    pub written: AtomicU64,
}

impl Progress {
    pub fn cancel(&self) {
        self.cancel.store(true, Relaxed);
        if let Ok(mut child) = self.child.lock()
            && let Some(child) = child.as_mut()
        {
            let _ = child.kill();
        }
    }

    pub fn canceled(&self) -> bool {
        self.cancel.load(Relaxed)
    }

    fn check(&self) -> Result<()> {
        ensure!(!self.canceled(), tr!("Canceled"));
        Ok(())
    }
}

/// The copy beside the application. Development builds also look elsewhere.
fn ffmpeg() -> Result<Command> {
    static PATH: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        let mut places = vec![std::env::current_exe().ok()?.with_file_name(name)];
        if cfg!(debug_assertions) {
            places.push(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("target/ffmpeg")
                    .join(name),
            );
            places.push(Path::new("/opt/homebrew/bin").join(name));
        }
        places.into_iter().find(|path| path.is_file())
    });
    let path = PATH
        .as_ref()
        .context(tr!("ffmpeg is missing. Install Better Files again."))?;
    let mut command = Command::new(path);
    command.args(["-hide_banner", "-nostdin"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{
            BELOW_NORMAL_PRIORITY_CLASS, CREATE_NO_WINDOW,
        };
        command.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    Ok(command)
}

/// A media file must not be able to make ffmpeg open anything but local files.
fn input(command: &mut Command, path: &Path) {
    let mut name = std::ffi::OsString::from("file:");
    name.push(path);
    command
        .args(["-protocol_whitelist", "file", "-i"])
        .arg(name);
}

/// H.264 and H.265 encoders of this computer, best first. Windows has them in
/// graphics drivers, so only trying tells which ones work.
fn encoder(format: VideoFormat) -> Option<&'static [&'static str]> {
    static FOUND: [LazyLock<Option<&'static [&'static str]>>; 2] = [
        LazyLock::new(|| {
            first_working(&[
                &["h264_nvenc"],
                &["h264_amf"],
                &["h264_mf", "-hw_encoding", "1"],
                &["h264_mf"],
            ])
        }),
        LazyLock::new(|| {
            first_working(&[
                &["hevc_nvenc"],
                &["hevc_amf"],
                &["hevc_mf", "-hw_encoding", "1"],
                &["hevc_mf"],
            ])
        }),
    ];
    let hevc = format == VideoFormat::Hevc;
    if cfg!(target_os = "macos") {
        return Some(if hevc {
            &["hevc_videotoolbox", "-allow_sw", "1", "-tag:v", "hvc1"]
        } else {
            &["h264_videotoolbox", "-allow_sw", "1"]
        });
    }
    *FOUND[usize::from(hevc)]
}

fn first_working(choices: &[&'static [&'static str]]) -> Option<&'static [&'static str]> {
    choices.iter().copied().find(|choice| {
        ffmpeg().is_ok_and(|mut command| {
            command
                .args(["-loglevel", "quiet", "-f", "lavfi", "-i"])
                .arg("color=size=640x360:rate=30:duration=0.2")
                .args(["-pix_fmt", "nv12", "-c:v"])
                .args(*choice)
                .args(["-b:v", "1M", "-f", "null", "-"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        })
    })
}

/// Whether this computer can make videos in the format. Slow the first time.
pub fn can_encode(format: VideoFormat) -> bool {
    match format {
        VideoFormat::H264 | VideoFormat::Hevc => encoder(format).is_some(),
        _ => true,
    }
}

/// Reads what the file holds without decoding it.
pub fn probe(path: &Path, video: bool) -> Result<Media> {
    if !video {
        let size = imagesize::size(path).context(tr!("Could not read the picture"))?;
        let (width, height) = (size.width as u32, size.height as u32);
        return Ok(Media::Photo(if picture::orientation(path) > 4 {
            (height, width)
        } else {
            (width, height)
        }));
    }
    let mut command = ffmpeg()?;
    input(&mut command, path);
    // It complains about the missing output, after listing everything.
    let output = command.stdin(Stdio::null()).output()?;
    parse(&String::from_utf8_lossy(&output.stderr)).context(tr!("Could not read this video"))
}

fn parse(text: &str) -> Option<Media> {
    macro_rules! find {
        ($pattern:literal, $text:expr) => {{
            static PATTERN: LazyLock<regex::Regex> =
                LazyLock::new(|| regex::Regex::new($pattern).expect("a valid pattern"));
            PATTERN.captures($text)
        }};
    }
    let time = find!(r"(?m)^  Duration: (\d+):(\d+):([\d.]+)", text);
    let part = |index: usize| -> Option<f64> { time.as_ref()?.get(index)?.as_str().parse().ok() };
    let seconds = || Some(part(1)? * 3600. + part(2)? * 60. + part(3)?);
    let mut streams = text.split("\n  Stream #").skip(1).filter(|stream| {
        !stream
            .lines()
            .next()
            .unwrap_or("")
            .contains("(attached pic)")
    });
    let stream = streams.clone().find(|stream| {
        stream
            .lines()
            .next()
            .is_some_and(|line| line.contains(": Video: "))
    })?;
    let line = stream.lines().next()?;
    let size = find!(r", (\d+)x(\d+)(?:[ ,]|$)", line)?;
    let mut size = (size[1].parse().ok()?, size[2].parse().ok()?);
    if let Some(turn) = find!(r"rotation of (-?[\d.]+) degrees", stream)
        && let Ok(turn) = turn[1].parse::<f64>()
        && (turn.abs() - 90.).abs() < 45.
    {
        size = (size.1, size.0);
    }
    Some(Media::Video(Video {
        codec: find!(r": Video: (\w+)", line)?[1].to_owned(),
        size,
        rate: find!(r", ([\d.]+) fps", line)
            .and_then(|found| found[1].parse().ok())
            .unwrap_or(30.),
        seconds: seconds().unwrap_or(0.),
        bitrate: find!(r"(?m)^  Duration: .*bitrate: (\d+) kb/s", text)
            .and_then(|found| found[1].parse().ok()),
        hdr: ["smpte2084", "arib-std-b67"]
            .into_iter()
            .find(|curve| line.contains(curve)),
        audio: streams.any(|stream| {
            stream
                .lines()
                .next()
                .is_some_and(|line| line.contains(": Audio: "))
        }),
    }))
}

pub struct Output {
    pub path: PathBuf,
    pub bytes: u64,
}

/// Writes the result under a free name into the folder, by default beside the source.
pub fn run(
    source: &Path,
    media: &Media,
    options: &Options,
    folder: Option<&Path>,
    progress: &Progress,
) -> Result<Output> {
    progress.check()?;
    let folder = folder
        .or_else(|| source.parent())
        .context(tr!("Missing folder"))?;
    let stem = source.file_stem().context(tr!("Missing file name"))?;
    let stage = archive::stage(folder)?;
    let extension = match options {
        Options::Video(options) => options.format.extension(),
        Options::Photo(options) => options.format.extension(),
    };
    let draft = stage.path().join(format!("result.{extension}"));
    match (media, options) {
        (Media::Video(video), Options::Video(options)) => {
            convert_video(source, video, options, &draft, progress)?;
        }
        (Media::Photo(_), Options::Photo(options)) => {
            convert_photo(source, options, &draft, progress)?;
        }
        _ => bail!("Wrong options"),
    }
    progress.check()?;
    let bytes = draft.metadata()?.len();
    let path = archive::place(&draft, folder, stem, Some(extension.as_ref()))?;
    Ok(Output { path, bytes })
}

fn convert_photo(
    source: &Path,
    options: &PhotoOptions,
    draft: &Path,
    progress: &Progress,
) -> Result<()> {
    // WebP cannot be larger.
    let most = match options.format {
        PhotoFormat::Webp => 16383,
        _ => 65535,
    };
    let side = options.side.unwrap_or(most).min(most);
    let image = picture::decode(source, Some(side))?;
    progress.done.store(500, Relaxed);
    progress.check()?;
    let metadata = options.metadata.then(|| metadata(source)).flatten();
    std::fs::write(draft, encode(image, options, metadata)?)?;
    Ok(())
}

fn encode(
    mut image: RgbaImage,
    options: &PhotoOptions,
    metadata: Option<Vec<u8>>,
) -> Result<Vec<u8>> {
    let (width, height) = image.dimensions();
    let quality = options.quality.clamp(1, 100);
    let bytes = match options.format {
        PhotoFormat::Jpeg => {
            // JPG has no transparency, and white is what it usually lies on.
            for pixel in image.pixels_mut() {
                let alpha = u32::from(pixel[3]);
                if alpha != 255 {
                    for channel in &mut pixel.0[..3] {
                        *channel =
                            ((u32::from(*channel) * alpha + 255 * (255 - alpha)) / 255) as u8;
                    }
                }
            }
            let mut bytes = Vec::new();
            let mut encoder = jpeg_encoder::Encoder::new(&mut bytes, quality);
            encoder.set_sampling_factor(if quality > 90 {
                jpeg_encoder::SamplingFactor::F_1_1
            } else {
                jpeg_encoder::SamplingFactor::F_2_2
            });
            encoder.set_optimized_huffman_tables(true);
            if let Some(metadata) = &metadata {
                encoder.add_exif_metadata(metadata)?;
            }
            encoder.encode(
                &image,
                width as u16,
                height as u16,
                jpeg_encoder::ColorType::Rgba,
            )?;
            return Ok(bytes);
        }
        PhotoFormat::Png => {
            let mut bytes = Vec::new();
            image::DynamicImage::from(image).write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )?;
            bytes
        }
        PhotoFormat::Webp => {
            let mut config =
                webp::WebPConfig::new().map_err(|_| anyhow::anyhow!("WebP is not available"))?;
            config.quality = quality.into();
            config.thread_level = 1;
            webp::Encoder::from_rgba(&image, width, height)
                .encode_advanced(&config)
                .map_err(|error| anyhow::anyhow!("{error:?}"))?
                .to_vec()
        }
    };
    let Some(metadata) = metadata else {
        return Ok(bytes);
    };
    use img_parts::{DynImage, ImageEXIF};
    let mut file = DynImage::from_bytes(bytes.into())?.context("Unknown picture")?;
    file.set_exif(Some(metadata.into()));
    Ok(file.encoder().bytes().to_vec())
}

/// When and where a photo was taken. The result is already upright, so that entry is reset.
fn metadata(source: &Path) -> Option<Vec<u8>> {
    let mut file = BufReader::new(std::fs::File::open(source).ok()?);
    let found = exif::Reader::new().read_from_container(&mut file).ok()?;
    let mut data = found.buf().to_vec();
    // Whole raw and TIFF files come back here. Only a real block fits in a JPG.
    if data.len() > 65_000 {
        return None;
    }
    let little = data.starts_with(b"II");
    let short = |data: &[u8], at: usize| -> Option<u16> {
        let bytes = data.get(at..at + 2)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let start = data.get(4..8)?.try_into().ok()?;
    let start = if little {
        u32::from_le_bytes(start)
    } else {
        u32::from_be_bytes(start)
    } as usize;
    for index in 0..usize::from(short(&data, start)?) {
        let entry = start + 2 + index * 12;
        if short(&data, entry)? == 0x0112 {
            let upright = if little { [1, 0] } else { [0, 1] };
            data.get_mut(entry + 8..entry + 10)?
                .copy_from_slice(&upright);
        }
    }
    Some(data)
}

/// Keeps the computer from falling asleep during a long conversion.
struct Awake(#[cfg(target_os = "macos")] Option<Child>);

impl Awake {
    fn new() -> Self {
        #[cfg(target_os = "macos")]
        return Self(
            Command::new("/usr/bin/caffeinate")
                .args(["-i", "-w", &std::process::id().to_string()])
                .spawn()
                .ok(),
        );
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::*;
            // SAFETY: only changes a flag of this thread.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            Self()
        }
    }
}

impl Drop for Awake {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::*;
            // SAFETY: only changes a flag of this thread.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
        }
    }
}

fn arguments(command: &mut Command, video: &Video, options: &VideoOptions) -> Result<()> {
    let sound = options.audio.filter(|_| video.audio);
    if options.format == VideoFormat::Audio {
        let bitrate = sound.context(tr!("This video has no sound"))?;
        command.args(["-map", "0:a:0", "-vn", "-c:a", "aac", "-b:a"]);
        command.arg(format!("{bitrate}k"));
        return Ok(());
    }
    // VideoToolbox can keep HDR. Elsewhere it would look washed out.
    let keep_hdr =
        video.hdr.is_some() && options.format == VideoFormat::Hevc && cfg!(target_os = "macos");
    let mut filters = Vec::new();
    if let Some(rate) = options
        .rate
        .filter(|&rate| f64::from(rate) + 0.5 < video.rate)
    {
        filters.push(format!("fps={rate}"));
    }
    let (width, height) = shrink(video.size, options.side);
    let resize = (width, height) != video.size;
    if let Some(curve) = video.hdr.filter(|_| !keep_hdr) {
        filters.push(format!(
            "zscale=w={width}:h={height}:tin={curve}:pin=bt2020:min=bt2020nc:t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,\
             tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:r=tv"
        ));
    } else if resize {
        filters.push(format!("scale={width}:{height}"));
    }
    if options.format == VideoFormat::Gif {
        // A palette for every frame needs no memory for the whole video.
        filters
            .push("split[a][b];[a]palettegen=stats_mode=single[p];[b][p]paletteuse=new=1".into());
        command.args(["-map", "0:V:0", "-an", "-vf", &filters.join(",")]);
        return Ok(());
    }
    filters.push(format!(
        "format={}",
        if keep_hdr { "p010le" } else { "yuv420p" }
    ));
    command.args(["-map", "0:V:0", "-map", "0:a:0?", "-vf", &filters.join(",")]);
    let bitrate = video_bitrate(video, options);
    if options.format == VideoFormat::Vp9 {
        // About five times faster than "good", and measured just as close to the source.
        command.args([
            "-c:v",
            "libvpx-vp9",
            "-deadline",
            "realtime",
            "-cpu-used",
            "5",
        ]);
        command.args(["-row-mt", "1", "-tile-columns", "2", "-threads", "16"]);
    } else {
        let encoder = encoder(options.format)
            .with_context(|| tr!("This computer cannot make {} videos", options.format.name()))?;
        command.arg("-c:v").args(encoder);
        command.args(["-movflags", "+faststart"]);
    }
    command.arg("-b:v").arg(format!("{bitrate:.0}k"));
    command.arg("-maxrate").arg(format!("{:.0}k", bitrate * 2.));
    command.arg("-bufsize").arg(format!("{:.0}k", bitrate * 4.));
    match sound {
        None => command.arg("-an"),
        Some(sound) => {
            let codec = match options.format {
                VideoFormat::Vp9 => "libopus",
                _ => "aac",
            };
            command.args(["-c:a", codec, "-ac", "2", "-b:a", &format!("{sound}k")])
        }
    };
    Ok(())
}

fn convert_video(
    source: &Path,
    video: &Video,
    options: &VideoOptions,
    draft: &Path,
    progress: &Progress,
) -> Result<()> {
    let _awake = Awake::new();
    let mut command = ffmpeg()?;
    command.args(["-loglevel", "error", "-nostats", "-stats_period", "0.2"]);
    command.args(["-progress", "pipe:1", "-hwaccel", "auto"]);
    input(&mut command, source);
    arguments(&mut command, video, options)?;
    let mut child = command
        .args(["-sn", "-dn"])
        .arg(draft)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context(tr!("Could not start ffmpeg"))?;
    let output = child.stdout.take().context("No output")?;
    let mut errors = child.stderr.take().context("No output")?;
    if let Ok(mut place) = progress.child.lock() {
        *place = Some(child);
    }
    // Canceled in the moment before there was anything to stop.
    if progress.canceled() {
        progress.cancel();
    }
    // Read on the side, because a full pipe would stop ffmpeg.
    let errors = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = errors.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    for line in BufReader::new(output).lines() {
        let line = line?;
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let Ok(value) = value.trim().parse::<f64>() else {
            continue;
        };
        match key {
            "out_time_us" if video.seconds > 0. => {
                let done = value / 1000. / video.seconds;
                progress.done.store(done.clamp(0., 999.) as u32, Relaxed);
            }
            "fps" => progress.speed.store(value as u32, Relaxed),
            "total_size" => progress.written.store(value as u64, Relaxed),
            _ => {}
        }
    }
    let child = progress
        .child
        .lock()
        .ok()
        .and_then(|mut place| place.take());
    let status = child.context("No process")?.wait()?;
    let errors = errors.join().unwrap_or_default();
    progress.check()?;
    if !status.success() {
        // "[h264 @ 0x7f…] message" says more to people without the address.
        let last = errors.lines().rfind(|line| !line.trim().is_empty());
        let last = last.unwrap_or("ffmpeg").trim();
        bail!(tr!(
            "Could not convert: {}",
            last.rsplit_once("] ").map_or(last, |(_, text)| text)
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turned_photo_with_a_date_becomes_upright_in_every_format() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("zdjęcie 1.jpg");
        // The left half is red. Turned right by the camera note, red ends up on top.
        let picture = RgbaImage::from_fn(640, 480, |x, _| {
            image::Rgba(if x < 320 {
                [220, 20, 20, 255]
            } else {
                [20, 20, 220, 255]
            })
        });
        let mut field = exif::experimental::Writer::new();
        let note = |tag, value| exif::Field {
            tag,
            ifd_num: exif::In::PRIMARY,
            value,
        };
        let turned = note(exif::Tag::Orientation, exif::Value::Short(vec![6]));
        let date = b"2026:12:22 12:00:00".to_vec();
        let date = note(exif::Tag::DateTime, exif::Value::Ascii(vec![date]));
        field.push_field(&turned);
        field.push_field(&date);
        let mut data = std::io::Cursor::new(Vec::new());
        field.write(&mut data, false)?;
        let mut options = PhotoOptions {
            format: PhotoFormat::Jpeg,
            side: None,
            quality: 85,
            metadata: true,
        };
        std::fs::write(&source, encode(picture, &options, Some(data.into_inner()))?)?;
        let media = probe(&source, false)?;
        assert!(matches!(media, Media::Photo((480, 640))));
        options.side = Some(320);
        for format in [PhotoFormat::Jpeg, PhotoFormat::Png, PhotoFormat::Webp] {
            options.format = format;
            let output = run(
                &source,
                &media,
                &Options::Photo(options),
                None,
                &Progress::default(),
            )?;
            assert!(source.exists());
            assert_eq!(output.path.extension(), Some(format.extension().as_ref()));
            let image = picture::decode(&output.path, None)?;
            assert_eq!(image.dimensions(), (240, 320));
            assert!(image[(120, 20)][0] > 180 && image[(120, 300)][2] > 180);
            let file = std::fs::File::open(&output.path)?;
            let kept = exif::Reader::new().read_from_container(&mut BufReader::new(file))?;
            assert!(
                kept.get_field(exif::Tag::DateTime, exif::In::PRIMARY)
                    .is_some()
            );
            assert_eq!(picture::orientation(&output.path), 1);
        }
        assert_eq!(dir.path().read_dir()?.count(), 4);
        Ok(())
    }

    #[test]
    fn a_video_is_made_in_every_format_and_leaves_nothing_when_canceled() -> Result<()> {
        // Built by scripts/ffmpeg.sh. A plain checkout has none.
        let Ok(mut command) = ffmpeg() else {
            return Ok(());
        };
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("film ąę.mkv");
        let made = command
            .args(["-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=1280x720:rate=50:duration=2")
            .args(["-f", "lavfi", "-i", "sine=duration=2"])
            .args(["-c:v", "mpeg4", "-q:v", "3", "-c:a", "aac"])
            .arg(&source)
            .status()?;
        assert!(made.success());
        let media = probe(&source, true)?;
        let mut options = VideoOptions {
            format: VideoFormat::H264,
            side: Some(360),
            quality: 60,
            rate: Some(25),
            audio: Some(128),
        };
        for format in [
            VideoFormat::H264,
            VideoFormat::Hevc,
            VideoFormat::Vp9,
            VideoFormat::Gif,
            VideoFormat::Audio,
        ] {
            if !can_encode(format) {
                eprintln!("no encoder for {}", format.name());
                continue;
            }
            options.format = format;
            let progress = Progress::default();
            let output = run(&source, &media, &Options::Video(options), None, &progress)
                .with_context(|| format.name())?;
            if format != VideoFormat::Audio {
                let Media::Video(video) = probe(&output.path, true)? else {
                    bail!("not a video");
                };
                assert_eq!(video.size, (640, 360));
                assert_eq!(video.rate, 25.);
                assert_eq!(video.audio, format != VideoFormat::Gif);
            }
        }
        let before = dir.path().read_dir()?.count();
        let progress = Progress::default();
        progress.cancel();
        assert!(run(&source, &media, &Options::Video(options), None, &progress).is_err());
        assert_eq!(dir.path().read_dir()?.count(), before);
        Ok(())
    }
}
