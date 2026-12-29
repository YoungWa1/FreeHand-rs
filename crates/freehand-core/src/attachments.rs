//! Budgets and preparation for user-attached images (`attachments.py`, upstream 0.1.6).
//!
//! Input may be up to 20 MB and eight images per message; what the model or gateway receives is prepared down to
//! `OUTPUT_MAX` (4 MB, or a smaller `image_max_bytes`). A fitting image is never re-encoded.

use crate::keys as k;

use std::io::Cursor;
use std::path::Path;

/// Largest accepted input image file.
pub const INPUT_MAX: usize = 20_000_000;
/// Largest number of images one message may carry.
pub const IMAGES_MAX: usize = 8;
/// Largest prepared image sent to a model or gateway.
pub const OUTPUT_MAX: usize = 4_000_000;
/// Smallest meaningful `image_max_bytes` budget.
pub const OUTPUT_MIN: usize = 1024;

/// Largest pixel count (width × height) accepted for an image that has to be re-encoded.
const PIXELS_MAX: u64 = 40_000_000;
/// Per-axis decoder ceiling; any image within [`PIXELS_MAX`] already satisfies it.
const SIDE_MAX: u32 = 40_000_000;
/// Decoder allocation ceiling, matching `image` 0.25's default `max_alloc` (512 MiB). The worst legal
/// decode is a 40 MP RGBA16 PNG at 320 MB, so this admits every image the pixel budget allows.
const DECODE_ALLOC_MAX: u64 = 512 * 1024 * 1024;

/// `attachments.budget(cfg)`: a session may need a smaller copy for its model or gateway.
pub fn budget(cfg: &serde_json::Value) -> usize {
    match cfg.get(k::IMAGE_MAX_BYTES) {
        Some(serde_json::Value::Number(number)) => number
            .as_u64()
            .map(|value| value as usize)
            .filter(|value| *value > 0)
            .map(|value| value.min(OUTPUT_MAX))
            .unwrap_or(OUTPUT_MAX),
        _ => OUTPUT_MAX,
    }
}

/// Read at most `INPUT_MAX + 1` bytes so an oversized file is detected without loading it whole.
pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read as _;
    let mut data = Vec::new();
    std::fs::File::open(path)?
        .take(INPUT_MAX as u64 + 1)
        .read_to_end(&mut data)?;
    Ok(data)
}

/// Prepare one attachment for sending. A fitting image is returned untouched; PNG/JPEG over the limit are resized
/// locally (the Rust port has no Pillow; oversized GIF/WebP report the same "use a smaller image or attach it in
/// the browser" error as upstream without a decoder).
pub fn prepare(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if data.len() > INPUT_MAX {
        return Err("too large · limit 20 MB".to_string());
    }
    let mime = crate::imagefiles::image_mime(data);
    if mime.is_empty() {
        return Err("not a valid image".to_string());
    }
    if data.len() <= limit {
        return Ok(data.to_vec());
    }
    if limit < OUTPUT_MIN {
        return Err("too large".to_string());
    }
    if mime != "image/png" && mime != "image/jpeg" {
        return Err("use a smaller image or attach it in the browser".to_string());
    }
    // The MIME sniff above already chose PNG or JPEG, so keep the format explicit instead of guessing again.
    let format = if mime == "image/jpeg" {
        image::ImageFormat::Jpeg
    } else {
        image::ImageFormat::Png
    };
    // Parse only the header first: a huge declared size must be rejected before any pixel buffer is allocated.
    let (width, height) = image::ImageReader::with_format(Cursor::new(data), format)
        .into_dimensions()
        .map_err(|_| "could not read this image".to_string())?;
    if u64::from(width) * u64::from(height) > PIXELS_MAX {
        return Err("too many pixels · limit 40 MP".to_string());
    }
    // `Limits` is non-exhaustive, so start from the default and make every relevant knob explicit.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(SIDE_MAX);
    limits.max_image_height = Some(SIDE_MAX);
    limits.max_alloc = Some(DECODE_ALLOC_MAX);
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits);
    let mut image = reader.decode().map_err(|_| "could not read this image".to_string())?;
    let jpeg = mime == "image/jpeg";
    if image.width() > 4096 || image.height() > 4096 {
        image = image.thumbnail(4096, 4096);
    }
    let mut current = if jpeg {
        image::DynamicImage::ImageRgb8(image.to_rgb8())
    } else {
        image::DynamicImage::ImageRgba8(image.to_rgba8())
    };
    for _ in 0..8 {
        let mut out = Cursor::new(Vec::new());
        if jpeg {
            let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
            encoder
                .encode_image(&current)
                .map_err(|_| "could not read this image".to_string())?;
        } else {
            current
                .write_to(&mut out, image::ImageFormat::Png)
                .map_err(|_| "could not read this image".to_string())?;
        }
        let bytes = out.into_inner();
        if bytes.len() <= limit {
            return Ok(bytes);
        }
        let scale = (0.9f64).min((limit as f64 / bytes.len() as f64).sqrt() * 0.96) as f32;
        let width = ((current.width() as f32 * scale).round() as u32).max(1);
        let height = ((current.height() as f32 * scale).round() as u32).max(1);
        if width == current.width() && height == current.height() {
            break;
        }
        current = current.resize(width, height, image::imageops::FilterType::Lanczos3);
    }
    Err("too large after resizing".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Standard PNG CRC-32 over chunk type and payload.
    fn png_crc(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in bytes {
            crc ^= byte as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn png_chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut chunk = Vec::with_capacity(payload.len() + 12);
        chunk.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        chunk.extend_from_slice(kind);
        chunk.extend_from_slice(payload);
        chunk.extend_from_slice(&png_crc(&chunk[4..]).to_be_bytes());
        chunk
    }

    /// A tiny PNG whose IHDR declares `width × height`: the header and ancillary chunk are valid, so
    /// `into_dimensions` succeeds, but the one-byte IDAT cannot possibly decode those pixels.
    fn png_with_declared_size(width: u32, height: u32) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 0, 0, 0, 0]); // 8-bit grayscale, deflate, adaptive filtering, no interlace
        data.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
        // Pad past `OUTPUT_MIN` so `prepare` cannot take the "fits untouched" early return.
        let mut text = b"Comment\0".to_vec();
        text.resize(1500, b'A');
        data.extend_from_slice(&png_chunk(b"tEXt", &text));
        data.extend_from_slice(&png_chunk(b"IDAT", &[0]));
        data.extend_from_slice(&png_chunk(b"IEND", &[]));
        data
    }

    #[test]
    fn budget_clamps_to_the_output_maximum() {
        assert_eq!(budget(&serde_json::json!({})), OUTPUT_MAX);
        assert_eq!(budget(&serde_json::json!({"image_max_bytes": 1000})), 1000);
        assert_eq!(budget(&serde_json::json!({"image_max_bytes": 10_000})), 10_000);
        assert_eq!(budget(&serde_json::json!({"image_max_bytes": 9_000_000})), OUTPUT_MAX);
        assert_eq!(budget(&serde_json::json!({"image_max_bytes": true})), OUTPUT_MAX);
    }

    #[test]
    fn a_fitting_image_is_never_reencoded() {
        let data = b"\x89PNG\r\n\x1a\nsmall";
        assert_eq!(prepare(data, 4000).unwrap(), data.to_vec());
        assert!(prepare(b"not-an-image", 4000).is_err());
    }

    #[test]
    fn oversized_header_is_rejected_before_any_pixels_are_decoded() {
        // 65536 × 65536 = 2^32 pixels: > 40 MP only when multiplied in 64-bit, and a full decode would
        // need a 4 GiB buffer that the 512 MiB decoder budget would refuse before allocating anything.
        let data = png_with_declared_size(65_536, 65_536);
        assert!(
            data.len() > OUTPUT_MIN,
            "sample must pass the smallest accepted budget gate"
        );
        assert_eq!(
            image::ImageReader::with_format(Cursor::new(data.as_slice()), image::ImageFormat::Png)
                .into_dimensions()
                .unwrap(),
            (65_536, 65_536),
            "the sample must be readable from its header"
        );
        assert_eq!(prepare(&data, OUTPUT_MIN).unwrap_err(), "too many pixels · limit 40 MP");
        // The pre-existing budget gate still wins over header parsing when the limit is too small.
        assert_eq!(prepare(&data, OUTPUT_MIN - 1).unwrap_err(), "too large");
    }

    #[test]
    fn a_valid_png_over_budget_is_reencoded_within_the_limit() {
        // 32 × 32 pseudo-random RGBA pixels: large enough to exceed a 2 KiB budget and force a resize.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let pixels = image::RgbaImage::from_fn(32, 32, |_, _| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            image::Rgba([
                state as u8,
                (state >> 8) as u8,
                (state >> 16) as u8,
                (state >> 24) as u8,
            ])
        });
        let mut encoded = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let original = encoded.into_inner();
        let limit = 2048;
        assert!(
            original.len() > limit,
            "sample must exceed the limit to exercise decoding"
        );
        let prepared = prepare(&original, limit).expect("a valid small image should be re-encoded");
        assert!(prepared.len() <= limit);
        assert_ne!(prepared, original);
        assert!(prepared.starts_with(b"\x89PNG\r\n\x1a\n"));
        let (width, height) =
            image::ImageReader::with_format(Cursor::new(prepared.as_slice()), image::ImageFormat::Png)
                .into_dimensions()
                .unwrap();
        assert!((1..=32).contains(&width) && (1..=32).contains(&height));
    }
}
