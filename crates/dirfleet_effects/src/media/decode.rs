//! Decoding still images into thumbnails.
//!
//! A fast DCT-scaled path for JPEG, the generic `image` decoder for
//! everything else, and cached thumbnails.
//! EXIF orientation is applied on both paths, so phone photos stand upright.

use super::DecodedImage;
use super::cache;
use super::process::{ErrorKind, MediaError};
use super::video;
use image::ImageDecoder;
use image::metadata::Orientation;
use std::path::Path;

/// Largest decoded source image (bytes of RGBA) we are willing to allocate.
const MAX_SOURCE_ALLOC: u64 = 128 * 1024 * 1024;
/// Largest set of coefficients a progressive JPEG may keep while it decodes
/// (two bytes a sample, the whole picture, until its last scan).
const MAX_PROGRESSIVE_COEFFICIENTS: u64 = 512 * 1024 * 1024;
/// Largest cached thumbnail file we read back, and its decoded size limit.
const MAX_CACHED_BYTES: usize = 16 * 1024 * 1024;

fn invalid(error: &impl std::fmt::Display) -> MediaError {
    MediaError::new(ErrorKind::InvalidMedia, error.to_string())
}

/// Decodes `path` and scales it to fit `edge`, upright.
pub fn thumbnail_from_source(path: &Path, edge: u32) -> Result<image::DynamicImage, MediaError> {
    if let Some(image) = decode_jpeg_scaled(path, edge) {
        return Ok(image.thumbnail(edge, edge));
    }
    let mut reader = image::ImageReader::open(path).map_err(|err| invalid(&err))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_SOURCE_ALLOC);
    reader.limits(limits);
    let mut decoder = reader
        .with_guessed_format()
        .map_err(|err| invalid(&err))?
        .into_decoder()
        .map_err(|err| invalid(&err))?;
    // The decoder's own limit only checks dimensions: the whole picture is
    // allocated at once, so its size is checked here.
    if decoder.total_bytes() > MAX_SOURCE_ALLOC {
        return Err(MediaError::new(
            ErrorKind::Limit,
            "The image is too large to decode",
        ));
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder)
        .map_err(|err| invalid(&err))?
        .thumbnail(edge, edge);
    image.apply_orientation(orientation);
    Ok(image)
}

/// Decode a JPEG with DCT-domain downscaling (1/2, 1/4 or 1/8).
///
/// It decodes to the smallest size still covering `edge`, which skips most of the IDCT work for
/// camera photos. `None` for non-JPEG input or unusual pixel formats, which
/// fall back to the generic decoder.
pub fn decode_jpeg_scaled(path: &Path, edge: u32) -> Option<image::DynamicImage> {
    let is_jpeg = path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .is_some_and(|ext| {
            ["jpg", "jpeg", "jpe", "jfif"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        });
    if !is_jpeg {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut decoder = jpeg_decoder::Decoder::new(std::io::BufReader::new(file));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let samples = u64::from(info.width) * u64::from(info.height);
    match info.coding_process {
        // Kept whole until the last scan, whatever size comes out.
        jpeg_decoder::CodingProcess::DctProgressive
            if samples * 3 * 2 > MAX_PROGRESSIVE_COEFFICIENTS =>
        {
            return None;
        }
        // Not scaled while decoding.
        jpeg_decoder::CodingProcess::Lossless if samples * 4 > MAX_SOURCE_ALLOC => return None,
        _ => {}
    }
    let edge = u16::try_from(edge).unwrap_or(u16::MAX);
    let (width, height) = decoder.scale(edge, edge).ok()?;
    // The pixels are decoded at the scaled size: a camera's 60 MP photo
    // needs a sixty-fourth of what it would at full size.
    if u64::from(width) * u64::from(height) * 4 > MAX_SOURCE_ALLOC {
        return None;
    }
    let pixels = decoder.decode().ok()?;
    let orientation = decoder
        .exif_data()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let (width, height) = (u32::from(width), u32::from(height));
    let mut image = match decoder.info()?.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => {
            image::RgbImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageRgb8)
        }
        jpeg_decoder::PixelFormat::L8 => {
            image::GrayImage::from_raw(width, height, pixels).map(image::DynamicImage::ImageLuma8)
        }
        _ => None,
    }?;
    image.apply_orientation(orientation);
    Some(image)
}

/// Reads a thumbnail we cached earlier.
pub fn cached_thumbnail(path: &Path, name: String) -> Option<DecodedImage> {
    let bytes = cache::read_bounded(path, MAX_CACHED_BYTES).ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_CACHED_BYTES as u64);
    limits.max_image_width = Some(video::MAX_EDGE);
    limits.max_image_height = Some(video::MAX_EDGE);
    reader.limits(limits);
    Some(decoded_from_dynamic(&reader.decode().ok()?, name))
}

/// Converts to 8-bit RGBA; 16-bit and float sources are rounded to 8 bits.
pub fn decoded_from_dynamic(image: &image::DynamicImage, name: String) -> DecodedImage {
    let rgba = image.to_rgba8();
    let width = rgba.width() as usize;
    let height = rgba.height() as usize;
    DecodedImage {
        name,
        width,
        height,
        rgba: rgba.into_raw().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::thumbnail_from_source;

    /// A 2×1 JPEG whose EXIF says "rotate 90°", written by the test.
    fn rotated_jpeg(path: &std::path::Path) {
        let mut bytes = Vec::new();
        let image = image::RgbImage::from_pixel(40, 20, image::Rgb([200, 30, 30]));
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image)
            .expect("encode");
        // APP1 Exif segment, little endian, one IFD entry: Orientation = 6.
        let tiff: Vec<u8> = [
            &b"II*\0"[..],
            &8u32.to_le_bytes(),
            &1u16.to_le_bytes(),
            &0x0112u16.to_le_bytes(),
            &3u16.to_le_bytes(),
            &1u32.to_le_bytes(),
            &6u16.to_le_bytes(),
            &[0, 0],
            &0u32.to_le_bytes(),
        ]
        .concat();
        let payload = [&b"Exif\0\0"[..], &tiff].concat();
        let length = u16::try_from(payload.len() + 2).expect("segment length");
        let mut out = bytes[..2].to_vec();
        out.extend_from_slice(&[0xFF, 0xE1]);
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(&payload);
        out.extend_from_slice(&bytes[2..]);
        std::fs::write(path, out).expect("write");
    }

    /// A plain (baseline) JPEG of `width` × `height`, written by the test.
    fn plain_jpeg(path: &std::path::Path, width: u32, height: u32) {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([20, 120, 220]));
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 10)
            .encode_image(&image)
            .expect("encode");
        std::fs::write(path, bytes).expect("write");
    }

    #[test]
    fn a_photo_too_large_to_decode_whole_is_decoded_scaled() {
        let dir = tempfile::tempdir().expect("temp dir");
        // 40 MP: 160 MB of pixels at full size, past the limit, but a
        // fraction of that scaled while decoding.
        let path = dir.path().join("large.jpg");
        plain_jpeg(&path, 8000, 5000);
        let image = thumbnail_from_source(&path, 160).expect("a thumbnail");
        assert_eq!((image.width(), image.height()), (160, 100));
        // The same picture in a format decoded whole is refused, not
        // allocated.
        let png = dir.path().join("large.png");
        image::RgbaImage::new(8000, 5000)
            .save(&png)
            .expect("write png");
        assert_eq!(
            thumbnail_from_source(&png, 160)
                .map(|_| ())
                .expect_err("too large")
                .kind,
            super::ErrorKind::Limit
        );
        let jfif = dir.path().join("small.jfif");
        plain_jpeg(&jfif, 64, 32);
        assert!(
            super::decode_jpeg_scaled(&jfif, 32).is_some(),
            "a .jfif is a JPEG"
        );
    }

    #[test]
    fn exif_orientation_is_applied_on_the_jpeg_path() {
        let dir = std::env::temp_dir().join(format!("lwa_fm_exif_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("rotated.jpg");
        rotated_jpeg(&path);
        let image = thumbnail_from_source(&path, 64).expect("decode");
        // 40×20 landscape pixels displayed upright are 20×40 portrait.
        assert!(
            image.height() > image.width(),
            "{}x{}",
            image.width(),
            image.height()
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
