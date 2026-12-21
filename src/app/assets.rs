//! Textures for what the file views draw: the system's icons, and the
//! thumbnails and animated previews the core made of images and videos.
//!
//! The core asks its effects for the media files on screen (see
//! `dirfleet_core::app::thumbnails`); they come back as image files in the
//! thumbnail cache, which the workspace hands here each frame
//! ([`AssetManager::set_core_media`]). Those files and the icons are decoded
//! on a few worker threads and uploaded a few per frame. Until a file's
//! thumbnail is ready, its type's icon shows.
use std::collections::VecDeque;
#[cfg(target_os = "macos")]
use std::collections::hash_map::DefaultHasher;
#[cfg(test)]
use std::fs;
#[cfg(target_os = "macos")]
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
// Asset keys are hashed for every visible row on every frame; foldhash is
// far cheaper than SipHash for these long path strings.
use foldhash::{HashMap, HashMapExt, HashSet, HashSetExt};
use lru::LruCache;

use crate::data::files::EntryRef;
use dirfleet_core::app::{LIST_EDGE, PreviewState, SpriteSheet};
use dirfleet_effects::media::cache;
use dirfleet_effects::media::decode;
use dirfleet_effects::media::decode::decoded_from_dynamic;
pub use dirfleet_effects::media::kinds;
use dirfleet_effects::media::video as media;
use dirfleet_effects::media::{DecodedAnimation, DecodedImage, VIDEO_PREVIEW_FRAME_DELAY};

const FOLDER_ICON_KEY: &str = "icon_folder";
const ICON_EXT_PREFIX: &str = "icon_";
const NO_EXT_ICON_KEY: &str = "icon_no_ext";
const TEXTURE_CAPACITY: usize = 512;
const ANIMATION_CAPACITY: usize = 64;
const MAX_STATIC_TEXTURE_BYTES: usize = 128 * 1024 * 1024;
/// The most textures held when everything held is on screen (a huge window
/// of small tiles): beyond this the oldest go even so.
const MAX_TEXTURES_HELD: usize = TEXTURE_CAPACITY * 8;
const MAX_ANIMATION_BYTES: usize = 32 * 1024 * 1024;
const MAX_ANIMATION_GPU_BYTES: usize = 16 * 1024 * 1024;
/// Animation frames uploaded per frame at most.
const MAX_TEXTURES_PER_FRAME: usize = 4;
/// Thumbnails and icons uploaded per frame at most, so a screenful arriving
/// at once doesn't stall a frame.
const MAX_STATIC_TEXTURES_PER_FRAME: usize = 24;
/// Time spent uploading per frame, past the first upload.
const UPLOAD_BUDGET: Duration = Duration::from_millis(2);
/// A file that could not be decoded is tried again after this.
const RETRY_AFTER: Duration = Duration::from_secs(10);
/// Failures remembered at most; beyond it the expired ones are forgotten.
const FAILURES_KEPT: usize = 4096;
/// The largest animated preview read, and the most frames kept of it.
const MAX_GIF_BYTES: usize = 32 * 1024 * 1024;
const MAX_GIF_FRAMES: usize = 120;

/// The grid's sizes, which the core keeps as [`IconSize`]: what egui draws
/// and caches for each.
pub use dirfleet_core::app::IconSize;

pub trait IconSizeExt {
    fn system_icon_px(self) -> i32;
    fn render_px(self) -> f32;
    fn cache_suffix(self) -> &'static str;
    /// Narrowest a grid tile gets; tiles widen to fill the row.
    fn tile_width(self) -> f32;
    /// Height of the preview area of a grid tile, above the name.
    fn preview_height(self) -> f32;
}

impl IconSizeExt for IconSize {
    fn system_icon_px(self) -> i32 {
        match self {
            Self::Small => 32,
            Self::Medium => 48,
            Self::Large => 64,
            Self::ExtraLarge => 96,
        }
    }

    fn render_px(self) -> f32 {
        match self {
            Self::Small => 18.0,
            Self::Medium => 24.0,
            Self::Large => 40.0,
            Self::ExtraLarge => 60.0,
        }
    }

    fn cache_suffix(self) -> &'static str {
        match self {
            Self::Small => "_s",
            Self::Medium => "_m",
            Self::Large => "_l",
            Self::ExtraLarge => "_xl",
        }
    }

    /// Narrowest a grid tile gets; tiles widen to fill the row.
    fn tile_width(self) -> f32 {
        match self {
            Self::Small => 120.0,
            Self::Medium => 168.0,
            Self::Large => 220.0,
            Self::ExtraLarge => 330.0,
        }
    }

    /// Height of the preview area of a grid tile, above the name.
    fn preview_height(self) -> f32 {
        match self {
            Self::Small => 60.0,
            Self::Medium => 102.0,
            Self::Large => 150.0,
            Self::ExtraLarge => 248.0,
        }
    }
}

struct AnimatedPreview {
    frames: Vec<DecodedImage>,
    frame_delays: Vec<Duration>,
    /// Present when this animation is backed by a single-JPEG contact-strip
    /// sprite sheet (1 GPU texture, UV-rect stepping, zero re-uploads).
    sprite: Option<SpriteSheet>,
    sprite_cell: Option<egui::Vec2>,
    started_at: Instant,
    last_used: Instant,
    byte_len: usize,
    texture: Option<TextureHandle>,
    texture_frame: Option<usize>,
}

impl AnimatedPreview {
    fn new(decoded: DecodedAnimation) -> Self {
        let now = Instant::now();
        let byte_len = decoded.byte_len();
        Self {
            frames: decoded.frames,
            frame_delays: decoded.frame_delays,
            sprite: None,
            sprite_cell: None,
            started_at: now,
            last_used: now,
            byte_len,
            texture: None,
            texture_frame: None,
        }
    }

    fn new_sprite(spec: SpriteSheet, image: &DecodedImage, texture: TextureHandle) -> Self {
        let now = Instant::now();
        let byte_len = texture_bytes(&texture);
        let cell_size = egui::vec2(
            image.width as f32 / spec.cols.max(1) as f32,
            image.height as f32 / spec.rows.max(1) as f32,
        );
        Self {
            frames: Vec::new(),
            frame_delays: vec![
                Duration::from_millis(u64::from(spec.delay_ms));
                spec.count as usize
            ],
            sprite: Some(spec),
            sprite_cell: Some(cell_size),
            started_at: now,
            last_used: now,
            byte_len,
            texture: Some(texture),
            texture_frame: Some(0),
        }
    }

    fn frame_count(&self) -> usize {
        self.sprite
            .map_or_else(|| self.frames.len(), |spec| spec.count as usize)
    }

    fn current_frame(&mut self) -> (usize, Duration) {
        let now = Instant::now();
        if now.duration_since(self.last_used) > Duration::from_secs(1) {
            self.started_at = now;
        }
        self.last_used = now;
        let total = self
            .frame_delays
            .iter()
            .copied()
            .sum::<Duration>()
            .max(Duration::from_millis(1));
        let count = self.frame_count();
        let mut position = now.duration_since(self.started_at).as_millis() % total.as_millis();
        for (index, delay) in self.frame_delays.iter().copied().enumerate() {
            let delay_ms = delay.as_millis().max(1);
            if position < delay_ms {
                return (
                    index.min(count.saturating_sub(1)),
                    Duration::from_millis((delay_ms - position) as u64),
                );
            }
            position -= delay_ms;
        }
        (
            0,
            self.frame_delays
                .first()
                .copied()
                .unwrap_or(VIDEO_PREVIEW_FRAME_DELAY),
        )
    }
}

/// One displayed frame of an animated preview (supports both full-frame GIF
/// textures and single-texture GPU UV sprite sheets).
#[derive(Clone)]
pub struct AnimationFrame {
    pub texture: TextureHandle,
    pub uv: egui::Rect,
    pub cell_size: egui::Vec2,
}

/// What the core made of one file, for the tabs and the inspector showing it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CoreMedia {
    /// Still thumbnails (image files), each with the edge in pixels it was
    /// made at.
    pub stills: Vec<(u32, String)>,
    /// Animated previews (looping GIFs), likewise. Only what plays has one:
    /// the inspector's item, and the grid tile the pointer rests on.
    pub animations: Vec<(u32, String)>,
    /// The inspector's preview of it, while the inspector shows it.
    pub preview: Option<PreviewState>,
}

impl CoreMedia {
    /// Adds `file`, made at `edge`, to `files` unless it is there already.
    pub fn add(files: &mut Vec<(u32, String)>, edge: u32, file: &str) {
        if !file.is_empty() && !files.iter().any(|(_, known)| known == file) {
            files.push((edge, file.to_owned()));
        }
    }
}

/// The files `files` holds, best for drawing at `edge` pixels first: the
/// smallest that covers it, then the larger ones, then the smaller ones.
fn by_fit(files: &[(u32, String)], edge: u32) -> Vec<&str> {
    let mut ranked: Vec<&(u32, String)> = files.iter().collect();
    ranked.sort_by_key(|(made, _)| {
        if *made >= edge {
            (0, *made)
        } else {
            (1, u32::MAX - *made)
        }
    });
    ranked.into_iter().map(|(_, file)| file.as_str()).collect()
}

/// What the core made of the files shown, by their path.
pub type CoreMediaMap = Arc<HashMap<PathBuf, CoreMedia>>;

/// Something for a worker to decode.
#[derive(Debug)]
enum Job {
    /// A thumbnail the core made.
    Still(PathBuf),
    /// An animated preview (a looping GIF) the core made.
    Animation(PathBuf),
    /// The system's icon for a type of file, or for a folder.
    Icon { lookup_arg: String, size: IconSize },
}

/// What a worker made of a [`Job`]; `None` when it couldn't be decoded.
enum Decoded {
    Image(Option<DecodedImage>),
    Animation(Option<DecodedAnimation>),
    Sprite(SpriteSheet, Option<DecodedImage>),
}

#[derive(Default)]
struct QueueState {
    jobs: VecDeque<(String, Job)>,
    closed: bool,
}

/// The jobs waiting for a worker, oldest first.
#[derive(Default)]
struct Queue {
    state: Mutex<QueueState>,
    ready: Condvar,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, QueueState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, key: String, job: Job) {
        self.lock().jobs.push_back((key, job));
        self.ready.notify_one();
    }

    /// The next job, once there is one; `None` once the queue is closed.
    fn next(&self) -> Option<(String, Job)> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            if let Some(job) = state.jobs.pop_front() {
                return Some(job);
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Drops the waiting jobs `keep` turns down; returns their keys.
    fn retain(&self, keep: impl Fn(&str) -> bool) -> Vec<String> {
        let mut dropped = Vec::new();
        self.lock().jobs.retain(|(key, _)| {
            let kept = keep(key);
            if !kept {
                dropped.push(key.clone());
            }
            kept
        });
        dropped
    }

    fn close(&self) {
        self.lock().closed = true;
        self.ready.notify_all();
    }
}

/// Decodes jobs until the queue closes, waking the interface for each.
fn worker(queue: &Queue, results: &Sender<(String, Decoded)>, repaint: &Mutex<Option<Context>>) {
    while let Some((key, job)) = queue.next() {
        let animated = matches!(job, Job::Animation(_));
        // A decoder that panics on one file fails that file only.
        let failed = if animated {
            Decoded::Animation(None)
        } else {
            Decoded::Image(None)
        };
        let decoded =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_job(&key, job)))
                .unwrap_or(failed);
        if results.send((key, decoded)).is_err() {
            return;
        }
        if let Some(ctx) = repaint
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            ctx.request_repaint();
        }
    }
}

fn decode_job(key: &str, job: Job) -> Decoded {
    match job {
        Job::Still(file) => Decoded::Image(decode::cached_thumbnail(&file, key.to_owned())),
        Job::Animation(file) => SpriteSheet::parse(key).map_or_else(
            || Decoded::Animation(decode_animation(&file)),
            |spec| Decoded::Sprite(spec, decode_sprite_image(&file, key.to_owned())),
        ),
        Job::Icon { lookup_arg, size } => Decoded::Image(load_system_icon_image(&lookup_arg, size)),
    }
}

/// Decodes a contact-strip sprite sheet JPEG once (dimensions exceed a single
/// tile edge because `cols × rows` cells are packed together).
fn decode_sprite_image(file: &Path, name: String) -> Option<DecodedImage> {
    let bytes = cache::read_bounded(file, MAX_GIF_BYTES).ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_ANIMATION_BYTES as u64);
    limits.max_image_width = Some(media::MAX_EDGE * 4);
    limits.max_image_height = Some(media::MAX_EDGE * 3);
    reader.limits(limits);
    Some(decoded_from_dynamic(&reader.decode().ok()?, name))
}

/// The frames of an animated preview the core made, at the size it was made.
fn decode_animation(file: &Path) -> Option<DecodedAnimation> {
    use image::AnimationDecoder as _;
    let bytes = cache::read_bounded(file, MAX_GIF_BYTES).ok()?;
    let mut decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_ANIMATION_BYTES as u64);
    limits.max_image_width = Some(media::MAX_EDGE);
    limits.max_image_height = Some(media::MAX_EDGE);
    image::ImageDecoder::set_limits(&mut decoder, limits).ok()?;
    let mut animation = DecodedAnimation {
        frames: Vec::new(),
        frame_delays: Vec::new(),
        source_timestamps: Vec::new(),
    };
    let mut elapsed = Duration::ZERO;
    for frame in decoder.into_frames().take(MAX_GIF_FRAMES) {
        let frame = frame.ok()?;
        let delay: Duration = frame.delay().into();
        let delay = if delay.is_zero() {
            VIDEO_PREVIEW_FRAME_DELAY
        } else {
            delay
        };
        let image = image::DynamicImage::ImageRgba8(frame.into_buffer());
        animation
            .frames
            .push(decoded_from_dynamic(&image, "preview-frame".into()));
        animation.frame_delays.push(delay);
        animation.source_timestamps.push(elapsed);
        elapsed += delay;
    }
    (!animation.frames.is_empty()).then_some(animation)
}

pub struct AssetManager {
    textures: LruCache<String, TextureHandle>,
    texture_bytes: usize,
    animations: LruCache<String, AnimatedPreview>,
    animation_bytes: usize,
    /// Handed to the workers and not back yet.
    pending: HashSet<String>,
    /// What could not be decoded, and when it was tried.
    failed: HashMap<String, Instant>,
    /// The core's files that could not be read, for it to make again.
    unreadable: Vec<String>,
    core_media: CoreMediaMap,
    /// What a test said the core made, kept whatever the workspace passes.
    #[cfg(test)]
    pinned_media: bool,
    queue: Arc<Queue>,
    results: Receiver<(String, Decoded)>,
    workers: Vec<thread::JoinHandle<()>>,
    repaint_ctx: Arc<Mutex<Option<Context>>>,
    icon_size: IconSize,
    desired_assets: HashSet<String>,
    /// What the frame before wanted: results arrive before this frame's
    /// tiles have asked, and what they still show must not be evicted.
    previous_desired: HashSet<String>,
    previews_paused: bool,
    frame_uploads: usize,
    upload_time: Duration,
    total_uploads: u64,
    last_asset_activity: Instant,
}

/// Memory a texture takes on the GPU (RGBA8).
fn texture_bytes(texture: &TextureHandle) -> usize {
    let [width, height] = texture.resolution();
    width.saturating_mul(height).saturating_mul(4)
}

/// What the inspector, Quick Look and tooltips draw of an item.
pub enum Preview {
    Ready(TextureHandle),
    Sprite(AnimationFrame),
    Pending,
    /// The core could not make it.
    Unavailable {
        reason: String,
    },
    /// Not an image or a video: draw its icon.
    Fallback,
}

impl AssetManager {
    pub fn new() -> Self {
        let (results_tx, results) = mpsc::channel();
        let queue = Arc::new(Queue::default());
        let repaint_ctx = Arc::new(Mutex::new(None::<Context>));
        let workers = (0..std::thread::available_parallelism()
            .map_or(2, std::num::NonZero::get)
            .saturating_sub(1)
            .clamp(1, 3))
            .filter_map(|index| {
                let (queue, results, repaint) = (
                    Arc::clone(&queue),
                    results_tx.clone(),
                    Arc::clone(&repaint_ctx),
                );
                thread::Builder::new()
                    .name(format!("lwa_fm_assets_{index}"))
                    .spawn(move || worker(&queue, &results, &repaint))
                    .ok()
            })
            .collect();
        Self {
            textures: LruCache::new(
                std::num::NonZero::new(TEXTURE_CAPACITY).expect("TEXTURE_CAPACITY must be > 0"),
            ),
            texture_bytes: 0,
            animations: LruCache::new(
                std::num::NonZero::new(ANIMATION_CAPACITY).expect("ANIMATION_CAPACITY must be > 0"),
            ),
            animation_bytes: 0,
            pending: HashSet::new(),
            failed: HashMap::new(),
            unreadable: Vec::new(),
            core_media: CoreMediaMap::default(),
            #[cfg(test)]
            pinned_media: false,
            queue,
            results,
            workers,
            repaint_ctx,
            icon_size: IconSize::default(),
            desired_assets: HashSet::new(),
            previous_desired: HashSet::new(),
            previews_paused: false,
            frame_uploads: 0,
            upload_time: Duration::ZERO,
            total_uploads: 0,
            last_asset_activity: Instant::now(),
        }
    }

    /// What the core made of the files shown, as of its last render.
    pub fn set_core_media(&mut self, media: &CoreMediaMap) {
        #[cfg(test)]
        if self.pinned_media {
            return;
        }
        if !Arc::ptr_eq(&self.core_media, media) {
            self.core_media = Arc::clone(media);
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame_uploads = 0;
        self.upload_time = Duration::ZERO;
        std::mem::swap(&mut self.desired_assets, &mut self.previous_desired);
        self.desired_assets.clear();
    }

    pub fn end_frame(&mut self) {
        #[cfg(feature = "profiling")]
        puffin::profile_scope!(
            "lwa_fm::assets::metrics",
            &format!(
                "uploads={} pending={} static_bytes={} animation_bytes={}",
                self.total_uploads,
                self.pending.len(),
                self.texture_bytes,
                self.animation_bytes,
            )
        );
        // What waits and was asked for neither this frame nor the last
        // scrolled away: it is asked for again if it comes back.
        let (desired, previous) = (&self.desired_assets, &self.previous_desired);
        for key in self
            .queue
            .retain(|key| desired.contains(key) || previous.contains(key))
        {
            self.pending.remove(&key);
        }
        for (_, animation) in &mut self.animations {
            // Only drop frame-uploaded GIF textures when idle; sprite sheets
            // hold one shared texture that costs nothing to keep while cached.
            if animation.sprite.is_none() && animation.last_used.elapsed() > Duration::from_secs(2)
            {
                animation.texture = None;
                animation.texture_frame = None;
            }
        }
        if self.pending.is_empty() && self.last_asset_activity.elapsed() >= Duration::from_secs(2) {
            cache::maybe_maintain();
        }
    }

    /// While paused (behind a dialog), animated previews hold still.
    pub const fn set_previews_paused(&mut self, paused: bool) {
        self.previews_paused = paused;
    }

    /// Uploads what the workers decoded, within this frame's budget.
    pub fn poll_results(&mut self, ctx: &Context) {
        {
            let mut held = self
                .repaint_ctx
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if held.is_none() {
                *held = Some(ctx.clone());
            }
        }
        let mut uploads = 0;
        while uploads < MAX_STATIC_TEXTURES_PER_FRAME
            && (uploads == 0 || self.upload_time < UPLOAD_BUDGET)
        {
            let Ok((key, decoded)) = self.results.try_recv() else {
                return;
            };
            self.pending.remove(&key);
            match decoded {
                Decoded::Image(Some(image)) => {
                    self.failed.remove(&key);
                    let texture = self.upload_static_texture(ctx, &image);
                    uploads += 1;
                    self.put_texture(key, texture);
                }
                Decoded::Animation(Some(animation)) => {
                    self.failed.remove(&key);
                    self.put_animation(key, AnimatedPreview::new(animation));
                }
                Decoded::Sprite(spec, Some(image)) => {
                    self.failed.remove(&key);
                    let texture = self.upload_static_texture(ctx, &image);
                    uploads += 1;
                    self.put_animation(key, AnimatedPreview::new_sprite(spec, &image, texture));
                }
                Decoded::Image(None) | Decoded::Animation(None) | Decoded::Sprite(_, None) => {
                    self.decode_failed(key);
                }
            }
            ctx.request_repaint();
        }
        // Over budget: the rest next frame.
        ctx.request_repaint();
    }

    fn decode_failed(&mut self, key: String) {
        if !key.starts_with(ICON_EXT_PREFIX) {
            log::warn!("could not read the thumbnail {key}");
            self.unreadable.push(key.clone());
        }
        self.failed.insert(key, Instant::now());
        if self.failed.len() > FAILURES_KEPT {
            self.failed.retain(|_, at| at.elapsed() < RETRY_AFTER);
        }
    }

    /// The core's files that could not be read since the last call, for the
    /// core to make again.
    pub fn take_unreadable(&mut self) -> Vec<String> {
        std::mem::take(&mut self.unreadable)
    }

    /// Waits for what was asked to be decoded, and uploads it.
    #[cfg(test)]
    pub fn wait_for_idle(&mut self, ctx: &Context) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            self.frame_uploads = 0;
            self.upload_time = Duration::ZERO;
            self.poll_results(ctx);
            if self.pending.is_empty() || Instant::now() >= deadline {
                return;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Draws `media` as what the core made, from now on: for tests of the
    /// drawing that don't run the core's media service.
    #[cfg(test)]
    pub fn pin_core_media(&mut self, media: CoreMediaMap) {
        self.core_media = media;
        self.pinned_media = true;
    }

    /// Whether the texture `key` (a file the core made, say) is held.
    #[cfg(test)]
    pub fn holds_texture(&self, key: &str) -> bool {
        self.textures.contains(key)
    }

    /// Whether the animation `key` (a file the core made) is decoded.
    #[cfg(test)]
    pub fn holds_animation(&self, key: &str) -> bool {
        self.animations.contains(key)
    }

    /// Hands `key` to the workers, unless it is with them already or failed
    /// a moment ago.
    fn ask(&mut self, key: &str, job: impl FnOnce() -> Job) {
        if self.pending.contains(key)
            || self
                .failed
                .get(key)
                .is_some_and(|at| at.elapsed() < RETRY_AFTER)
        {
            return;
        }
        self.failed.remove(key);
        self.pending.insert(key.to_owned());
        self.queue.push(key.to_owned(), job());
        self.last_asset_activity = Instant::now();
    }

    /// The texture of an image file the core made, once decoded.
    pub fn request_file_texture(&mut self, file: &str) -> Option<TextureHandle> {
        if file.is_empty() {
            return None;
        }
        self.desired_assets.insert(file.to_owned());
        if let Some(texture) = self.textures.get(file) {
            return Some(texture.clone());
        }
        self.ask(file, || Job::Still(PathBuf::from(file)));
        None
    }

    fn put_texture(&mut self, key: String, texture: TextureHandle) {
        let (desired, previous) = (&self.desired_assets, &self.previous_desired);
        let wanted = |key: &str| desired.contains(key) || previous.contains(key);
        // Full: the oldest texture not on screen makes room. Dropping one
        // that is would only decode it again next frame, so when everything
        // held is on screen the cache holds more instead.
        if self.textures.len() == self.textures.cap().get() && !self.textures.contains(&key) {
            let unwanted = self
                .textures
                .iter()
                .rev()
                .find(|(held, _)| !wanted(held))
                .map(|(held, _)| held.clone());
            if let Some(unwanted) = unwanted {
                if let Some(evicted) = self.textures.pop(&unwanted) {
                    self.texture_bytes = self.texture_bytes.saturating_sub(texture_bytes(&evicted));
                }
            } else if let Some(grown) =
                std::num::NonZero::new((self.textures.cap().get() + 64).min(MAX_TEXTURES_HELD))
            {
                self.textures.resize(grown);
            }
        }
        let bytes = texture_bytes(&texture);
        if let Some((_, previous)) = self.textures.push(key, texture) {
            self.texture_bytes = self.texture_bytes.saturating_sub(texture_bytes(&previous));
        }
        self.texture_bytes = self.texture_bytes.saturating_add(bytes);
        // Over the byte budget the oldest go, but not what is on screen; when
        // nothing else is left the budget is exceeded until it scrolls away.
        let mut spared = 0;
        while self.texture_bytes > MAX_STATIC_TEXTURE_BYTES && spared < self.textures.len() {
            let Some((oldest, evicted)) = self.textures.pop_lru() else {
                break;
            };
            if wanted(&oldest) {
                self.textures.put(oldest, evicted);
                spared += 1;
                continue;
            }
            self.texture_bytes = self.texture_bytes.saturating_sub(texture_bytes(&evicted));
        }
        #[cfg(feature = "profiling")]
        puffin::profile_scope!(
            "lwa_fm::assets::cache_bytes::static",
            &format!("{} bytes", self.texture_bytes)
        );
    }

    fn upload_static_texture(&mut self, ctx: &Context, image: &DecodedImage) -> TextureHandle {
        let started = Instant::now();
        let texture = ctx.load_texture(
            image.name.clone(),
            ColorImage::from_rgba_unmultiplied([image.width, image.height], &image.rgba),
            TextureOptions::LINEAR,
        );
        self.upload_time += started.elapsed();
        self.frame_uploads += 1;
        self.total_uploads += 1;
        texture
    }

    fn put_animation(&mut self, key: String, animation: AnimatedPreview) {
        let bytes = animation.byte_len;
        let mut animation = animation;
        if let Some(previous) = self.animations.peek_mut(&key) {
            animation.texture = previous.texture.take();
            animation.started_at = previous.started_at;
        }
        if let Some((_, previous)) = self.animations.push(key, animation) {
            self.animation_bytes = self.animation_bytes.saturating_sub(previous.byte_len);
        }
        self.animation_bytes = self.animation_bytes.saturating_add(bytes);
        while self.animation_bytes > MAX_ANIMATION_BYTES {
            let Some((_key, evicted)) = self.animations.pop_lru() else {
                break;
            };
            self.animation_bytes = self.animation_bytes.saturating_sub(evicted.byte_len);
        }
        #[cfg(feature = "profiling")]
        puffin::profile_scope!(
            "lwa_fm::assets::cache_bytes::animated",
            &format!("{} bytes", self.animation_bytes)
        );
    }

    pub const fn set_icon_size(&mut self, size: IconSize) {
        self.icon_size = size;
    }

    pub const fn icon_size(&self) -> IconSize {
        self.icon_size
    }

    /// A small thumbnail or icon for list rows and placeholders.
    pub fn request_entry_texture(&mut self, entry: &EntryRef<'_>) -> Option<TextureHandle> {
        self.entry_texture_at_edge(entry, IconSize::Small, LIST_EDGE)
            .map(|(texture, _)| texture)
    }

    /// The entry's thumbnail drawn at `target` size, or its type icon until
    /// the thumbnail is ready. The flag tells which: `true` for a thumbnail.
    pub fn request_entry_texture_for_size(
        &mut self,
        entry: &EntryRef<'_>,
        target: egui::Vec2,
        pixels_per_point: f32,
    ) -> Option<(TextureHandle, bool)> {
        let size = self.icon_size;
        self.entry_texture_at_edge(entry, size, edge_of(target, pixels_per_point))
    }

    /// Decodes the entry's thumbnail ahead of it scrolling into view.
    pub fn prefetch_entry_texture_for_size(
        &mut self,
        entry: &EntryRef<'_>,
        target: egui::Vec2,
        pixels_per_point: f32,
    ) {
        let _ = self.request_entry_texture_for_size(entry, target, pixels_per_point);
    }

    fn entry_texture_at_edge(
        &mut self,
        entry: &EntryRef<'_>,
        size: IconSize,
        edge: u32,
    ) -> Option<(TextureHandle, bool)> {
        let path = entry.get_path();
        if entry.is_file()
            && let Some(texture) = self.still_texture(&path, edge)
        {
            return Some((texture, true));
        }
        // Packages are looked up by path, like folders: every app has its own icon.
        let by_extension = entry.is_file() && !entry.is_package();
        self.request_file_icon_texture(&path, by_extension, size)
            .map(|texture| (texture, false))
    }

    /// The core's still thumbnail of `path` that fits `edge` best, once
    /// decoded; while it is, another of its sizes that is.
    fn still_texture(&mut self, path: &Path, edge: u32) -> Option<TextureHandle> {
        let media = Arc::clone(&self.core_media);
        let files = by_fit(&media.get(path)?.stills, edge);
        let best = self.request_file_texture(files.first()?);
        best.or_else(|| {
            files[1..]
                .iter()
                .find_map(|file| self.textures.get(*file).cloned())
        })
    }

    /// The frame on screen of the core's animated preview of `path` that
    /// fits `edge` best, once decoded.
    fn animation_texture(
        &mut self,
        ctx: &Context,
        path: &Path,
        edge: u32,
    ) -> Option<AnimationFrame> {
        let media = Arc::clone(&self.core_media);
        let file = *by_fit(&media.get(path)?.animations, edge).first()?;
        self.desired_assets.insert(file.to_owned());
        if !self.animations.contains(file) {
            self.ask(file, || Job::Animation(PathBuf::from(file)));
            return None;
        }
        if self.previews_paused {
            return self.held_animated_preview(file);
        }
        self.render_animated_preview(ctx, file)
    }

    /// What plays on the entry's grid tile, drawn at `target` size: the
    /// core's animated preview, while it has one for the tile (with UV rect
    /// for GPU sprite sheets).
    pub fn request_animation_frame_for_size(
        &mut self,
        ctx: &Context,
        entry: &EntryRef<'_>,
        target: egui::Vec2,
    ) -> Option<AnimationFrame> {
        if !entry.is_file() {
            return None;
        }
        let edge = edge_of(target, ctx.pixels_per_point());
        self.animation_texture(ctx, &entry.get_path(), edge)
    }

    /// What plays on the entry's grid tile, drawn at `target` size: the
    /// texture handle for callers that do not step UVs.
    #[cfg(test)]
    pub fn request_animation_for_size(
        &mut self,
        ctx: &Context,
        entry: &EntryRef<'_>,
        target: egui::Vec2,
    ) -> Option<TextureHandle> {
        self.request_animation_frame_for_size(ctx, entry, target)
            .map(|frame| frame.texture)
    }

    pub fn request_preview(&mut self, ctx: &Context, entry: &EntryRef<'_>) -> Preview {
        self.request_preview_at_size(ctx, entry, egui::Vec2::splat(300.0))
    }

    /// The entry drawn large, at `target` size: its animation when the core
    /// made one, else its largest fitting thumbnail.
    pub fn request_preview_at_size(
        &mut self,
        ctx: &Context,
        entry: &EntryRef<'_>,
        target: egui::Vec2,
    ) -> Preview {
        if !entry.is_file() {
            return Preview::Fallback;
        }
        let Some(kind) = kinds::media_kind(Path::new(entry.file_name)) else {
            return Preview::Fallback;
        };
        let edge = edge_of(target, ctx.pixels_per_point());
        let path = entry.get_path();
        if kind.is_animated()
            && let Some(frame) = self.animation_texture(ctx, &path, edge)
        {
            return if frame.uv
                == egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
            {
                Preview::Ready(frame.texture)
            } else {
                Preview::Sprite(frame)
            };
        }
        if let Some(texture) = self.still_texture(&path, edge) {
            return Preview::Ready(texture);
        }
        match self
            .core_media
            .get(&path)
            .and_then(|media| media.preview.as_ref())
        {
            Some(PreviewState::Unavailable) => Preview::Unavailable {
                reason: "The file could not be read.".to_owned(),
            },
            _ => Preview::Pending,
        }
    }

    /// The frame on screen, without advancing or uploading another.
    fn held_animated_preview(&mut self, key: &str) -> Option<AnimationFrame> {
        let animation = self.animations.get_mut(key)?;
        // Still in use, so `end_frame` must not release the texture.
        animation.last_used = Instant::now();
        let texture = animation.texture.clone()?;
        if let Some(spec) = animation.sprite {
            let (u0, v0, u1, v1) = spec.uv_rect(animation.texture_frame.unwrap_or(0) as u32);
            let cell_size = animation
                .sprite_cell
                .unwrap_or_else(|| texture.resolution_vec2());
            Some(AnimationFrame {
                texture,
                uv: egui::Rect::from_min_max(egui::pos2(u0, v0), egui::pos2(u1, v1)),
                cell_size,
            })
        } else {
            let cell_size = texture.resolution_vec2();
            Some(AnimationFrame {
                texture,
                uv: egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                cell_size,
            })
        }
    }

    fn render_animated_preview(&mut self, ctx: &Context, key: &str) -> Option<AnimationFrame> {
        let can_upload = self.frame_uploads < MAX_TEXTURES_PER_FRAME
            && (self.frame_uploads == 0 || self.upload_time < UPLOAD_BUDGET);
        let gpu_bytes: usize = self
            .animations
            .iter()
            .filter_map(|(_, animation)| animation.texture.as_ref())
            .map(TextureHandle::byte_size)
            .sum();
        let animation = self.animations.get_mut(key)?;
        let (index, next_frame) = animation.current_frame();
        if animation.frame_count() > 1 {
            ctx.request_repaint_after(next_frame);
        }
        // Fast path for GPU contact-strip sprite sheets: zero uploads, just UV math!
        if let Some(spec) = animation.sprite {
            let texture = animation.texture.clone()?;
            animation.texture_frame = Some(index);
            let (u0, v0, u1, v1) = spec.uv_rect(index as u32);
            let cell_size = animation
                .sprite_cell
                .unwrap_or_else(|| texture.resolution_vec2());
            return Some(AnimationFrame {
                texture,
                uv: egui::Rect::from_min_max(egui::pos2(u0, v0), egui::pos2(u1, v1)),
                cell_size,
            });
        }
        let frame = animation.frames.get(index)?;
        let full_uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
        if animation.texture_frame == Some(index) {
            let texture = animation.texture.clone()?;
            let cell_size = texture.resolution_vec2();
            return Some(AnimationFrame {
                texture,
                uv: full_uv,
                cell_size,
            });
        }
        let old_bytes = animation
            .texture
            .as_ref()
            .map_or(0, TextureHandle::byte_size);
        if !can_upload
            || gpu_bytes.saturating_sub(old_bytes) + frame.byte_len() > MAX_ANIMATION_GPU_BYTES
        {
            ctx.request_repaint_after(Duration::from_millis(16));
            let texture = animation.texture.clone()?;
            let cell_size = texture.resolution_vec2();
            return Some(AnimationFrame {
                texture,
                uv: full_uv,
                cell_size,
            });
        }
        let started = Instant::now();
        let image = ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
        if let Some(texture) = animation.texture.as_mut() {
            texture.set(image, TextureOptions::LINEAR);
        } else {
            animation.texture = Some(ctx.load_texture(key, image, TextureOptions::LINEAR));
        }
        animation.texture_frame = Some(index);
        self.upload_time += started.elapsed();
        self.frame_uploads += 1;
        self.total_uploads += 1;
        let texture = animation.texture.clone()?;
        let cell_size = texture.resolution_vec2();
        Some(AnimationFrame {
            texture,
            uv: full_uv,
            cell_size,
        })
    }

    fn request_file_icon_texture(
        &mut self,
        path: &Path,
        is_file: bool,
        size: IconSize,
    ) -> Option<TextureHandle> {
        let key = if is_file {
            format!("{}{}", icon_key(path, false), size.cache_suffix())
        } else {
            format!("{}{}", directory_icon_key(path), size.cache_suffix())
        };
        self.desired_assets.insert(key.clone());
        if let Some(texture) = self.textures.get(&key) {
            return Some(texture.clone());
        }
        self.ask(&key, || Job::Icon {
            lookup_arg: if is_file {
                path.to_string_lossy().into_owned()
            } else {
                directory_lookup_arg(path)
            },
            size,
        });
        None
    }
}

/// The edge in pixels of something drawn at `target` points.
fn edge_of(target: egui::Vec2, pixels_per_point: f32) -> u32 {
    (target.max_elem() * pixels_per_point).max(1.0) as u32
}

impl Default for AssetManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AssetManager {
    fn drop(&mut self) {
        self.queue.close();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

fn directory_icon_key(path: &Path) -> String {
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
        FOLDER_ICON_KEY.to_string()
    }
    #[cfg(target_os = "macos")]
    {
        let mut h = DefaultHasher::new();
        path.to_string_lossy().to_lowercase().hash(&mut h);
        let hash = h.finish();
        format!("{FOLDER_ICON_KEY}_{hash:016x}")
    }
}

fn icon_key(path: &Path, is_dir: bool) -> String {
    if is_dir {
        return FOLDER_ICON_KEY.to_string();
    }
    path.extension()
        .and_then(std::ffi::OsStr::to_str)
        .map_or_else(
            || NO_EXT_ICON_KEY.to_string(),
            // Single allocation: build `icon_<ext>` and ASCII-lowercase in
            // place (the `icon_` prefix is already lowercase, so this matches
            // the previous `format!("{ICON_EXT_PREFIX}{}", ext.to_lowercase())`
            // for the ascii extensions we actually cache).
            |ext| {
                let mut s = String::with_capacity(ICON_EXT_PREFIX.len() + ext.len());
                s.push_str(ICON_EXT_PREFIX);
                s.push_str(ext);
                s.make_ascii_lowercase();
                s
            },
        )
}

#[cfg(target_os = "macos")]
fn directory_lookup_arg(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

#[cfg(not(target_os = "macos"))]
fn directory_lookup_arg(_path: &Path) -> String {
    "folder".to_string()
}

pub fn entry_has_animated_preview(entry: &EntryRef<'_>) -> bool {
    kinds::media_kind(Path::new(entry.file_name)).is_some_and(kinds::MediaKind::is_animated)
}

#[allow(
    clippy::items_after_statements,
    reason = "test fixture bypass precedes platform icon extraction"
)]
#[cfg_attr(
    all(test, windows),
    expect(
        clippy::unnecessary_wraps,
        reason = "the deterministic test loader preserves the fallible native API"
    )
)]
fn load_system_icon_image(lookup_arg: &str, icon_size: IconSize) -> Option<DecodedImage> {
    #[cfg(all(test, windows))]
    {
        Some(deterministic_test_document_icon(lookup_arg, icon_size))
    }

    #[cfg(not(all(test, windows)))]
    {
        #[cfg(test)]
        if Path::new(lookup_arg)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .is_none_or(|ext| ext.eq_ignore_ascii_case("txt"))
            && lookup_arg != "folder"
        {
            return Some(deterministic_test_document_icon(lookup_arg, icon_size));
        }
        // The Windows shell/GDI extraction used by `systemicons` is not reliably
        // re-entrant. Serializing this short call prevents corrupt/alternate
        // generic icons when several quick workers request extensions together.
        static SYSTEM_ICON_EXTRACTION: std::sync::LazyLock<Mutex<()>> =
            std::sync::LazyLock::new(|| Mutex::new(()));
        let _guard = SYSTEM_ICON_EXTRACTION
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let px = icon_size.system_icon_px();
        // `systemicons` cannot look up a macOS path that is not ASCII, and it
        // goes through a temporary file.
        #[cfg(target_os = "macos")]
        let bytes = {
            let Some(bytes) = crate::macos_tools::icon_png(lookup_arg, f64::from(px)) else {
                log::warn!("icon_png failed for {lookup_arg:?}");
                return None;
            };
            bytes
        };
        #[cfg(not(target_os = "macos"))]
        let bytes = match systemicons::get_icon(lookup_arg, px) {
            Ok(b) => b,
            Err(e) => {
                log::warn!("systemicons::get_icon failed for {lookup_arg:?}: {e:?}");
                return None;
            }
        };
        let image = match image::load_from_memory(&bytes) {
            Ok(img) => img,
            Err(e) => {
                log::warn!("image::load_from_memory failed for {lookup_arg:?}: {e}");
                return None;
            }
        };
        Some(decoded_from_dynamic(&image, lookup_arg.to_string()))
    }
}

#[cfg(test)]
fn deterministic_test_document_icon(lookup_arg: &str, icon_size: IconSize) -> DecodedImage {
    let size = icon_size.system_icon_px().max(16) as u32;
    let mut image = image::RgbaImage::new(size, size);
    let left = size / 5;
    let right = size - left;
    let top = size / 20;
    let bottom = size - top;
    let fold = size / 4;
    for y in top..bottom {
        for x in left..right {
            if x > right - fold && y < top + fold && x - (right - fold) > y - top {
                continue;
            }
            let border = x == left || x + 1 == right || y == top || y + 1 == bottom;
            image.put_pixel(
                x,
                y,
                if border {
                    image::Rgba([145, 145, 145, 255])
                } else {
                    image::Rgba([245, 245, 245, 255])
                },
            );
        }
    }
    for offset in 1..fold {
        let x = right - fold + offset;
        let y = top + offset;
        image.put_pixel(x, y, image::Rgba([145, 145, 145, 255]));
    }
    for line in [2u32, 3, 4, 5] {
        let y = top + fold + line * size / 10;
        for x in (left + size / 10)..(right - size / 10) {
            image.put_pixel(x, y, image::Rgba([170, 170, 170, 255]));
        }
    }
    DecodedImage {
        name: lookup_arg.to_owned(),
        width: size as usize,
        height: size as usize,
        rgba: image.into_raw().into(),
    }
}

#[cfg(test)]
#[path = "assets/integration_tests.rs"]
mod media_integration_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use dirfleet_effects::media::cache::thumbnail_cache_path;
    use dirfleet_effects::media::video::{PreviewSpec, SourceKey};
    use dirfleet_effects::media::{
        AnimatedSourceKind, ThumbnailKind, VIDEO_PREVIEW_FRAMES, encode_animation_gif,
        load_or_generate_thumbnail,
    };
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame, RgbaImage};
    use std::sync::atomic::AtomicBool;

    fn tiny_animation() -> DecodedAnimation {
        DecodedAnimation {
            frames: vec![DecodedImage {
                name: "tiny".into(),
                width: 2,
                height: 2,
                rgba: vec![255; 16].into(),
            }],
            frame_delays: vec![VIDEO_PREVIEW_FRAME_DELAY],
            source_timestamps: vec![Duration::ZERO],
        }
    }

    /// A folder of its own under the temporary folder, gone when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("lwa_assets_{name}_{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("folder");
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn media_map(path: &Path, media: CoreMedia) -> CoreMediaMap {
        let mut map = HashMap::new();
        map.insert(path.to_path_buf(), media);
        Arc::new(map)
    }

    /// Asks for `entry`'s thumbnail over frames until it is decoded.
    fn decoded_thumbnail(
        assets: &mut AssetManager,
        ctx: &Context,
        entry: &EntryRef<'_>,
    ) -> Option<(TextureHandle, bool)> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            assets.begin_frame();
            let found = assets.request_entry_texture_for_size(entry, egui::Vec2::splat(80.0), 2.0);
            if found.as_ref().is_some_and(|(_, thumbnail)| *thumbnail) || Instant::now() > deadline
            {
                return found;
            }
            assets.wait_for_idle(ctx);
            assets.end_frame();
        }
    }

    #[test]
    fn the_core_s_thumbnail_is_drawn_once_decoded_and_the_icon_until_then() {
        let folder = Folder::new("thumbnail");
        let photo = folder.0.join("photo.jpg");
        fs::write(&photo, b"not read: the core made the thumbnail").expect("photo");
        let made = folder.0.join("made.png");
        RgbaImage::from_pixel(12, 8, image::Rgba([200, 30, 30, 255]))
            .save(&made)
            .expect("thumbnail");
        let entry = crate::data::files::DirEntry::test_new(&photo.to_string_lossy());
        let ctx = Context::default();
        let mut assets = AssetManager::new();

        // Nothing from the core yet: the type's icon.
        assets.begin_frame();
        let first =
            assets.request_entry_texture_for_size(&entry.entry_ref(), egui::Vec2::splat(80.0), 2.0);
        assert!(first.is_none_or(|(_, thumbnail)| !thumbnail));
        assets.end_frame();

        let mut media = CoreMedia::default();
        CoreMedia::add(&mut media.stills, 160, &made.to_string_lossy());
        assets.set_core_media(&media_map(&entry.get_path(), media));
        let (texture, thumbnail) =
            decoded_thumbnail(&mut assets, &ctx, &entry.entry_ref()).expect("drawn");
        assert!(thumbnail, "the core's file, not the icon");
        assert_eq!(texture.resolution(), [12, 8]);
        assert_eq!(assets.take_unreadable(), Vec::<String>::new());
    }

    #[test]
    fn a_thumbnail_that_cannot_be_read_goes_back_to_the_core() {
        let folder = Folder::new("unreadable");
        let photo = folder.0.join("photo.jpg");
        let made = folder.0.join("broken.jpg");
        fs::write(&made, b"truncated").expect("thumbnail");
        let entry = crate::data::files::DirEntry::test_new(&photo.to_string_lossy());
        let ctx = Context::default();
        let mut assets = AssetManager::new();
        let mut media = CoreMedia::default();
        CoreMedia::add(&mut media.stills, 160, &made.to_string_lossy());
        assets.set_core_media(&media_map(&entry.get_path(), media));
        assets.begin_frame();
        let _ =
            assets.request_entry_texture_for_size(&entry.entry_ref(), egui::Vec2::splat(80.0), 2.0);
        assets.wait_for_idle(&ctx);
        assert_eq!(
            assets.take_unreadable(),
            [made.to_string_lossy().into_owned()]
        );
        // Not tried again every frame.
        let _ =
            assets.request_entry_texture_for_size(&entry.entry_ref(), egui::Vec2::splat(80.0), 2.0);
        assert!(!assets.pending.contains(made.to_string_lossy().as_ref()));
    }

    #[test]
    fn the_size_that_covers_the_drawing_is_taken_first() {
        let files = vec![
            (64, "small".to_owned()),
            (480, "large".to_owned()),
            (240, "medium".to_owned()),
        ];
        assert_eq!(by_fit(&files, 200), ["medium", "large", "small"]);
        assert_eq!(by_fit(&files, 40), ["small", "medium", "large"]);
        assert_eq!(by_fit(&files, 900), ["large", "medium", "small"]);
        let mut added = Vec::new();
        CoreMedia::add(&mut added, 64, "a");
        CoreMedia::add(&mut added, 160, "a");
        CoreMedia::add(&mut added, 160, "");
        assert_eq!(added, [(64, "a".to_owned())], "each file once");
    }

    #[test]
    fn the_core_s_animated_preview_plays_and_holds_still_behind_a_dialog() {
        let folder = Folder::new("animation");
        let clip = folder.0.join("clip.mp4");
        let gif = folder.0.join("clip_playing.gif");
        let animation = DecodedAnimation {
            frames: (0..3_u8)
                .map(|index| DecodedImage {
                    name: format!("frame-{index}"),
                    width: 20,
                    height: 10,
                    rgba: RgbaImage::from_pixel(20, 10, image::Rgba([index * 80, 40, 90, 255]))
                        .into_raw()
                        .into(),
                })
                .collect(),
            frame_delays: vec![Duration::from_millis(100); 3],
            source_timestamps: vec![Duration::ZERO; 3],
        };
        fs::write(&gif, encode_animation_gif(&animation).expect("encodes")).expect("writes");
        let entry = crate::data::files::DirEntry::test_new(&clip.to_string_lossy());
        let ctx = Context::default();
        let mut assets = AssetManager::new();
        let mut media = CoreMedia::default();
        CoreMedia::add(&mut media.animations, 240, &gif.to_string_lossy());
        assets.set_core_media(&media_map(&entry.get_path(), media));
        let target = egui::Vec2::splat(120.0);
        assets.begin_frame();
        assert!(
            assets
                .request_animation_for_size(&ctx, &entry.entry_ref(), target)
                .is_none()
        );
        assets.wait_for_idle(&ctx);
        let playing = assets
            .request_animation_for_size(&ctx, &entry.entry_ref(), target)
            .expect("plays");
        assert_eq!(playing.resolution(), [20, 10]);
        let held = assets
            .animations
            .peek(gif.to_string_lossy().as_ref())
            .expect("held");
        assert_eq!(held.frames.len(), 3);
        assets.set_previews_paused(true);
        let paused = assets
            .request_animation_for_size(&ctx, &entry.entry_ref(), target)
            .expect("the frame on screen stays");
        assert_eq!(paused.id(), playing.id());
        assert!(matches!(
            assets.request_preview_at_size(&ctx, &entry.entry_ref(), target),
            Preview::Ready(_)
        ));
    }

    #[test]
    fn sprite_sheet_plays_from_single_texture_with_uv_rects() {
        let dir = std::env::temp_dir().join(format!("lwa_fm_sprite_test_{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let sprite = dir.join("clip_strip_v1_2x2n4d250.jpg");
        image::RgbImage::from_pixel(80, 40, image::Rgb([100, 150, 200]))
            .save(&sprite)
            .expect("write sprite");
        let entry = crate::data::files::DirEntry::test_new("/virtual/clip.mp4");
        let ctx = Context::default();
        let mut assets = AssetManager::new();
        assets.set_core_media(&media_map(
            &entry.get_path(),
            CoreMedia {
                animations: vec![(160, sprite.to_string_lossy().into_owned())],
                ..CoreMedia::default()
            },
        ));
        let target = egui::Vec2::splat(120.0);
        assets.begin_frame();
        assert!(
            assets
                .request_animation_frame_for_size(&ctx, &entry.entry_ref(), target)
                .is_none()
        );
        assets.wait_for_idle(&ctx);
        let first = assets
            .request_animation_frame_for_size(&ctx, &entry.entry_ref(), target)
            .expect("sprite frame");
        assert_eq!(first.cell_size, egui::vec2(40.0, 20.0));
        assert_eq!(
            first.uv,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(0.5, 0.5))
        );
        let key = sprite.to_string_lossy().into_owned();
        let held = assets.animations.peek_mut(&key).expect("sprite held");
        assert!(held.frames.is_empty(), "no per-frame RGBA clones kept");
        held.started_at = Instant::now()
            .checked_sub(Duration::from_millis(300))
            .expect("past");
        // Even with frame_uploads exhausted, UV stepping keeps playing!
        assets.frame_uploads = MAX_TEXTURES_PER_FRAME;
        let second = assets
            .request_animation_frame_for_size(&ctx, &entry.entry_ref(), target)
            .expect("second uv frame");
        assert_eq!(second.texture.id(), first.texture.id());
        assert_eq!(
            second.uv,
            egui::Rect::from_min_max(egui::pos2(0.5, 0.0), egui::pos2(1.0, 0.5))
        );
        assert!(matches!(
            assets.request_preview_at_size(&ctx, &entry.entry_ref(), target),
            Preview::Sprite(_)
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_inspector_says_when_the_core_could_not_make_a_preview() {
        let entry = crate::data::files::DirEntry::test_new("/virtual/broken.png");
        let ctx = Context::default();
        let mut assets = AssetManager::new();
        let target = egui::Vec2::splat(200.0);
        assert!(matches!(
            assets.request_preview_at_size(&ctx, &entry.entry_ref(), target),
            Preview::Pending
        ));
        assets.set_core_media(&media_map(
            &entry.get_path(),
            CoreMedia {
                preview: Some(PreviewState::Unavailable),
                ..CoreMedia::default()
            },
        ));
        assert!(matches!(
            assets.request_preview_at_size(&ctx, &entry.entry_ref(), target),
            Preview::Unavailable { .. }
        ));
        let folder = crate::data::files::DirEntry::test_new("/virtual/folder.txt");
        assert!(matches!(
            assets.request_preview_at_size(&ctx, &folder.entry_ref(), target),
            Preview::Fallback
        ));
    }

    #[test]
    fn textures_on_screen_are_kept_when_the_cache_is_full() {
        let ctx = Context::default();
        let mut assets = AssetManager::new();
        let texture = |name: &str| {
            ctx.load_texture(
                name,
                ColorImage::new([2, 2], vec![egui::Color32::WHITE; 4]),
                TextureOptions::LINEAR,
            )
        };
        // The oldest few are what the last frame drew.
        for index in 0..TEXTURE_CAPACITY {
            assets.put_texture(index.to_string(), texture(&index.to_string()));
        }
        for index in 0..8 {
            assets.desired_assets.insert(index.to_string());
        }
        assets.begin_frame();
        for index in TEXTURE_CAPACITY..TEXTURE_CAPACITY + 16 {
            assets.put_texture(index.to_string(), texture(&index.to_string()));
        }
        for index in 0..8 {
            assert!(
                assets.textures.contains(&index.to_string()),
                "texture {index} is on screen"
            );
        }
        assert!(
            !assets.textures.contains(&"8".to_owned()),
            "what is not on screen still goes"
        );
        assert_eq!(
            assets.texture_bytes,
            assets
                .textures
                .iter()
                .map(|(_, texture)| texture.byte_size())
                .sum::<usize>()
        );
    }

    #[test]
    fn lru_accounting_matches_retained_textures_and_frames() {
        let ctx = Context::default();
        let mut assets = AssetManager::new();
        for index in 0..TEXTURE_CAPACITY + 3 {
            assets.put_texture(
                index.to_string(),
                ctx.load_texture(
                    index.to_string(),
                    ColorImage::new([2, 2], vec![egui::Color32::WHITE; 4]),
                    TextureOptions::LINEAR,
                ),
            );
        }
        assert_eq!(assets.texture_bytes, TEXTURE_CAPACITY * 16);
        assert_eq!(
            assets.texture_bytes,
            assets
                .textures
                .iter()
                .map(|(_, texture)| texture.byte_size())
                .sum::<usize>()
        );
        for index in 0..ANIMATION_CAPACITY + 3 {
            assets.put_animation(index.to_string(), AnimatedPreview::new(tiny_animation()));
        }
        assert_eq!(assets.animation_bytes, ANIMATION_CAPACITY * 16);
        assets.put_animation("replacement".into(), AnimatedPreview::new(tiny_animation()));
        assets.put_animation("replacement".into(), AnimatedPreview::new(tiny_animation()));
        assert_eq!(
            assets.animation_bytes,
            assets
                .animations
                .iter()
                .map(|(_, animation)| animation.byte_len)
                .sum::<usize>()
        );
    }

    #[test]
    fn deferred_upload_retains_last_frame_and_reuses_texture() {
        let ctx = Context::default();
        let mut assets = AssetManager::new();
        let mut decoded = tiny_animation();
        decoded.frames.push(DecodedImage {
            name: "next".into(),
            width: 2,
            height: 2,
            rgba: vec![100; 16].into(),
        });
        decoded.frame_delays.push(VIDEO_PREVIEW_FRAME_DELAY);
        decoded.source_timestamps.push(Duration::from_secs(1));
        assets.put_animation("preview".into(), AnimatedPreview::new(decoded));
        let first = assets
            .render_animated_preview(&ctx, "preview")
            .expect("first frame");
        assets
            .animations
            .peek_mut("preview")
            .expect("preview")
            .started_at = Instant::now()
            .checked_sub(Duration::from_millis(300))
            .expect("past");
        assets.frame_uploads = MAX_TEXTURES_PER_FRAME;
        let deferred = assets
            .render_animated_preview(&ctx, "preview")
            .expect("must retain visible frame");
        assert_eq!(first.texture.id(), deferred.texture.id());
        assert_eq!(
            assets
                .animations
                .peek("preview")
                .expect("preview")
                .texture_frame,
            Some(0)
        );
        assets.begin_frame();
        let next = assets
            .render_animated_preview(&ctx, "preview")
            .expect("next frame");
        assert_eq!(first.texture.id(), next.texture.id());
        assert_eq!(
            assets
                .animations
                .peek("preview")
                .expect("preview")
                .texture_frame,
            Some(1)
        );
        assets
            .animations
            .peek_mut("preview")
            .expect("preview")
            .last_used = Instant::now()
            .checked_sub(Duration::from_secs(3))
            .expect("past");
        assets.end_frame();
        assert!(
            assets
                .animations
                .peek("preview")
                .expect("preview")
                .texture
                .is_none()
        );
    }

    #[test]
    fn source_revision_changes_thumbnail_cache_key() {
        let path = Path::new("example.jpg");
        let first = thumbnail_cache_path(path, 96, 1, 10);
        let second = thumbnail_cache_path(path, 96, 2, 10);
        assert_ne!(first, second);
        assert!(first.to_string_lossy().ends_with("_v8.jpg"));
    }

    #[test]
    fn animated_cache_key_tracks_revision_and_settings() {
        let path = Path::new("example.mp4");
        let key = |revision| {
            media::preview_cache_path(
                &SourceKey::new(path, revision, 10),
                PreviewSpec::new(240),
                AnimatedSourceKind::Video,
            )
        };
        assert_ne!(key(1), key(2));
        assert!(key(1).to_string_lossy().ends_with("_overview_v9.bin"));
    }

    #[test]
    fn gif_preview_decodes_and_resamples_off_thread_format() {
        let mut bytes = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut bytes);
            encoder.set_repeat(Repeat::Infinite).expect("repeat");
            for index in 0..20 {
                let image = RgbaImage::from_pixel(480, 100, image::Rgba([index, 40, 80, 255]));
                encoder
                    .encode_frame(Frame::from_parts(
                        image,
                        0,
                        0,
                        Delay::from_numer_denom_ms(100, 1),
                    ))
                    .expect("encode frame");
            }
        }
        let decoded = media::decode_gif(&bytes, PreviewSpec::new(240), &AtomicBool::new(false))
            .expect("animated GIF should decode");
        assert_eq!(decoded.frames.len(), VIDEO_PREVIEW_FRAMES as usize);
        assert_eq!(decoded.frame_delays.len(), decoded.frames.len());
        assert!(
            decoded
                .frames
                .iter()
                .all(|frame| frame.width.max(frame.height) <= 240)
        );
        assert_eq!(
            decoded.frame_delays.iter().copied().sum::<Duration>(),
            Duration::from_secs(2)
        );
    }

    #[test]
    fn thumbnail_cache_recovers_corruption_and_handles_concurrent_misses() {
        let unique = format!(
            "lwa_fm_thumbnail_test_{}_{}.png",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        );
        let source = std::env::temp_dir().join(unique);
        let mut rgba = RgbaImage::new(24, 24);
        for pixel in rgba.pixels_mut() {
            *pixel = image::Rgba([20, 80, 160, 0]);
        }
        rgba.save(&source).expect("save source image");
        let metadata = fs::metadata(&source).expect("source metadata");
        let meta = crate::data::files::metadata_of(&metadata);
        let cache_path = thumbnail_cache_path(&source, 64, meta.source_revision, meta.size);
        let _ = fs::remove_file(&cache_path);
        let make = |source: &Path| {
            load_or_generate_thumbnail(
                source,
                ThumbnailKind::Image,
                64,
                meta.source_revision,
                meta.size,
                &AtomicBool::new(false),
            )
        };

        let first = make(&source).expect("thumbnail miss should generate");
        assert_eq!(first.rgba[3], 0, "PNG alpha must be preserved");
        // Transparent thumbnails are cached as PNG next to the `.jpg` name.
        let png_path = cache_path.with_extension("png");
        assert!(png_path.exists() && !cache_path.exists());
        let from_cache = make(&source).expect("cached thumbnail");
        assert_eq!(from_cache.rgba[3], 0, "alpha must survive the cache");

        fs::write(&png_path, b"truncated").expect("corrupt cache");
        let recovered = make(&source).expect("corrupt cache should regenerate immediately");
        assert_eq!(recovered.rgba[3], 0);

        let _ = fs::remove_file(&png_path);
        let workers = [(), ()].map(|()| {
            let source = source.clone();
            thread::spawn(move || {
                load_or_generate_thumbnail(
                    &source,
                    ThumbnailKind::Image,
                    64,
                    meta.source_revision,
                    meta.size,
                    &AtomicBool::new(false),
                )
            })
        });
        assert!(workers.into_iter().all(|worker| {
            worker
                .join()
                .expect("thumbnail worker should not panic")
                .is_ok()
        }));
        assert!(decode::cached_thumbnail(&png_path, "cached".to_owned()).is_some());

        let _ = fs::remove_file(source);
        let _ = fs::remove_file(png_path);
    }
}
