//! Thumbnails from the system's own frameworks on macOS. `ImageIO` reads every
//! image format the system knows, HEIC included, at the size asked for (a
//! JPEG's embedded thumbnail or a subsampled decode where it can); and
//! `AVFoundation` decodes a video frame with the media engine, with no process
//! to start. `None` when they can't, so the portable path takes over.
// Calling the frameworks is unsafe by binding; nothing here holds raw
// pointers past the call.
#![allow(unsafe_code)]
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use dirfleet_core::app::SpriteSheet;
use objc2_av_foundation::{AVAssetImageGenerator, AVURLAsset};
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL, CGPoint, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGDataProvider,
    CGImage, CGImageAlphaInfo,
};
use objc2_core_media::CMTime;
use objc2_foundation::{NSString, NSURL};
use objc2_image_io::{
    CGImageDestination, CGImageSource, kCGImageDestinationLossyCompressionQuality,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceThumbnailMaxPixelSize,
};

/// Whether `ImageIO` makes this image's thumbnail best: it is the only
/// decoder for HEIC, HEIF and AVIF, and faster than the portable one for
/// JPEG (12 ms against 19 ms for a 12 MP photo) and TIFF. PNG decodes
/// faster in the portable decoder, which scales as it goes.
pub fn decodes_best(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["jpg", "jpeg", "heic", "heif", "avif", "tif", "tiff"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        })
}

/// An image's thumbnail, at most `edge` pixels on its longer side, written
/// to `file` (as PNG when it has transparency). The file actually written.
pub fn image_thumbnail(path: &Path, edge: u32, file: &Path) -> Option<std::path::PathBuf> {
    let url = CFURL::from_file_path(path)?;
    // SAFETY: the dictionaries hold CFString keys and CF values, as ImageIO
    // expects.
    unsafe {
        let source = CGImageSource::with_url(&url, None)?;
        let max = CFNumber::new_i64(i64::from(edge));
        let options = CFDictionary::<CFString, CFType>::from_slices(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
            ],
            &[
                CFBoolean::new(true).as_ref(),
                CFBoolean::new(true).as_ref(),
                max.as_ref(),
            ],
        );
        let image = source.thumbnail_at_index(0, Some(options.as_opaque()))?;
        write(&image, file)
    }
}

/// A video's frame at `at` (clamped into the video), at most `edge` pixels
/// on its longer side, written to `file`. `at` of `None` takes the poster
/// frame the portable path takes: 5% into the video.
pub fn video_poster(
    path: &Path,
    edge: u32,
    at: Option<Duration>,
    file: &Path,
) -> Option<std::path::PathBuf> {
    // SAFETY: plain AVFoundation calls on objects made here, used on this
    // thread only.
    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setAppliesPreferredTrackTransform(true);
        let edge = f64::from(edge);
        generator.setMaximumSize(CGSize {
            width: edge,
            height: edge,
        });
        #[allow(deprecated)]
        let duration = asset.duration().seconds();
        let seconds = match at {
            Some(at) => at.as_secs_f64(),
            None if duration.is_finite() && duration > 0.0 => duration * 0.05,
            None => 0.0,
        };
        let seconds = if duration.is_finite() && duration > 0.0 {
            seconds.min((duration - 0.001).max(0.0))
        } else {
            seconds
        };
        let time = CMTime::with_seconds(seconds, 600);
        if at.is_some() {
            // A chosen frame is the exact one the picker showed, not the
            // nearest keyframe AVFoundation would take by default.
            let exact = CMTime::with_seconds(0.0, 600);
            generator.setRequestedTimeToleranceBefore(exact);
            generator.setRequestedTimeToleranceAfter(exact);
        }
        #[allow(deprecated)]
        let image = generator
            .copyCGImageAtTime_actualTime_error(time, std::ptr::null_mut())
            .ok()?;
        write(&image, file)
    }
}

/// Extracts a video overview timeline in-process with a single
/// `AVAssetImageGenerator` (`VideoToolbox` hardware decode, zero subprocesses),
/// composites the frames into a single contact-strip JPEG using `CoreGraphics`,
/// and writes it atomically next to `base_path`.
pub fn video_overview_strip(
    path: &Path,
    edge: u32,
    base_path: &Path,
    cancel: &AtomicBool,
) -> Option<PathBuf> {
    if cancel.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: plain AVFoundation / CoreGraphics / ImageIO calls on objects
    // created locally and confined to this thread.
    unsafe {
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
        #[allow(deprecated)]
        let duration = asset.duration().seconds();
        if !duration.is_finite() || duration <= 0.0 {
            return None;
        }
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setAppliesPreferredTrackTransform(true);
        let max_edge = f64::from(edge);
        generator.setMaximumSize(CGSize {
            width: max_edge,
            height: max_edge,
        });
        let times = super::video::sample_times(duration);
        let count = times.len().max(1);
        // Keyframe-friendly tolerance lets VideoToolbox snap to nearby I-frames
        // instead of decoding entire GOPs for overview previews.
        let tol_seconds = (duration / (count as f64 * 2.0)).clamp(0.05, 2.0);
        let tolerance = CMTime::with_seconds(tol_seconds, 600);
        generator.setRequestedTimeToleranceBefore(tolerance);
        generator.setRequestedTimeToleranceAfter(tolerance);

        let mut frames: Vec<CFRetained<CGImage>> = Vec::with_capacity(count);
        let mut last_actual_ms: Option<i64> = None;
        for target in times {
            if cancel.load(Ordering::Acquire) {
                return None;
            }
            let requested = CMTime::with_seconds(target.as_secs_f64(), 600);
            let mut actual = CMTime::with_seconds(0.0, 600);
            #[allow(deprecated)]
            let Ok(image) =
                generator.copyCGImageAtTime_actualTime_error(requested, &raw mut actual)
            else {
                continue;
            };
            let actual_secs = actual.seconds();
            if actual_secs.is_finite() {
                let actual_ms = (actual_secs * 1000.0).round() as i64;
                if last_actual_ms.is_some_and(|prev| (actual_ms - prev).abs() < 20)
                    && !frames.is_empty()
                {
                    continue;
                }
                last_actual_ms = Some(actual_ms);
            }
            frames.push(image.into());
        }
        if frames.is_empty() {
            let zero = CMTime::with_seconds(0.0, 600);
            #[allow(deprecated)]
            let image = generator
                .copyCGImageAtTime_actualTime_error(zero, std::ptr::null_mut())
                .ok()?;
            frames.push(image.into());
        }
        let strip = composite_sprite_cgimage(&frames, edge)?;
        let spec = SpriteSheet {
            cols: SpriteSheet::grid_for_count(frames.len() as u32).0,
            rows: SpriteSheet::grid_for_count(frames.len() as u32).1,
            count: frames.len() as u32,
            delay_ms: super::sprite::DEFAULT_DELAY_MS,
        };
        let target = super::sprite::path_for(base_path, spec);
        let written = write_jpeg(&strip, &target)?;
        super::sprite::remember(base_path, &written);
        Some(written)
    }
}

/// Composites `frames` into a top-left row-major `CoreGraphics` sprite sheet.
unsafe fn composite_sprite_cgimage(
    frames: &[CFRetained<CGImage>],
    edge: u32,
) -> Option<CFRetained<CGImage>> {
    let frame_count = frames.len() as u32;
    let (cols, rows) = SpriteSheet::grid_for_count(frame_count);
    let mut cell_w: usize = 1;
    let mut cell_h: usize = 1;
    for frame in frames {
        cell_w = cell_w.max(CGImage::width(Some(frame)).min(edge as usize));
        cell_h = cell_h.max(CGImage::height(Some(frame)).min(edge as usize));
    }
    let sheet_w = cell_w.checked_mul(cols as usize)?;
    let sheet_h = cell_h.checked_mul(rows as usize)?;
    let color_space = CGColorSpace::new_device_rgb()?;
    let bitmap_info = CGImageAlphaInfo::NoneSkipLast.0;
    let context = unsafe {
        CGBitmapContextCreate(
            std::ptr::null_mut(),
            sheet_w,
            sheet_h,
            8,
            sheet_w.checked_mul(4)?,
            Some(&color_space),
            bitmap_info,
        )?
    };
    for (index, frame) in frames.iter().enumerate() {
        let col = index % cols as usize;
        let row = index / cols as usize;
        let cell_x = (col * cell_w) as f64;
        let cell_y = ((rows as usize - 1 - row) * cell_h) as f64;
        let fw = CGImage::width(Some(frame)) as f64;
        let fh = CGImage::height(Some(frame)) as f64;
        if fw <= 0.0 || fh <= 0.0 {
            continue;
        }
        let scale = (cell_w as f64 / fw).min(cell_h as f64 / fh).min(1.0);
        let draw_w = fw * scale;
        let draw_h = fh * scale;
        let rect = CGRect {
            origin: CGPoint {
                x: cell_x + (cell_w as f64 - draw_w) / 2.0,
                y: cell_y + (cell_h as f64 - draw_h) / 2.0,
            },
            size: CGSize {
                width: draw_w,
                height: draw_h,
            },
        };
        CGContext::draw_image(Some(&context), rect, Some(frame));
    }
    CGBitmapContextCreateImage(Some(&context))
}

/// Checks whether a small 32-bpp `CGImage` with an alpha channel is actually
/// fully opaque (macOS screenshots are RGBA with all alpha = 255).
unsafe fn cgimage_is_opaque(image: &CGImage, alpha: CGImageAlphaInfo) -> bool {
    let alpha_offset = match alpha {
        CGImageAlphaInfo::PremultipliedFirst | CGImageAlphaInfo::First => 0,
        CGImageAlphaInfo::PremultipliedLast | CGImageAlphaInfo::Last => 3,
        _ => return false,
    };
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    if width == 0
        || height == 0
        || width.saturating_mul(height) > 480 * 480
        || CGImage::bits_per_pixel(Some(image)) != 32
        || CGImage::bits_per_component(Some(image)) != 8
    {
        return false;
    }
    let bpr = CGImage::bytes_per_row(Some(image));
    let Some(provider) = CGImage::data_provider(Some(image)) else {
        return false;
    };
    let Some(data) = CGDataProvider::data(Some(&provider)) else {
        return false;
    };
    // SAFETY: `data` is an immutable snapshot retained for this call.
    let bytes = unsafe { data.as_bytes_unchecked() };
    let needed_row = width * 4;
    if bpr < needed_row || bytes.len() < bpr * (height - 1) + needed_row {
        return false;
    }
    for y in 0..height {
        let row = &bytes[y * bpr..y * bpr + needed_row];
        for px in row.as_chunks::<4>().0 {
            if px[alpha_offset] < u8::MAX {
                return false;
            }
        }
    }
    true
}

/// Saves `image` directly as JPEG q85 to `target` atomically.
fn write_jpeg(image: &CGImage, target: &Path) -> Option<PathBuf> {
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let partial = super::cache::atomic_temp_path(target, "jpg");
    let url = CFURL::from_file_path(&partial)?;
    let written = unsafe {
        let destination =
            CGImageDestination::with_url(&url, &CFString::from_static_str("public.jpeg"), 1, None)?;
        let quality = CFNumber::new_f64(0.85);
        let properties: CFRetained<CFDictionary<CFString, CFType>> = CFDictionary::from_slices(
            &[kCGImageDestinationLossyCompressionQuality],
            &[quality.as_ref()],
        );
        destination.add_image(image, Some(properties.as_opaque()));
        destination.finalize()
    };
    if !written || std::fs::rename(&partial, target).is_err() {
        let _ = std::fs::remove_file(&partial);
        return None;
    }
    super::cache::note_write(target);
    Some(target.to_path_buf())
}

/// Saves `image` as JPEG beside `file`'s name, or as PNG when it has
/// transparency, the way the cache keeps thumbnails.
fn write(image: &CGImage, file: &Path) -> Option<std::path::PathBuf> {
    let alpha = CGImage::alpha_info(Some(image));
    let opaque = matches!(
        alpha,
        CGImageAlphaInfo::None | CGImageAlphaInfo::NoneSkipFirst | CGImageAlphaInfo::NoneSkipLast
    ) || unsafe { cgimage_is_opaque(image, alpha) };
    let (extension, other, kind) = if opaque {
        ("jpg", "png", "public.jpeg")
    } else {
        ("png", "jpg", "public.png")
    };
    let target = file.with_extension(extension);
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Written beside it and renamed, so a reader never sees half a file. The
    // name is this write's own (two workers may make the same thumbnail at
    // once) and ends `.tmp`, so maintenance sweeps one left behind.
    let partial = super::cache::atomic_temp_path(&target, extension);
    let url = CFURL::from_file_path(&partial)?;
    let written = unsafe {
        let destination =
            CGImageDestination::with_url(&url, &CFString::from_static_str(kind), 1, None)?;
        let quality = CFNumber::new_f64(0.85);
        let properties: CFRetained<CFDictionary<CFString, CFType>> = CFDictionary::from_slices(
            &[kCGImageDestinationLossyCompressionQuality],
            &[quality.as_ref()],
        );
        destination.add_image(image, Some(properties.as_opaque()));
        destination.finalize()
    };
    if !written || std::fs::rename(&partial, &target).is_err() {
        let _ = std::fs::remove_file(&partial);
        return None;
    }
    // The other format would be found first by a later lookup.
    let _ = std::fs::remove_file(file.with_extension(other));
    super::cache::note_write(&target);
    Some(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_thumbnail_is_scaled_and_keeps_transparency() {
        let dir = tempfile::tempdir().expect("temp dir");
        let source = dir.path().join("big.png");
        let mut image = image::RgbaImage::from_pixel(1200, 600, image::Rgba([10, 20, 30, 255]));
        image.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        image.save(&source).expect("save");
        let written =
            image_thumbnail(&source, 256, &dir.path().join("thumb.jpg")).expect("thumbnail");
        assert_eq!(
            written.extension().and_then(|e| e.to_str()),
            Some("png"),
            "transparent, so PNG"
        );
        let thumb = image::open(&written).expect("readable");
        assert_eq!((thumb.width(), thumb.height()), (256, 128));

        let opaque = dir.path().join("opaque.jpg");
        image::RgbImage::from_pixel(800, 800, image::Rgb([200, 10, 10]))
            .save(&opaque)
            .expect("save");
        let written = image_thumbnail(&opaque, 100, &dir.path().join("o.jpg")).expect("thumbnail");
        assert_eq!(written.extension().and_then(|e| e.to_str()), Some("jpg"));
        assert!(
            image_thumbnail(
                &dir.path().join("missing.png"),
                100,
                &dir.path().join("m.jpg")
            )
            .is_none()
        );
    }

    /// Times both paths on the Desktop-shaped fixture
    /// (`scripts/desktop_like_fixture.sh`): `cargo test -p dirfleet_effects
    /// --release native_vs_portable -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the performance fixture"]
    fn native_vs_portable() {
        let fixture = std::env::temp_dir().join("dirfleet_perf_desktop/.originals");
        let out = tempfile::tempdir().expect("temp dir");
        for name in [
            "shot0.png",
            "shot1.png",
            "shot3.png",
            "photo.jpg",
            "photo.heic",
        ]
        .repeat(2)
        {
            let path = fixture.join(name);
            let start = std::time::Instant::now();
            let native =
                image_thumbnail(&path, 256, &out.path().join(format!("{name}.native.jpg")));
            let native_time = start.elapsed();
            let start = std::time::Instant::now();
            let portable = crate::media::decode::thumbnail_from_source(&path, 256).ok();
            println!(
                "{name}: ImageIO {native_time:?} ({}), image crate {:?} ({})",
                native.is_some(),
                start.elapsed(),
                portable.is_some()
            );
        }
        for name in ["rec_h264.mov", "rec_hevc.mov", "rec.mp4"].repeat(2) {
            let start = std::time::Instant::now();
            let poster = video_poster(
                &fixture.join(name),
                256,
                None,
                &out.path().join(format!("{name}.jpg")),
            );
            println!(
                "{name}: AVFoundation {:?} ({})",
                start.elapsed(),
                poster.is_some()
            );
        }
    }

    /// Compares our new single-asset AVFoundation sprite-sheet generator against
    /// FFmpeg `VideoTask` (+ sprite sheet and + GIF encode) on synthetic H.264
    /// sources with 2s and 10s GOPs.
    #[test]
    #[ignore = "runs ffmpeg to generate synthetic video fixtures"]
    fn benchmark_avfoundation_sprite_vs_ffmpeg() {
        use std::process::Command;
        use std::time::Instant;
        let dir = tempfile::tempdir().expect("temp dir");
        for (label, secs, gop) in [("60s_gop2s", 60, 60), ("60s_gop10s", 60, 300)] {
            let src = dir.path().join(format!("{label}.mp4"));
            let status = Command::new("/opt/homebrew/bin/ffmpeg")
                .args([
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("testsrc=duration={secs}:size=1280x720:rate=30"),
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-g",
                    &gop.to_string(),
                    "-pix_fmt",
                    "yuv420p",
                ])
                .arg(&src)
                .output()
                .expect("generate fixture");
            assert!(status.status.success(), "ffmpeg fixture failed");
            let meta = std::fs::metadata(&src).expect("meta");
            let rev = meta
                .modified()
                .expect("mtime")
                .duration_since(std::time::UNIX_EPOCH)
                .expect("epoch")
                .as_nanos();
            let cancel = AtomicBool::new(false);
            let source = crate::media::video::SourceKey::new(&src, rev, meta.len());
            let spec = crate::media::video::PreviewSpec::new(240);

            // 1. AVFoundation single-asset hardware decode -> CoreGraphics sprite JPEG
            let av_base = dir.path().join(format!("{label}_av"));
            let t0 = Instant::now();
            let av_file = video_overview_strip(&src, 240, &av_base, &cancel).expect("av strip");
            let av_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let av_bytes = std::fs::metadata(&av_file).expect("av bytes").len();

            // 2. FFmpeg sparse fast-keyframe -> sprite JPEG
            let ff_base = dir.path().join(format!("{label}_ff"));
            let t1 = Instant::now();
            let mut task = crate::media::video::VideoTask::new(
                source.clone(),
                spec,
                crate::media::AnimatedSourceKind::Video,
            );
            let anim = loop {
                match task.step(&cancel).expect("ff step") {
                    crate::media::video::PreviewStep::Complete(a) => break a,
                    crate::media::video::PreviewStep::Continue(_) => {}
                }
            };
            let ff_decode_ms = t1.elapsed().as_secs_f64() * 1000.0;
            let t_sp = Instant::now();
            let ff_strip =
                crate::media::sprite::encode_and_save(&anim, 240, &ff_base).expect("ff strip");
            let ff_sprite_enc_ms = t_sp.elapsed().as_secs_f64() * 1000.0;
            let ff_strip_bytes = std::fs::metadata(&ff_strip).expect("ff strip bytes").len();

            // 3. Legacy GIF encode cost alone (on the same decoded frames)
            let t_gif = Instant::now();
            let gif_bytes = crate::media::encode_animation_gif(&anim).expect("gif");
            let gif_enc_ms = t_gif.elapsed().as_secs_f64() * 1000.0;

            println!(
                "BENCH {label}: AVFoundation_strip={av_ms:.1}ms ({av_bytes}B) | \
                 FFmpeg_decode={ff_decode_ms:.1}ms + sprite_enc={ff_sprite_enc_ms:.1}ms ({ff_strip_bytes}B) | \
                 GIF_enc_only={gif_enc_ms:.1}ms ({}B) | frames={}",
                gif_bytes.len(),
                anim.frames.len()
            );
        }
    }
}
