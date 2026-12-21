//! Disk storage with bounded reads, atomic publication, and recurring eviction.
//!
//! Every entry's name starts `{source}_{version}_{entry}_v8`: sixteen hex
//! digits for the file's path, eight for its version (modified time and
//! length) and sixteen telling the entries for that version apart (size,
//! kind, the `FFmpeg` build for what `FFmpeg` makes). Overview bundles end
//! `_overview_v9.bin` instead. Anything else in the folder is from an older
//! release and is removed by maintenance, which also drops entries for
//! versions of a file other than its newest.
use lru::LruCache;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime};

static RECENCY: LazyLock<Mutex<LruCache<PathBuf, SystemTime>>> = LazyLock::new(|| {
    Mutex::new(LruCache::new(
        std::num::NonZero::new(8192).expect("recency capacity"),
    ))
});
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);
static MAINTENANCE_RUNNING: AtomicBool = AtomicBool::new(false);
static LAST_MAINTENANCE: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));

/// How much newer a use must be than the file's modified time before
/// maintenance writes it there, so the eviction order survives a restart.
const PERSIST_RECENCY_EVERY: Duration = Duration::from_hours(1);
/// How often the cache folder is swept when little was written.
const MAINTENANCE_INTERVAL: Duration = Duration::from_mins(10);
/// Written bytes that trigger a sweep before the interval is up.
const MAINTENANCE_AFTER_BYTES: u64 = 16 * 1024 * 1024;
/// Entries used this recently are never evicted: a shell may still be
/// drawing them from the path it was given.
const IN_USE: Duration = Duration::from_mins(15);
/// The generation in entry names, the overview bundles', and sprite sheets'.
const GENERATION: &str = "v8";
const OVERVIEW_GENERATION: &str = "overview_v9";
const SPRITE_GENERATION: &str = "strip_v1_";

fn recency() -> std::sync::MutexGuard<'static, LruCache<PathBuf, SystemTime>> {
    RECENCY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Records that a cache entry was used.
///
/// Recency lives in memory: a read writes nothing to the disk. Maintenance
/// carries it over to the file's modified time, in one pass, so the eviction
/// order survives a restart.
pub fn touch(path: &Path) {
    recency().put(path.to_path_buf(), SystemTime::now());
}

pub fn read_bounded(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    let file = fs::File::open(path)?;
    if file.metadata()?.len() > limit as u64 {
        return Err(std::io::Error::other("Cache entry exceeds byte limit"));
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(std::io::Error::other("Cache entry exceeds byte limit"));
    }
    touch(path);
    Ok(bytes)
}

pub fn read_overview_first(path: &Path, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut file = fs::File::open(path)?;
    if file.metadata()?.len() > limit as u64 {
        return Err(std::io::Error::other("Overview exceeds limit"));
    }
    let mut bytes = vec![0; 76];
    file.read_exact(&mut bytes)?;
    let length = u32::from_le_bytes(bytes[64..68].try_into().expect("frame length")) as usize;
    let total = 76usize
        .checked_add(length)
        .filter(|total| *total <= limit)
        .ok_or_else(|| std::io::Error::other("Overview frame exceeds limit"))?;
    bytes.resize(total, 0);
    file.read_exact(&mut bytes[76..])?;
    touch(path);
    Ok(bytes)
}

/// Counts a new cache entry towards the next sweep and marks it used.
pub(crate) fn note_write(path: &Path) {
    if let Ok(metadata) = fs::metadata(path) {
        WRITTEN_BYTES.fetch_add(metadata.len(), Ordering::Relaxed);
    }
    touch(path);
    maybe_maintain();
}

pub fn atomic_save_bytes(bytes: &[u8], path: &Path) -> bool {
    let published = publish_bytes(bytes, path);
    if published {
        note_write(path);
    }
    published
}

/// Writes `bytes` to `path` through a temporary file, so a reader never sees
/// half of it, without [`note_write`]: for writers that publish while
/// holding a lock and note the write once they let go.
pub fn publish_bytes(bytes: &[u8], path: &Path) -> bool {
    let tmp = atomic_temp_path(path, "bin");
    if fs::write(&tmp, bytes).is_ok() && fs::rename(&tmp, path).is_ok() {
        true
    } else {
        let _ = fs::remove_file(tmp);
        false
    }
}

pub fn maybe_maintain() {
    let mut last = LAST_MAINTENANCE
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    if last.is_some_and(|time| time.elapsed() < MAINTENANCE_INTERVAL)
        && WRITTEN_BYTES.load(Ordering::Relaxed) < MAINTENANCE_AFTER_BYTES
    {
        return;
    }
    if MAINTENANCE_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    *last = Some(Instant::now());
    WRITTEN_BYTES.store(0, Ordering::Relaxed);
    drop(last);
    let spawned = std::thread::Builder::new()
        .name("dirfleet_cache_maintenance".into())
        .spawn(|| {
            let swept = std::panic::catch_unwind(|| {
                maintain(&thumbnail_cache_dir(), 512 * 1024 * 1024, 384 * 1024 * 1024);
            });
            if let Err(panic) = swept {
                log::warn!(
                    "thumbnail cache maintenance panicked: {}",
                    super::process::panic_message(panic.as_ref())
                );
            }
            MAINTENANCE_RUNNING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        MAINTENANCE_RUNNING.store(false, Ordering::Release);
    }
}

/// The source and version parts of a current entry's name, or `None` for a
/// name from an older release (or not ours).
fn current_entry(name: &str) -> Option<(&str, &str)> {
    let hex = |part: &str| part.bytes().all(|byte| byte.is_ascii_hexdigit());
    let source = name.get(..16)?;
    let version = name.get(17..25)?;
    let entry = name.get(26..42)?;
    let generation = name.get(43..)?;
    let separators = [16, 25, 42].iter().all(|at| name.as_bytes()[*at] == b'_');
    let generation_ok = generation
        .strip_prefix(GENERATION)
        .is_some_and(|rest| rest.starts_with(['.', '_']))
        || generation
            .strip_prefix(OVERVIEW_GENERATION)
            .is_some_and(|rest| rest.starts_with('.'))
        || generation
            .strip_prefix(SPRITE_GENERATION)
            .is_some_and(|rest| {
                Path::new(rest)
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("jpg"))
            });
    (separators && hex(source) && hex(version) && hex(entry) && generation_ok)
        .then_some((source, version))
}

struct Member {
    path: PathBuf,
    size: u64,
    version: String,
    recency: SystemTime,
}

pub fn maintain(root: &Path, max_bytes: u64, target_bytes: u64) {
    let now = SystemTime::now();
    let in_use = |time: SystemTime| now.duration_since(time).map_or(true, |age| age < IN_USE);
    let mut groups = std::collections::HashMap::<String, Vec<Member>>::new();
    for entry in walkdir::WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
    {
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let path = entry.into_path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("tmp"))
        {
            if modified
                .elapsed()
                .is_ok_and(|age| age > Duration::from_secs(3600))
            {
                let _ = fs::remove_file(path);
            }
            continue;
        }
        let Some((source, version)) = current_entry(&name) else {
            let _ = fs::remove_file(path);
            continue;
        };
        let (source, version) = (source.to_owned(), version.to_owned());
        let recency = recency().peek(&path).copied().unwrap_or(modified);
        // Carry this session's use over to the disk, for the next one.
        if recency
            .duration_since(modified)
            .is_ok_and(|newer| newer >= PERSIST_RECENCY_EVERY)
            && let Ok(file) = fs::File::options().write(true).open(&path)
        {
            let _ = file.set_modified(recency);
        }
        groups.entry(source).or_default().push(Member {
            path,
            size: metadata.len(),
            version,
            recency,
        });
    }
    drop_older_versions(&mut groups, in_use);
    evict(groups, max_bytes, target_bytes, in_use);
}

/// Drops the entries for versions of a file other than its newest, which
/// can't be asked for again, unless something drew them just now.
fn drop_older_versions(
    groups: &mut std::collections::HashMap<String, Vec<Member>>,
    in_use: impl Fn(SystemTime) -> bool,
) {
    for members in groups.values_mut() {
        let Some(newest) = members
            .iter()
            .max_by_key(|member| member.recency)
            .map(|member| member.version.clone())
        else {
            continue;
        };
        members.retain(|member| {
            if member.version == newest || in_use(member.recency) {
                return true;
            }
            if fs::remove_file(&member.path).is_ok() {
                recency().pop(&member.path);
            }
            false
        });
    }
}

/// Above `max_bytes`, evicts the files least recently used, a whole file's
/// entries at a time, down to `target_bytes`; entries in use stay.
fn evict(
    groups: std::collections::HashMap<String, Vec<Member>>,
    max_bytes: u64,
    target_bytes: u64,
    in_use: impl Fn(SystemTime) -> bool,
) {
    let mut files: Vec<(SystemTime, u64, Vec<PathBuf>)> = groups
        .into_values()
        .filter(|members| !members.is_empty())
        .map(|members| {
            let recency = members
                .iter()
                .map(|member| member.recency)
                .max()
                .unwrap_or(SystemTime::UNIX_EPOCH);
            let size = members.iter().map(|member| member.size).sum();
            (
                recency,
                size,
                members.into_iter().map(|member| member.path).collect(),
            )
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, size, _)| *size).sum();
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(time, _, _)| *time);
    for (time, _, paths) in files {
        if total <= target_bytes {
            break;
        }
        if in_use(time) {
            continue;
        }
        for path in paths {
            let size = fs::metadata(&path).map_or(0, |metadata| metadata.len());
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(size);
                recency().pop(&path);
            }
        }
    }
}

/// Create a cache shard directory at most once per process instead of a
/// `create_dir_all` per thumbnail request.
pub fn ensure_shard(prefix: &str) -> PathBuf {
    static CREATED: LazyLock<RwLock<std::collections::HashSet<String>>> =
        LazyLock::new(|| RwLock::new(std::collections::HashSet::new()));
    let shard_name = &prefix[..2];
    let shard = thumbnail_cache_dir().join(shard_name);
    if CREATED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(shard_name)
    {
        return shard;
    }
    let mut created = CREATED.write().unwrap_or_else(PoisonError::into_inner);
    // Only success is remembered, so a cache folder deleted while the app
    // runs is created again on the next write.
    if !created.contains(shard_name) && fs::create_dir_all(&shard).is_ok() {
        created.insert(shard_name.to_owned());
    }
    drop(created);
    shard
}

pub fn source_prefix(path: &Path) -> String {
    let mut hash = stable_hasher();
    crate::paths::canonical_string(path).hash(&mut hash);
    format!("{:016x}", hash.finish())
}

/// A hasher whose output doesn't change with the Rust toolchain, so cache
/// file names and checksums stay valid across upgrades (`DefaultHasher`
/// makes no such promise).
pub fn stable_hasher() -> impl Hasher {
    use std::hash::BuildHasher;
    foldhash::fast::FixedState::default().build_hasher()
}

/// The eight hex digits naming a version of a file.
fn version_tag(revision: u128, size: u64) -> String {
    let mut hash = stable_hasher();
    revision.hash(&mut hash);
    size.hash(&mut hash);
    format!("{:08x}", hash.finish() as u32)
}

/// A cache entry's path: for the version (`revision`, `size`) of the file at
/// `path`, told apart from its other entries by `entry`, then `suffix`.
pub fn entry_path(path: &Path, revision: u128, size: u64, entry: u64, suffix: &str) -> PathBuf {
    let prefix = source_prefix(path);
    let version = version_tag(revision, size);
    ensure_shard(&prefix).join(format!("{prefix}_{version}_{entry:016x}_{suffix}"))
}

/// What tells a thumbnail's entries apart within one version of a file.
fn thumbnail_entry(path: &Path, target_edge: u32, made_by_ffmpeg: bool) -> u64 {
    let mut hasher = stable_hasher();
    crate::paths::canonical_string(path).hash(&mut hasher);
    if made_by_ffmpeg {
        super::video::backend_revision().hash(&mut hasher);
    } else {
        "system".hash(&mut hasher);
    }
    target_edge.hash(&mut hasher);
    hasher.finish()
}

/// Where the thumbnail of `path` at `target_edge` is cached.
///
/// The `.jpg` name is the default; images with transparency are stored next
/// to it as `.png` (see [`cached_variant`] and [`atomic_save_image`]). A
/// video's is the poster `FFmpeg` made, so its name depends on the `FFmpeg`
/// build too.
pub fn thumbnail_cache_path(
    path: &Path,
    target_edge: u32,
    source_revision: u128,
    source_size: u64,
) -> PathBuf {
    let video = super::kinds::media_kind(path) == Some(super::kinds::MediaKind::Video);
    let entry = if video {
        thumbnail_entry(path, target_edge, true)
    } else {
        let mut hasher = stable_hasher();
        crate::paths::canonical_string(path).hash(&mut hasher);
        target_edge.hash(&mut hasher);
        hasher.finish()
    };
    entry_path(
        path,
        source_revision,
        source_size,
        entry,
        &format!("{GENERATION}.jpg"),
    )
}

/// Where a video still that `FFmpeg` played no part in is cached (the
/// Windows Shell's poster, `AVFoundation`'s, and the still shells draw), so
/// installing or updating `FFmpeg` doesn't throw them away.
pub fn still_cache_path(
    path: &Path,
    target_edge: u32,
    source_revision: u128,
    source_size: u64,
) -> PathBuf {
    entry_path(
        path,
        source_revision,
        source_size,
        thumbnail_entry(path, target_edge, false),
        &format!("{GENERATION}.jpg"),
    )
}

/// The suffix overview bundles end their [`entry_path`] with.
pub fn overview_suffix() -> String {
    format!("{OVERVIEW_GENERATION}.bin")
}

/// Where a video poster at the user's chosen frame (`at_ms`) is cached: next
/// to the default poster, in the same eviction group.
pub fn chosen_poster_cache_path(
    path: &Path,
    target_edge: u32,
    source_revision: u128,
    source_size: u64,
    at_ms: u64,
) -> PathBuf {
    let default = thumbnail_cache_path(path, target_edge, source_revision, source_size);
    let stem = default
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    default.with_file_name(format!("{stem}_t{at_ms}.jpg"))
}

/// The cached thumbnail file for a path from [`thumbnail_cache_path`], in
/// whichever format it was saved.
pub fn cached_variant(path: &Path) -> Option<PathBuf> {
    [path.to_path_buf(), path.with_extension("png")]
        .into_iter()
        .find(|candidate| candidate.is_file())
}

pub fn thumbnail_cache_dir() -> PathBuf {
    static CACHE_DIR: LazyLock<PathBuf> = LazyLock::new(|| {
        #[cfg(not(any(test, feature = "test-support")))]
        let path = thumbnail_cache_base_dir().join("thumbnails");
        #[cfg(any(test, feature = "test-support"))]
        let path = std::env::temp_dir().join(format!("lwa_fm_assets_tests_{}", std::process::id()));
        let _ = fs::create_dir_all(&path);
        path
    });
    CACHE_DIR.clone()
}

#[cfg(not(any(test, feature = "test-support")))]
pub fn thumbnail_cache_base_dir() -> PathBuf {
    super::dirs().cache
}

/// Whether any pixel is not fully opaque (in-place without cloning buffers).
pub fn has_transparency(image: &image::DynamicImage) -> bool {
    match image {
        image::DynamicImage::ImageRgba8(buf) => buf.pixels().any(|pixel| pixel.0[3] < u8::MAX),
        image::DynamicImage::ImageLumaA8(buf) => buf.pixels().any(|pixel| pixel.0[1] < u8::MAX),
        image::DynamicImage::ImageRgba16(buf) => buf.pixels().any(|pixel| pixel.0[3] < u16::MAX),
        image::DynamicImage::ImageLumaA16(buf) => buf.pixels().any(|pixel| pixel.0[1] < u16::MAX),
        other => other.color().has_alpha() && other.to_rgba8().pixels().any(|p| p.0[3] < u8::MAX),
    }
}

/// Encodes a thumbnail for the cache: JPEG when fully opaque (small, fast),
/// PNG when it has transparency. Returns the bytes and the extension.
pub fn encode_thumbnail(image: &image::DynamicImage) -> Option<(Vec<u8>, &'static str)> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    let ext = if has_transparency(image) {
        image.write_to(&mut bytes, image::ImageFormat::Png).ok()?;
        "png"
    } else {
        image::DynamicImage::ImageRgb8(image.to_rgb8())
            .write_to(&mut bytes, image::ImageFormat::Jpeg)
            .ok()?;
        "jpg"
    };
    Some((bytes.into_inner(), ext))
}

/// Writes bytes from [`encode_thumbnail`] next to `cache_path` (which names
/// the `.jpg` variant), replacing the other variant if there was one.
pub fn atomic_write_thumbnail(cache_path: &Path, bytes: &[u8], ext: &str) {
    if let Some(target) = publish_thumbnail(cache_path, bytes, ext) {
        note_write(&target);
    }
}

/// [`atomic_write_thumbnail`] without [`note_write`] (see [`publish_bytes`]):
/// the file written, if it was.
pub fn publish_thumbnail(cache_path: &Path, bytes: &[u8], ext: &str) -> Option<PathBuf> {
    let target = cache_path.with_extension(ext);
    let tmp = atomic_temp_path(&target, ext);
    if fs::write(&tmp, bytes).is_ok() && fs::rename(&tmp, &target).is_ok() {
        let other = if ext == "png" { "jpg" } else { "png" };
        let _ = fs::remove_file(cache_path.with_extension(other));
        Some(target)
    } else {
        log::debug!("could not write thumbnail cache {}", target.display());
        let _ = fs::remove_file(&tmp);
        None
    }
}

/// Encodes and writes a thumbnail; see [`encode_thumbnail`].
#[cfg(any(test, feature = "test-support"))]
pub fn atomic_save_image(image: &image::DynamicImage, cache_path: &Path) {
    if let Some((bytes, ext)) = encode_thumbnail(image) {
        atomic_write_thumbnail(cache_path, &bytes, ext);
    }
}

pub fn atomic_temp_path(cache_path: &Path, extension: &str) -> PathBuf {
    static TEMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = TEMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    cache_path.with_extension(format!(
        "{extension}.{}.{}.tmp",
        std::process::id(),
        sequence
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_share_entries_and_sources_stay_distinct() {
        let directory =
            std::env::temp_dir().join(format!("lwa_cache_ownership_{}", std::process::id()));
        let inside = directory.join("nested/movie.mp4");
        let outside = directory.with_extension("other").join("movie.mp4");
        let first = thumbnail_cache_path(&inside, 160, 1, 10);
        assert_eq!(first, thumbnail_cache_path(&inside, 160, 1, 10));
        let second = thumbnail_cache_path(&outside, 160, 1, 10);
        assert_ne!(first, second);
        assert!(atomic_save_bytes(b"inside", &first));
        assert!(atomic_save_bytes(b"outside", &second));
        let _ = fs::remove_file(first);
        let _ = fs::remove_file(second);
    }

    /// A current entry's name: `source`, `version` and `entry` as numbers.
    fn entry_name(source: u64, version: u32, entry: u64, suffix: &str) -> String {
        format!("{source:016x}_{version:08x}_{entry:016x}_{suffix}")
    }

    fn set_recency(path: &Path, time: SystemTime) {
        recency().put(path.to_path_buf(), time);
    }

    #[test]
    fn maintenance_repeats_and_uses_read_recency() {
        let root = std::env::temp_dir().join(format!("lwa_fm_prune_{}", std::process::id()));
        fs::create_dir_all(&root).expect("prune fixture");
        let paths = [1, 2, 3].map(|source| root.join(entry_name(source, 1, 1, "v8.jpg")));
        for (index, path) in paths.iter().enumerate() {
            fs::write(path, [1; 4]).expect("cache fixture");
            set_recency(
                path,
                SystemTime::UNIX_EPOCH + Duration::from_secs(index as u64),
            );
        }
        read_bounded(&paths[0], 4).expect("read refreshes recency");
        let stale = root.join("stale.bin.tmp");
        let fresh = root.join("live.bin.tmp");
        fs::write(&stale, [0; 4]).expect("old temp");
        fs::OpenOptions::new()
            .write(true)
            .open(&stale)
            .expect("temp")
            .set_modified(SystemTime::UNIX_EPOCH)
            .expect("set old time");
        fs::write(&fresh, [0; 4]).expect("live temp");
        let legacy = [
            "old_anim_v4.gif",
            "0123456789abcdef_0123456789abcdef_v7.jpg",
            "0123456789abcdef_0123456789abcdef_v7_t4500.jpg",
        ]
        .map(|name| root.join(name));
        for path in &legacy {
            fs::write(path, [0; 4]).expect("legacy");
        }
        maintain(&root, 10, 8);
        assert!(paths[0].exists());
        assert!(!paths[1].exists());
        assert!(paths[2].exists());
        assert!(!stale.exists());
        assert!(
            legacy.iter().all(|path| !path.exists()),
            "older releases go"
        );
        assert!(fresh.exists());
        let added = root.join(entry_name(4, 1, 1, "v8.jpg"));
        fs::write(&added, [1; 4]).expect("new write");
        touch(&added);
        maintain(&root, 10, 8);
        assert!(!paths[2].exists());
        assert!(paths[0].exists());
        assert!(added.exists());
        fs::remove_dir_all(root).expect("clean fixture");
    }

    #[test]
    fn only_a_file_s_newest_version_and_what_is_in_use_are_kept() {
        let root = std::env::temp_dir().join(format!("lwa_fm_versions_{}", std::process::id()));
        fs::create_dir_all(&root).expect("fixture");
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let entry = |source, version, suffix: &str| {
            let path = root.join(entry_name(source, version, 7, suffix));
            fs::write(&path, [1; 4]).expect("entry");
            path
        };
        // Edited twice: only the newest version's entries stay.
        let first = entry(1, 1, "v8.jpg");
        let first_poster = entry(1, 1, "v8.poster");
        let second = entry(1, 2, "v8_t4500.jpg");
        let newest = entry(1, 3, "overview_v9.bin");
        set_recency(&first, long_ago);
        set_recency(&first_poster, long_ago);
        set_recency(&second, long_ago + Duration::from_secs(1));
        set_recency(&newest, long_ago + Duration::from_secs(2));
        // An older version drawn just now (a listing that lags) stays.
        let drawn = entry(2, 1, "v8.jpg");
        let edited = entry(2, 2, "v8.jpg");
        set_recency(&drawn, SystemTime::now() - Duration::from_secs(60));
        set_recency(&edited, SystemTime::now());
        maintain(&root, u64::MAX, u64::MAX);
        assert!(!first.exists() && !first_poster.exists() && !second.exists());
        assert!(newest.exists());
        assert!(drawn.exists() && edited.exists());

        // Over budget, what is in use is still kept.
        maintain(&root, 0, 0);
        assert!(!newest.exists(), "not used for long: evicted");
        assert!(drawn.exists() && edited.exists(), "in use: kept");
        fs::remove_dir_all(root).expect("clean fixture");
    }

    #[test]
    fn a_read_writes_nothing_and_maintenance_keeps_the_use() {
        let root = std::env::temp_dir().join(format!("lwa_fm_touch_{}", std::process::id()));
        fs::create_dir_all(&root).expect("fixture");
        let path = root.join(entry_name(9, 1, 1, "v8.jpg"));
        fs::write(&path, [1; 4]).expect("entry");
        let old = SystemTime::now() - Duration::from_hours(5);
        fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(old))
            .expect("age the entry");
        read_bounded(&path, 4).expect("a read");
        let modified = || {
            fs::metadata(&path)
                .and_then(|meta| meta.modified())
                .expect("time")
        };
        assert_eq!(modified(), old, "a read writes nothing");
        maintain(&root, u64::MAX, u64::MAX);
        assert!(
            modified() > old + Duration::from_hours(4),
            "the use is kept for the next session"
        );
        fs::remove_dir_all(root).expect("clean fixture");
    }

    #[test]
    fn current_names_are_told_from_older_ones() {
        let current = entry_name(1, 2, 3, "v8.jpg");
        assert_eq!(
            current_entry(&current),
            Some(("0000000000000001", "00000002"))
        );
        for suffix in [
            "v8.png",
            "v8.poster",
            "v8_t4500.jpg",
            "v8.shell.jpg",
            "v8_still_t10.jpg",
            "v8_playing.gif",
            "strip_v1_4x3n12d250.jpg",
            "overview_v9.bin",
        ] {
            assert!(
                current_entry(&entry_name(1, 2, 3, suffix)).is_some(),
                "{suffix}"
            );
        }
        for name in [
            "0123456789abcdef_0123456789abcdef_v7.jpg",
            &entry_name(1, 2, 3, "overview_v8.bin"),
            &entry_name(1, 2, 3, "v80.jpg"),
            "short.jpg",
            "",
        ] {
            assert_eq!(current_entry(name), None, "{name}");
        }
    }

    #[test]
    fn jpeg_cache_accepts_rgba_and_large_reads_are_rejected() {
        let root = std::env::temp_dir().join(format!("lwa_fm_jpeg_{}", std::process::id()));
        fs::create_dir_all(&root).expect("jpeg fixture");
        let path = root.join("rgba.jpg");
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([40, 80, 120, 255]),
        ));
        atomic_save_image(&image, &path);
        assert!(image::open(&path).is_ok());
        assert!(read_bounded(&path, 1).is_err());
        fs::remove_dir_all(root).expect("clean fixture");
    }
}

#[cfg(test)]
mod hash_tests {
    use super::stable_hasher;
    use std::hash::{Hash, Hasher};

    /// Cache file names and checksums are built from this hasher. If this
    /// value changes, every cached thumbnail is orphaned: bump the cache
    /// version in the file names instead of updating the expected value.
    #[test]
    fn stable_hasher_output_is_fixed() {
        let mut hasher = stable_hasher();
        "C:/photos/holiday.jpg".hash(&mut hasher);
        480_u32.hash(&mut hasher);
        let first = hasher.finish();
        let mut again = stable_hasher();
        "C:/photos/holiday.jpg".hash(&mut again);
        480_u32.hash(&mut again);
        assert_eq!(first, again.finish());
        assert_eq!(first, GOLDEN, "stable hasher output changed: {first:#x}");
    }

    const GOLDEN: u64 = 0x48e7_546a_8dc9_8b12;
}
