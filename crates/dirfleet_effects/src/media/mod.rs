//! Thumbnails and previews of images and videos, for every shell: decoding,
//! the disk cache, `FFmpeg` posters and overviews, and (on Windows) the
//! shell's own thumbnails.
//!
//! What the app around it decides is set at start: where the cache and
//! downloaded tools live ([`configure`]), how notices reach the user
//! ([`set_notifier`]) and which video frame the user chose as a thumbnail
//! ([`set_chosen_frames`]). The effect handlers set the folders (from what
//! the shell gives them) and the choices; nothing else does.
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    reason = "the media service's parts serve each other and the shells' asset schedulers; they were crate-private in the egui app"
)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, Instant};

#[cfg(all(windows, not(any(test, feature = "test-support"))))]
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
#[cfg(all(windows, not(any(test, feature = "test-support"))))]
use std::sync::mpsc;
#[cfg(all(windows, not(any(test, feature = "test-support"))))]
use std::thread;

use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, Frame, RgbaImage};

pub mod cache;
pub mod decode;
pub mod failures;
pub mod ffmpeg_install;
pub mod info;
pub mod kinds;
#[cfg(target_os = "macos")]
mod macos;
pub mod process;
pub mod sprite;
pub mod video;

#[cfg(target_os = "macos")]
pub use macos::video_poster as video_poster_native;

/// Whether video animated previews are written as contact-strip JPEG sprite
/// sheets (`_strip_v1_*.jpg`). Defaults on where shells support GPU UV/layer
/// stepping (macOS, Linux, and egui). Windows `WinUI` can turn this off if it
/// needs GIF files directly.
static SPRITE_VIDEOS: AtomicBool = AtomicBool::new(cfg!(not(windows)));

/// Enables or disables contact-strip JPEG sprite sheets for video previews.
pub fn set_sprite_sheet_videos(enabled: bool) {
    SPRITE_VIDEOS.store(enabled, std::sync::atomic::Ordering::Release);
}

fn sprite_sheet_videos_enabled() -> bool {
    SPRITE_VIDEOS.load(std::sync::atomic::Ordering::Acquire)
}

use process::MediaError;
use video::SourceKey;

/// Where the media service keeps its files.
#[derive(Debug, Clone)]
pub struct MediaDirs {
    /// Thumbnails go in `thumbnails` below it.
    pub cache: PathBuf,
    /// Downloaded `FFmpeg` goes in `ffmpeg` below it.
    pub data: PathBuf,
}

static DIRS: RwLock<Option<MediaDirs>> = RwLock::new(None);

/// Sets where the cache and downloaded tools live. The effect handlers do
/// this as they are made; it must come before the first thumbnail.
pub fn configure(dirs: MediaDirs) {
    *DIRS.write().unwrap_or_else(PoisonError::into_inner) = Some(dirs);
}

/// The configured folders, or ones in the temporary folder.
pub fn dirs() -> MediaDirs {
    DIRS.read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_else(|| {
            let root = std::env::temp_dir().join("dirfleet-media");
            MediaDirs {
                cache: root.clone(),
                data: root,
            }
        })
}

/// How serious a notice is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    Info,
    Success,
    Warning,
}

type Notifier = dyn Fn(Notice, &str) + Send + Sync;
static NOTIFIER: RwLock<Option<Box<Notifier>>> = RwLock::new(None);

/// Sets how notices (`FFmpeg` being downloaded, for one) reach the user,
/// replacing the earlier way.
pub fn set_notifier(notify: impl Fn(Notice, &str) + Send + Sync + 'static) {
    *NOTIFIER.write().unwrap_or_else(PoisonError::into_inner) = Some(Box::new(notify));
}

#[cfg_attr(any(test, feature = "test-support"), allow(dead_code))]
pub(crate) fn notify(level: Notice, text: &str) {
    match NOTIFIER
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
    {
        Some(notify) => notify(level, text),
        None => log::info!("{text}"),
    }
}

type ChosenFrames = dyn Fn(&Path, u128, u64) -> Option<Duration> + Send + Sync;
static CHOSEN_FRAMES: RwLock<Option<Box<ChosenFrames>>> = RwLock::new(None);

/// Sets where the frame a user chose as a video's thumbnail is looked up:
/// the effects' thumbnail choices do, as they are installed.
///
/// The lookup maps `(path, revision, size)` to the moment in the video.
pub fn set_chosen_frames(
    lookup: impl Fn(&Path, u128, u64) -> Option<Duration> + Send + Sync + 'static,
) {
    *CHOSEN_FRAMES
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Some(Box::new(lookup));
}

/// The frame chosen as the video's thumbnail, if any.
pub fn chosen_frame(path: &Path, revision: u128, size: u64) -> Option<Duration> {
    CHOSEN_FRAMES
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()?(path, revision, size)
}

pub const VIDEO_PREVIEW_FRAMES: u32 = 12;

pub const VIDEO_PREVIEW_FRAME_DELAY: Duration = Duration::from_millis(250);

/// The whole budget for one image thumbnail or video poster.
pub const THUMBNAIL_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub name: String,
    pub width: usize,
    pub height: usize,
    pub rgba: Arc<[u8]>,
}

impl DecodedImage {
    pub fn byte_len(&self) -> usize {
        self.rgba.len()
    }
}

#[derive(Debug, Clone)]
pub struct DecodedAnimation {
    pub frames: Vec<DecodedImage>,
    pub frame_delays: Vec<Duration>,
    pub source_timestamps: Vec<Duration>,
}

impl DecodedAnimation {
    pub fn byte_len(&self) -> usize {
        self.frames.iter().map(DecodedImage::byte_len).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimatedSourceKind {
    Gif,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThumbnailKind {
    Image,
    Video,
}

pub fn thumbnail_kind(path: &Path) -> Option<ThumbnailKind> {
    // A GIF's thumbnail is its first frame, like any other image.
    kinds::media_kind(path).map(|kind| match kind {
        kinds::MediaKind::Image | kinds::MediaKind::AnimatedImage => ThumbnailKind::Image,
        kinds::MediaKind::Video => ThumbnailKind::Video,
    })
}

/// The thumbnail of an image or video: from our disk cache when it is still
/// current, otherwise decoded (or, for video, sampled) and cached.
pub fn load_or_generate_thumbnail(
    source_path: &Path,
    kind: ThumbnailKind,
    target_edge: u32,
    source_revision: u128,
    source_size: u64,
    cancel: &AtomicBool,
) -> Result<DecodedImage, MediaError> {
    let source = SourceKey::resolve(source_path, source_revision, source_size);
    // Choices are kept under the version of the file the listing showed.
    let chosen = if kind == ThumbnailKind::Video {
        chosen_frame(source_path, source_revision, source_size)
    } else {
        None
    };
    thumbnail_for_source(
        &source,
        source_path,
        kind,
        target_edge,
        chosen,
        false,
        cancel,
    )
}

/// [`load_or_generate_thumbnail`] for a source already read from the disk.
///
/// The source's revision and size ([`SourceKey::resolve`]) name the cache
/// entry. `chosen` is the frame the user picked for a video's thumbnail;
/// `poster_checked` says the caller looked for a cached poster already.
pub fn thumbnail_for_source(
    source: &SourceKey,
    source_path: &Path,
    kind: ThumbnailKind,
    target_edge: u32,
    chosen: Option<Duration>,
    poster_checked: bool,
    cancel: &AtomicBool,
) -> Result<DecodedImage, MediaError> {
    let deadline = Instant::now() + THUMBNAIL_DEADLINE;
    process::check(cancel, deadline)?;
    // Nothing larger is kept: a cached file past it would not be read back.
    let target_edge = target_edge.min(video::MAX_EDGE);
    let name = source_path.to_string_lossy().into_owned();
    let (source_revision, source_size) = (source.revision, source.size);
    // Without a revision (metadata unavailable) we can't tell a stale cache
    // entry from a current one, so the disk cache is skipped.
    let cacheable = source_revision != 0;
    if source.settling() {
        return Err(SourceKey::still_written());
    }
    // A file kept online would be downloaded by reading it.
    let online = crate::walk::kept_online(source_path);
    let path = cache::thumbnail_cache_path(source_path, target_edge, source_revision, source_size);
    if kind == ThumbnailKind::Video
        && !online
        && let Some(at) = chosen
    {
        // The shell's poster can't show the chosen frame, so it is skipped.
        let _access_time = crate::access_time::PreserveAccessTime::new(source_path);
        let path = cacheable.then(|| {
            cache::chosen_poster_cache_path(
                source_path,
                target_edge,
                source_revision,
                source_size,
                at.as_millis() as u64,
            )
        });
        return video::chosen_poster(source, target_edge, at, path, cancel);
    }
    if kind == ThumbnailKind::Video {
        if !poster_checked
            && let Some(image) = video::cached_poster_image(source, target_edge, cancel)
        {
            // Posters made while building an overview live only in memory;
            // save them once so they survive a restart, without rewriting
            // the file on every hit.
            if cacheable && !path.is_file() {
                video::schedule_poster_cache(source.clone(), path, target_edge, image.clone());
            }
            return Ok(image);
        }
    } else if cacheable && let Some(cached) = cache::cached_variant(&path) {
        if let Some(image) = decode::cached_thumbnail(&cached, name.clone()) {
            cache::touch(&cached);
            return Ok(image);
        }
        let _ = fs::remove_file(&cached);
    }
    if online {
        return kept_online_thumbnail(source_path, target_edge, source, cacheable);
    }
    // Making a thumbnail must not count as the user opening the file.
    let _access_time = crate::access_time::PreserveAccessTime::new(source_path);
    let image = match kind {
        ThumbnailKind::Video => {
            let still =
                cache::still_cache_path(source_path, target_edge, source_revision, source_size);
            if let Some(image) = generate_shell_poster(source_path, target_edge, &still, cacheable)
            {
                return Ok(image);
            }
            // Looked for in the cache above (or by the caller).
            video::generate_poster(source, target_edge, cancel, cacheable.then(|| path.clone()))?
        }
        ThumbnailKind::Image => {
            // ImageIO writes the cached thumbnail itself, scaled as it
            // decodes; reading that small file back is cheap. Only for the
            // formats where it is faster (JPEG) or the only decoder (HEIC).
            #[cfg(target_os = "macos")]
            if cacheable
                && macos::decodes_best(source_path)
                && let Some(file) = macos::image_thumbnail(source_path, target_edge, &path)
                && let Some(image) = decode::cached_thumbnail(&file, name.clone())
            {
                return Ok(image);
            }
            // Decoding can't be interrupted, so the budget is checked before
            // it; once the pixels exist they are kept, however long it took,
            // or a slow file would be decoded again on every retry.
            let image = match decode::thumbnail_from_source(source_path, target_edge) {
                Ok(image) => image,
                // Too large to decode whole: the system's decoder scales as
                // it reads.
                Err(error) if error.kind == process::ErrorKind::Limit => {
                    return system_thumbnail(source_path, target_edge, source, &path, cacheable)
                        .ok_or(error);
                }
                Err(error) => return Err(error),
            };
            // Encoded, and the disk asked, before the publication lock, which
            // the interface takes too; under it only an invalidation since
            // (in memory) is checked.
            if cacheable
                && let Some((bytes, ext)) = cache::encode_thumbnail(&image)
                && source.unchanged()
            {
                let publication = video::PUBLICATION
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let written = source
                    .current()
                    .then(|| cache::publish_thumbnail(&path, &bytes, ext))
                    .flatten();
                drop(publication);
                if let Some(written) = written {
                    cache::note_write(&written);
                }
            }
            decode::decoded_from_dynamic(&image, name)
        }
    };
    // A finished thumbnail is not thrown away for being late; only one
    // nobody wants any more is.
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err(MediaError::new(
            process::ErrorKind::Cancelled,
            "Preview cancelled",
        ));
    }
    Ok(image)
}

/// An image's thumbnail made by the system (the Windows Shell, `ImageIO`),
/// for one our decoder won't take whole. `path` is where our own would be
/// cached.
#[allow(
    unused_variables,
    clippy::missing_const_for_fn,
    reason = "each platform's decoder takes what it needs; elsewhere there is none"
)]
fn system_thumbnail(
    source_path: &Path,
    edge: u32,
    source: &SourceKey,
    path: &Path,
    cacheable: bool,
) -> Option<DecodedImage> {
    #[cfg(target_os = "macos")]
    if cacheable {
        let file = macos::image_thumbnail(source_path, edge, path)?;
        return decode::cached_thumbnail(&file, source_path.to_string_lossy().into_owned());
    }
    #[cfg(windows)]
    {
        let still = cache::still_cache_path(source_path, edge, source.revision, source.size);
        return cached_shell_poster(&still, source_path)
            .or_else(|| generate_shell_poster(source_path, edge, &still, cacheable));
    }
    #[allow(unreachable_code)]
    None
}

/// The thumbnail of a file whose bytes are kept online, made without
/// reading it: by the Windows Shell, which asks the cloud provider.
fn kept_online_thumbnail(
    source_path: &Path,
    edge: u32,
    source: &SourceKey,
    cacheable: bool,
) -> Result<DecodedImage, MediaError> {
    let still = cache::still_cache_path(source_path, edge, source.revision, source.size);
    cached_shell_poster(&still, source_path)
        .or_else(|| generate_shell_poster(source_path, edge, &still, cacheable))
        .ok_or_else(|| no_thumbnail("The file is kept online"))
}

/// Thumbnail from the Windows shell thumbnail cache, fitted to `edge`.
///
/// Used for video posters, where it replaces an ffmpeg process. For images it is
/// not worth it: measured on a 12 MP JPEG, a cache-miss probe costs ~7 ms and
/// a cold generation ~90 ms, versus ~23 ms for our DCT-scaled decode.
/// Disabled in tests so snapshots do not depend on host thumbnail handlers.
#[cfg(all(windows, not(any(test, feature = "test-support"))))]
pub fn shell_thumbnail_image(path: &Path, edge: u32, cached_only: bool) -> Option<DecodedImage> {
    let (width, height, pixels) = crate::windows_media::shell_thumbnail(path, edge, cached_only)?;
    let mut image = image::RgbaImage::from_raw(width, height, pixels)?;
    let longest = width.max(height);
    if longest > edge {
        let scale =
            |side: u32| (u64::from(side) * u64::from(edge) / u64::from(longest)).max(1) as u32;
        image = image::imageops::thumbnail(&image, scale(width), scale(height));
    }
    Some(DecodedImage {
        name: path.to_string_lossy().into_owned(),
        width: image.width() as usize,
        height: image.height() as usize,
        rgba: image.into_raw().into(),
    })
}

/// Where a poster made by the Windows Shell is cached, beside the still
/// at `still_path` ([`cache::still_cache_path`]) and apart from our `FFmpeg`
/// posters: Shell posters aren't frames at a known time, so they must not
/// seed video overviews.
fn shell_poster_path(still_path: &Path) -> PathBuf {
    still_path.with_extension("shell.jpg")
}

/// The Windows Shell's poster cached beside the still at `still_path`.
pub fn cached_shell_poster(still_path: &Path, source_path: &Path) -> Option<DecodedImage> {
    let path = shell_poster_path(still_path);
    let image = decode::cached_thumbnail(&path, source_path.to_string_lossy().into_owned())?;
    cache::touch(&path);
    Some(image)
}

/// How long the Windows Shell may take to make a video thumbnail.
#[cfg(all(windows, not(any(test, feature = "test-support"))))]
pub const SHELL_GENERATION_TIMEOUT: Duration = Duration::from_secs(3);

/// Shell calls that timed out and are still running; past this many we stop
/// asking the Shell until they finish.
#[cfg(all(windows, not(any(test, feature = "test-support"))))]
pub const MAX_STUCK_SHELL_CALLS: usize = 2;

/// Asks the Windows Shell to make a video thumbnail, giving up after
/// [`SHELL_GENERATION_TIMEOUT`] (third-party handlers, offline shares). The
/// result is cached so it is made only once.
#[cfg(all(windows, not(any(test, feature = "test-support"))))]
fn generate_shell_poster(
    source_path: &Path,
    edge: u32,
    still_path: &Path,
    cacheable: bool,
) -> Option<DecodedImage> {
    static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
    // Counted in only while there is room, in one step: two workers can't
    // both take the last place.
    let room = IN_FLIGHT.try_update(AtomicOrdering::AcqRel, AtomicOrdering::Acquire, |calls| {
        (calls <= MAX_STUCK_SHELL_CALLS).then_some(calls + 1)
    });
    if room.is_err() {
        return None;
    }
    let (sender, receiver) = mpsc::channel();
    let source = source_path.to_path_buf();
    thread::spawn(move || {
        // Counted out even when a thumbnail handler panics, or the Shell
        // would be given up on for good.
        let made = std::panic::catch_unwind(|| shell_thumbnail_image(&source, edge, false));
        IN_FLIGHT.fetch_sub(1, AtomicOrdering::AcqRel);
        let _ = sender.send(made.ok().flatten());
    });
    let image = receiver
        .recv_timeout(SHELL_GENERATION_TIMEOUT)
        .ok()
        .flatten()?;
    if cacheable
        && let Some(rgba) =
            image::RgbaImage::from_raw(image.width as u32, image.height as u32, image.rgba.to_vec())
        && let Some((bytes, _)) = cache::encode_thumbnail(&image::DynamicImage::ImageRgba8(rgba))
    {
        cache::atomic_save_bytes(&bytes, &shell_poster_path(still_path));
    }
    Some(image)
}

#[cfg(not(all(windows, not(any(test, feature = "test-support")))))]
const fn generate_shell_poster(
    _source_path: &Path,
    _edge: u32,
    _still_path: &Path,
    _cacheable: bool,
) -> Option<DecodedImage> {
    None
}

#[cfg(not(all(windows, not(any(test, feature = "test-support")))))]
pub const fn shell_thumbnail_image(
    _path: &Path,
    _edge: u32,
    _cached_only: bool,
) -> Option<DecodedImage> {
    None
}

/// An animation as a looping GIF.
///
/// # Errors
/// When a frame is too large or its pixels don't match its size.
pub fn encode_animation_gif(animation: &DecodedAnimation) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    {
        // Speed 10 quantizes in a fraction of the time of the default 1
        // ("quality over performance at any cost"); previews are small.
        let mut encoder = GifEncoder::new_with_speed(&mut bytes, 10);
        encoder
            .set_repeat(Repeat::Infinite)
            .map_err(|err| format!("Could not configure animated preview cache: {err}"))?;
        for (frame, delay) in animation.frames.iter().zip(&animation.frame_delays) {
            let width = u32::try_from(frame.width)
                .map_err(|_| "Animated preview frame is too wide".to_owned())?;
            let height = u32::try_from(frame.height)
                .map_err(|_| "Animated preview frame is too tall".to_owned())?;
            let image = RgbaImage::from_raw(width, height, frame.rgba.to_vec())
                .ok_or_else(|| "Animated preview frame has invalid pixel data".to_owned())?;
            let delay_ms = u32::try_from(delay.as_millis()).unwrap_or(u32::MAX);
            encoder
                .encode_frame(Frame::from_parts(
                    image,
                    0,
                    0,
                    Delay::from_numer_denom_ms(delay_ms, 1),
                ))
                .map_err(|err| format!("Could not encode animated preview cache: {err}"))?;
        }
    }
    Ok(bytes)
}

/// The thumbnail of `path` as an image file a shell can draw.
///
/// It comes from the cache when it is current, otherwise it is made and
/// saved there. `revision` and
/// `size` say which version of the file it is for (modified time in
/// nanoseconds, length); without a revision nothing is cached, so there is
/// no file. `None` when the file has no thumbnail.
pub fn thumbnail_file(
    path: &Path,
    edge: u32,
    revision: u128,
    size: u64,
    cancel: &AtomicBool,
) -> Option<PathBuf> {
    thumbnail_file_result(path, edge, revision, size, cancel).ok()
}

/// The plain JPEG posters other paths keep for a video, which shells can
/// draw as they are: `FFmpeg`'s (at the chosen frame, if there is one) and,
/// for the default frame, the Windows Shell's.
fn made_poster(
    path: &Path,
    edge: u32,
    source: &SourceKey,
    chosen: Option<Duration>,
) -> Vec<PathBuf> {
    let (revision, size) = (source.revision, source.size);
    chosen.map_or_else(
        || {
            vec![
                cache::thumbnail_cache_path(path, edge, revision, size),
                shell_poster_path(&cache::still_cache_path(path, edge, revision, size)),
            ]
        },
        |at| {
            vec![cache::chosen_poster_cache_path(
                path,
                edge,
                revision,
                size,
                at.as_millis() as u64,
            )]
        },
    )
}

/// A file that has no thumbnail, or none that can be kept.
fn no_thumbnail(why: &str) -> MediaError {
    MediaError::new(process::ErrorKind::Unsupported, why)
}

/// The cache could not take the file (a full disk, say): worth another try.
fn not_saved() -> MediaError {
    MediaError::new(
        process::ErrorKind::Unavailable,
        "Could not save the thumbnail",
    )
}

/// [`thumbnail_file`], saying why there is none, so callers can tell a
/// file to try again later (busy, timed out) from one that has no thumbnail.
pub fn thumbnail_file_result(
    path: &Path,
    edge: u32,
    revision: u128,
    size: u64,
    cancel: &AtomicBool,
) -> Result<PathBuf, MediaError> {
    let kind = thumbnail_kind(path).ok_or_else(|| no_thumbnail("Not an image or a video"))?;
    let edge = edge.min(video::MAX_EDGE);
    if revision == 0 {
        return Err(no_thumbnail("The file's version is unknown"));
    }
    // Choices are kept under the listing's version; the cache is named after
    // the file as it is on disk (a link's target, a listing that lags).
    let chosen = if kind == ThumbnailKind::Video {
        chosen_frame(path, revision, size)
    } else {
        None
    };
    let source = SourceKey::resolve(path, revision, size);
    if source.revision == 0 {
        return Err(no_thumbnail("The file's version is unknown"));
    }
    // Video posters keep their own format in the cache, so what shells draw
    // is saved as a plain image, named apart from the `FFmpeg` build.
    let file = match kind {
        ThumbnailKind::Image => {
            cache::thumbnail_cache_path(path, edge, source.revision, source.size)
        }
        ThumbnailKind::Video => {
            let cache_path = cache::still_cache_path(path, edge, source.revision, source.size);
            let stem = cache_path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let chosen = chosen
                .map(|at| format!("_t{}", at.as_millis()))
                .unwrap_or_default();
            cache_path.with_file_name(format!("{stem}_still{chosen}.jpg"))
        }
    };
    if let Some(found) = cache::cached_variant(&file) {
        cache::touch(&found);
        return Ok(found);
    }
    // A poster another path made already is drawn as it is, not copied.
    let made = if kind == ThumbnailKind::Video {
        made_poster(path, edge, &source, chosen)
    } else {
        Vec::new()
    };
    if let Some(found) = made.iter().find(|candidate| candidate.is_file()) {
        cache::touch(found);
        return Ok(found.clone());
    }
    if source.settling() {
        return Err(SourceKey::still_written());
    }
    // AVFoundation writes a video's poster directly, with no process; images
    // go through the cache below, which takes ImageIO where it is best.
    #[cfg(target_os = "macos")]
    {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(MediaError::new(
                process::ErrorKind::Cancelled,
                "Preview cancelled",
            ));
        }
        let _access_time = crate::access_time::PreserveAccessTime::new(path);
        if kind == ThumbnailKind::Video {
            if let Some(poster) = macos::video_poster(path, edge, chosen, &file) {
                return Ok(poster);
            }
        } else if macos::decodes_best(path) {
            // ImageIO writes the file a shell draws; reading it back to
            // hand over pixels nobody asked for would only cost time.
            if let Some(written) = macos::image_thumbnail(path, edge, &file) {
                return Ok(written);
            }
        }
    }
    let image = thumbnail_for_source(&source, path, kind, edge, chosen, false, cancel)?;
    if let Some(found) = cache::cached_variant(&file) {
        return Ok(found);
    }
    // The Shell's poster is saved as it is made; FFmpeg's a moment later.
    if let Some(found) = made.into_iter().find(|candidate| candidate.is_file()) {
        return Ok(found);
    }
    let invalid = || MediaError::new(process::ErrorKind::InvalidMedia, "Invalid thumbnail pixels");
    let width = u32::try_from(image.width).map_err(|_| invalid())?;
    let height = u32::try_from(image.height).map_err(|_| invalid())?;
    let rgba = RgbaImage::from_raw(width, height, image.rgba.to_vec()).ok_or_else(invalid)?;
    let (bytes, ext) =
        cache::encode_thumbnail(&image::DynamicImage::ImageRgba8(rgba)).ok_or_else(invalid)?;
    cache::atomic_write_thumbnail(&file, &bytes, ext);
    cache::cached_variant(&file).ok_or_else(not_saved)
}

/// Fast, zero-decode lookup for an already-cached still thumbnail file.
/// Used by the two-tier scheduler so warm cache hits never wait behind cold
/// image/video decodes.
#[must_use]
pub fn cached_thumbnail_file(path: &Path, edge: u32, revision: u128, size: u64) -> Option<PathBuf> {
    let kind = thumbnail_kind(path)?;
    if revision == 0 {
        return None;
    }
    let edge = edge.min(video::MAX_EDGE);
    let chosen = if kind == ThumbnailKind::Video {
        chosen_frame(path, revision, size)
    } else {
        None
    };
    let source = SourceKey::resolve(path, revision, size);
    if source.revision == 0 {
        return None;
    }
    let file = match kind {
        ThumbnailKind::Image => {
            cache::thumbnail_cache_path(path, edge, source.revision, source.size)
        }
        ThumbnailKind::Video => {
            let cache_path = cache::still_cache_path(path, edge, source.revision, source.size);
            let stem = cache_path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let chosen_tag = chosen
                .map(|at| format!("_t{}", at.as_millis()))
                .unwrap_or_default();
            cache_path.with_file_name(format!("{stem}_still{chosen_tag}.jpg"))
        }
    };
    if let Some(found) = cache::cached_variant(&file) {
        cache::touch(&found);
        return Some(found);
    }
    if kind == ThumbnailKind::Video
        && let Some(found) = made_poster(path, edge, &source, chosen)
            .into_iter()
            .find(|candidate| candidate.is_file())
    {
        cache::touch(&found);
        return Some(found);
    }
    None
}

/// A video's or GIF's frames as a looping GIF a shell can play.
///
/// It is fitted to `edge` pixels, made once and kept in the cache like
/// thumbnails. `None` for other files, without a revision, or when no frames
/// could be read.
pub fn animated_preview_file(
    path: &Path,
    edge: u32,
    revision: u128,
    size: u64,
    cancel: &AtomicBool,
) -> Option<PathBuf> {
    animated_preview_file_result(path, edge, revision, size, cancel).ok()
}

/// [`animated_preview_file`], saying why there is none.
pub fn animated_preview_file_result(
    path: &Path,
    edge: u32,
    revision: u128,
    size: u64,
    cancel: &AtomicBool,
) -> Result<PathBuf, MediaError> {
    let kind = match kinds::media_kind(path) {
        Some(kinds::MediaKind::AnimatedImage) => AnimatedSourceKind::Gif,
        Some(kinds::MediaKind::Video) => AnimatedSourceKind::Video,
        Some(kinds::MediaKind::Image) | None => return Err(no_thumbnail("Nothing to play")),
    };
    if revision == 0 {
        return Err(no_thumbnail("The file's version is unknown"));
    }
    let source = SourceKey::resolve(path, revision, size);
    if source.revision == 0 {
        return Err(no_thumbnail("The file's version is unknown"));
    }
    let spec = video::PreviewSpec::for_display(edge as f32);
    let cache_path = cache::thumbnail_cache_path(path, spec.max_edge, source.revision, source.size);
    let stem = cache_path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let use_sprite = kind == AnimatedSourceKind::Video && sprite_sheet_videos_enabled();
    let base_path = cache_path.with_file_name(&stem);
    if use_sprite {
        if let Some(found) = sprite::find_cached(&base_path, sprite::DEFAULT_DELAY_MS) {
            cache::touch(&found);
            return Ok(found);
        }
    } else {
        let file = cache_path.with_file_name(format!("{stem}_playing.gif"));
        if file.is_file() {
            cache::touch(&file);
            return Ok(file);
        }
    }
    if source.settling() {
        return Err(SourceKey::still_written());
    }
    // Reading frames must not count as the user opening the file.
    let _access_time = crate::access_time::PreserveAccessTime::new(path);
    // On macOS, extract the entire overview strip in-process using a single
    // AVAssetImageGenerator (hardware VideoToolbox decode, zero subprocesses,
    // no FFmpeg download, no PNG/GIF transcode).
    #[cfg(target_os = "macos")]
    if use_sprite {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(MediaError::new(
                process::ErrorKind::Cancelled,
                "Preview cancelled",
            ));
        }
        if let Some(strip) = macos::video_overview_strip(path, spec.max_edge, &base_path, cancel) {
            return Ok(strip);
        }
    }
    let mut task = video::VideoTask::new(source, spec, kind);
    let animation = loop {
        match task.step(cancel)? {
            video::PreviewStep::Complete(animation) => break animation,
            video::PreviewStep::Continue(_) => {}
        }
    };
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return Err(MediaError::new(
            process::ErrorKind::Cancelled,
            "Preview cancelled",
        ));
    }
    if use_sprite {
        return sprite::encode_and_save(&animation, spec.max_edge, &base_path);
    }
    let file = cache_path.with_file_name(format!("{stem}_playing.gif"));
    let bytes = encode_animation_gif(&animation)
        .map_err(|why| MediaError::new(process::ErrorKind::InvalidMedia, why))?;
    if cache::atomic_save_bytes(&bytes, &file) {
        Ok(file)
    } else {
        Err(not_saved())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn revision_of(path: &Path) -> (u128, u64) {
        let metadata = fs::metadata(path).expect("fixture metadata");
        let modified = metadata
            .modified()
            .expect("modified time")
            .duration_since(std::time::UNIX_EPOCH)
            .expect("after 1970")
            .as_nanos();
        (modified, metadata.len())
    }

    #[test]
    fn an_image_thumbnail_is_saved_once_and_found_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let source = dir.path().join("wide.png");
        RgbaImage::from_pixel(400, 200, image::Rgba([200, 40, 10, 255]))
            .save(&source)
            .expect("write fixture");
        let (revision, size) = revision_of(&source);
        let cancel = AtomicBool::new(false);

        let file = thumbnail_file(&source, 64, revision, size, &cancel).expect("a thumbnail");
        let made = image::open(&file).expect("the thumbnail decodes");
        assert_eq!((made.width(), made.height()), (64, 32));
        assert_eq!(
            thumbnail_file(&source, 64, revision, size, &cancel),
            Some(file.clone()),
            "the cached file is used again"
        );
        assert_ne!(
            thumbnail_file(&source, 128, revision, size, &cancel),
            Some(file),
            "each size has its own file"
        );
        assert_eq!(
            thumbnail_file(&dir.path().join("notes.txt"), 64, revision, size, &cancel),
            None
        );
        assert_eq!(
            thumbnail_file(&source, 64, 0, size, &cancel),
            None,
            "no revision, no cache"
        );
    }

    /// A listing that disagrees with the disk (a symbolic link described by
    /// itself, or a refresh still on its way) still gets a thumbnail, cached
    /// under the file as the disk has it.
    #[test]
    fn a_thumbnail_is_cached_under_the_file_the_disk_has() {
        let dir = tempfile::tempdir().expect("temp dir");
        let source = dir.path().join("lagging.png");
        RgbaImage::from_pixel(300, 100, image::Rgba([10, 200, 40, 255]))
            .save(&source)
            .expect("write fixture");
        let (revision, size) = revision_of(&source);
        let cancel = AtomicBool::new(false);
        let image = load_or_generate_thumbnail(&source, ThumbnailKind::Image, 96, 1, 7, &cancel)
            .expect("a thumbnail despite the stale listing");
        assert_eq!((image.width, image.height), (96, 32));
        let current = cache::thumbnail_cache_path(&source, 96, revision, size);
        assert!(
            cache::cached_variant(&current).is_some(),
            "cached under the disk's version, not the listing's"
        );
        let stale = cache::thumbnail_cache_path(&source, 96, 1, 7);
        assert!(cache::cached_variant(&stale).is_none());
        let file = thumbnail_file(&source, 96, 1, 7, &cancel).expect("a file for shells");
        assert_eq!(Some(file), cache::cached_variant(&current));
    }

    #[test]
    fn a_file_still_being_written_is_left_until_it_settles() {
        let dir = tempfile::tempdir().expect("temp dir");
        let source = dir.path().join("arriving.png");
        RgbaImage::from_pixel(40, 40, image::Rgba([9, 9, 9, 255]))
            .save(&source)
            .expect("write fixture");
        video::SETTLING_IN_TESTS.set(video::SETTLING);
        let cancel = AtomicBool::new(false);
        let (revision, size) = revision_of(&source);
        let early =
            load_or_generate_thumbnail(&source, ThumbnailKind::Image, 32, revision, size, &cancel);
        assert_eq!(
            early.map(|_| ()).expect_err("just written").kind,
            process::ErrorKind::Busy
        );
        assert!(
            cache::cached_variant(&cache::thumbnail_cache_path(&source, 32, revision, size))
                .is_none()
        );
        let settled = std::time::SystemTime::now() - Duration::from_secs(10);
        fs::File::options()
            .write(true)
            .open(&source)
            .and_then(|file| file.set_modified(settled))
            .expect("age the file");
        let (revision, size) = revision_of(&source);
        let later =
            load_or_generate_thumbnail(&source, ThumbnailKind::Image, 32, revision, size, &cancel);
        video::SETTLING_IN_TESTS.set(Duration::ZERO);
        assert!(later.is_ok(), "made once it settled");
    }

    #[test]
    fn a_symbolic_link_is_read_through_to_its_target() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("target.png");
        RgbaImage::from_pixel(64, 64, image::Rgba([1, 2, 3, 255]))
            .save(&target)
            .expect("write fixture");
        let link = dir.path().join("link.png");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&target, &link);
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&target, &link);
        if linked.is_err() {
            // Creating links needs a privilege some Windows accounts lack.
            return;
        }
        let link_meta = fs::symlink_metadata(&link).expect("link metadata");
        let listed = (
            link_meta
                .modified()
                .expect("modified")
                .duration_since(std::time::UNIX_EPOCH)
                .expect("after 1970")
                .as_nanos(),
            link_meta.len(),
        );
        let source = SourceKey::resolve(&link, listed.0, listed.1);
        assert_eq!((source.revision, source.size), revision_of(&target));
        assert!(source.unchanged(), "a link's source is current, not stale");
    }

    #[test]
    fn a_gif_plays_from_a_cached_animation() {
        use image::AnimationDecoder as _;
        let dir = tempfile::tempdir().expect("temp dir");
        let source = dir.path().join("loop.gif");
        let frame = |shade: u8| DecodedImage {
            name: "frame".into(),
            width: 300,
            height: 150,
            rgba: vec![shade; 300 * 150 * 4].into(),
        };
        let animation = DecodedAnimation {
            frames: vec![frame(40), frame(200)],
            frame_delays: vec![Duration::from_millis(100); 2],
            source_timestamps: vec![Duration::ZERO, Duration::from_millis(100)],
        };
        fs::write(&source, encode_animation_gif(&animation).expect("encode")).expect("write");
        let (revision, size) = revision_of(&source);
        let cancel = AtomicBool::new(false);

        let file =
            animated_preview_file(&source, 112, revision, size, &cancel).expect("an animation");
        let bytes = fs::read(&file).expect("the animation is saved");
        let frames = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes))
            .expect("a GIF")
            .into_frames()
            .collect_frames()
            .expect("its frames");
        assert_eq!(frames.len(), 2);
        assert!(
            frames[0].buffer().width() <= 160,
            "fitted to the tile's tier"
        );
        assert_eq!(
            animated_preview_file(&source, 112, revision, size, &cancel),
            Some(file),
            "made once"
        );
        let still = dir.path().join("still.png");
        RgbaImage::new(4, 4).save(&still).expect("write");
        let (revision, size) = revision_of(&still);
        assert_eq!(
            animated_preview_file(&still, 112, revision, size, &cancel),
            None
        );
    }
}
