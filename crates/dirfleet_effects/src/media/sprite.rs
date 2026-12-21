//! Single-JPEG contact-strip sprite sheets for video timeline overviews.
//!
//! Packing up to 12 moments into one standard JPEG (`_strip_v1_{cols}x{rows}n{count}d{delay}.jpg`)
//! avoids GIF `NeuQuant` quantization, LZW encoding, multi-frame decoding, and per-frame GPU texture
//! uploads. Frontends decode the JPEG once and step UV / layer rects directly on the GPU.
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use dirfleet_core::app::SpriteSheet;
use image::RgbImage;
use lru::LruCache;

use super::process::{ErrorKind, MediaError};
use super::{DecodedAnimation, VIDEO_PREVIEW_FRAME_DELAY, VIDEO_PREVIEW_FRAMES, cache};

/// Small memory index mapping a video's sprite base prefix to the exact
/// cached filename (avoids scanning count variants on repeated hits).
static KNOWN_SPRITES: LazyLock<Mutex<LruCache<PathBuf, PathBuf>>> =
    LazyLock::new(|| Mutex::new(LruCache::new(NonZero::new(1024).expect("sprite index cap"))));

/// JPEG quality for sprite sheets: crisp thumbnails, compact disk footprint.
pub const SPRITE_JPEG_QUALITY: u8 = 85;

/// Default frame hold duration for video overviews in milliseconds.
pub const DEFAULT_DELAY_MS: u32 = VIDEO_PREVIEW_FRAME_DELAY.as_millis() as u32;

/// Full path for a sprite sheet sharing `base_path`'s stem and layout.
#[must_use]
pub fn path_for(base_path: &Path, spec: SpriteSheet) -> PathBuf {
    let stem = base_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    base_path.with_file_name(format!("{stem}_{}", spec.suffix()))
}

/// Remembers a newly written or discovered sprite sheet for `base_path`.
pub fn remember(base_path: &Path, file: &Path) {
    KNOWN_SPRITES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .put(base_path.to_path_buf(), file.to_path_buf());
}

/// Looks up an already-cached sprite sheet matching `base_path` and `delay_ms`.
///
/// Checks the in-memory index first, then the standard full 12-frame layout
/// (one syscall for the common case), then shorter frame counts.
#[must_use]
pub fn find_cached(base_path: &Path, delay_ms: u32) -> Option<PathBuf> {
    if let Some(known) = KNOWN_SPRITES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(base_path)
        .cloned()
        && known.is_file()
    {
        return Some(known);
    }
    for count in (1..=VIDEO_PREVIEW_FRAMES).rev() {
        let (cols, rows) = SpriteSheet::grid_for_count(count);
        let candidate = path_for(
            base_path,
            SpriteSheet {
                cols,
                rows,
                count,
                delay_ms,
            },
        );
        if candidate.is_file() {
            remember(base_path, &candidate);
            return Some(candidate);
        }
    }
    None
}

/// Packs `animation` frames into a single JPEG contact-strip sprite sheet and
/// writes it atomically next to `base_path`. Returns the final file path.
pub fn encode_and_save(
    animation: &DecodedAnimation,
    max_edge: u32,
    base_path: &Path,
) -> Result<PathBuf, MediaError> {
    let count = animation.frames.len().min(VIDEO_PREVIEW_FRAMES as usize);
    if count == 0 {
        return Err(MediaError::new(
            ErrorKind::InvalidMedia,
            "No frames for sprite sheet",
        ));
    }
    let delay_ms = animation
        .frame_delays
        .first()
        .and_then(|delay| u32::try_from(delay.as_millis()).ok())
        .filter(|ms| *ms > 0)
        .unwrap_or(DEFAULT_DELAY_MS);
    let (cols, rows) = SpriteSheet::grid_for_count(count as u32);
    let spec = SpriteSheet {
        cols,
        rows,
        count: count as u32,
        delay_ms,
    };

    let mut cell_w: u32 = 1;
    let mut cell_h: u32 = 1;
    for frame in animation.frames.iter().take(count) {
        let fw = u32::try_from(frame.width).unwrap_or(1).min(max_edge);
        let fh = u32::try_from(frame.height).unwrap_or(1).min(max_edge);
        cell_w = cell_w.max(fw);
        cell_h = cell_h.max(fh);
    }

    let sheet_w = cell_w
        .checked_mul(cols)
        .ok_or_else(|| MediaError::new(ErrorKind::Limit, "Sprite sheet width overflow"))?;
    let sheet_h = cell_h
        .checked_mul(rows)
        .ok_or_else(|| MediaError::new(ErrorKind::Limit, "Sprite sheet height overflow"))?;
    let mut sheet = RgbImage::new(sheet_w, sheet_h);

    for (index, frame) in animation.frames.iter().take(count).enumerate() {
        let fw = u32::try_from(frame.width)
            .map_err(|_| MediaError::new(ErrorKind::InvalidMedia, "Sprite frame too wide"))?;
        let fh = u32::try_from(frame.height)
            .map_err(|_| MediaError::new(ErrorKind::InvalidMedia, "Sprite frame too tall"))?;
        let col = (index as u32) % cols;
        let row = (index as u32) / cols;
        let dst_x = col * cell_w;
        let dst_y = row * cell_h;

        let rgba = image::RgbaImage::from_raw(fw, fh, frame.rgba.to_vec())
            .ok_or_else(|| MediaError::new(ErrorKind::InvalidMedia, "Invalid frame pixels"))?;
        let fitted = if fw > cell_w || fh > cell_h {
            image::DynamicImage::ImageRgba8(rgba)
                .thumbnail(cell_w, cell_h)
                .to_rgb8()
        } else {
            image::DynamicImage::ImageRgba8(rgba).to_rgb8()
        };
        let ox = dst_x + (cell_w.saturating_sub(fitted.width())) / 2;
        let oy = dst_y + (cell_h.saturating_sub(fitted.height())) / 2;
        let src_bytes = fitted.as_raw();
        let dst_bytes = sheet.as_flat_samples_mut().samples;
        for y in 0..fitted.height() {
            let src_start = (y as usize) * (fitted.width() as usize) * 3;
            let src_end = src_start + (fitted.width() as usize) * 3;
            let dst_start = (((oy + y) as usize) * (sheet_w as usize) + (ox as usize)) * 3;
            let dst_end = dst_start + (fitted.width() as usize) * 3;
            dst_bytes[dst_start..dst_end].copy_from_slice(&src_bytes[src_start..src_end]);
        }
    }

    let mut bytes = Vec::with_capacity((sheet_w as usize * sheet_h as usize) / 4);
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, SPRITE_JPEG_QUALITY)
        .encode_image(&sheet)
        .map_err(|err| MediaError::new(ErrorKind::InvalidMedia, err.to_string()))?;

    let target = path_for(base_path, spec);
    if !cache::atomic_save_bytes(&bytes, &target) {
        return Err(MediaError::new(
            ErrorKind::Unavailable,
            "Could not save sprite sheet preview",
        ));
    }
    remember(base_path, &target);
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::DecodedImage;
    use std::time::Duration;

    #[test]
    fn sprite_layout_round_trips_through_filename() {
        let spec = SpriteSheet {
            cols: 4,
            rows: 3,
            count: 12,
            delay_ms: 250,
        };
        let path = path_for(Path::new("/tmp/abc_123_def"), spec);
        assert_eq!(SpriteSheet::parse(&path.to_string_lossy()), Some(spec));
        assert_eq!(spec.uv_rect(0), (0.0, 0.0, 0.25, 1.0 / 3.0));
        assert_eq!(spec.uv_rect(5), (0.25, 1.0 / 3.0, 0.5, 2.0 / 3.0));
        assert_eq!(SpriteSheet::parse("/tmp/plain.jpg"), None);
        assert_eq!(SpriteSheet::parse("/tmp/anim_playing.gif"), None);
    }

    #[test]
    fn encodes_and_finds_sprite_sheet() {
        let dir = tempfile::tempdir().expect("temp dir");
        let base = dir
            .path()
            .join("0123456789abcdef_01234567_0123456789abcdef");
        let frames: Vec<_> = (0..4)
            .map(|i| DecodedImage {
                name: "f".into(),
                width: 40,
                height: 20,
                rgba: vec![(i * 60) as u8; 40 * 20 * 4].into(),
            })
            .collect();
        let animation = DecodedAnimation {
            frames,
            frame_delays: vec![Duration::from_millis(250); 4],
            source_timestamps: (0..4).map(|i| Duration::from_secs(i)).collect(),
        };
        let saved = encode_and_save(&animation, 160, &base).expect("sprite saved");
        assert!(saved.is_file());
        let decoded = image::open(&saved).expect("valid jpeg");
        assert_eq!((decoded.width(), decoded.height()), (80, 40));
        assert_eq!(find_cached(&base, 250), Some(saved));
    }
}
