//! Budgets and preparation for user-attached images (`attachments.py`, upstream 0.1.6).
//!
//! Input may be up to 20 MB and eight images per message; what the model or gateway receives is prepared down to
//! `OUTPUT_MAX` (4 MB, or a smaller `image_max_bytes`). A fitting image is never re-encoded.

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

/// `attachments.budget(cfg)`: a session may need a smaller copy for its model or gateway.
pub fn budget(cfg: &serde_json::Value) -> usize {
    match cfg.get("image_max_bytes") {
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
    let mut image = image::load_from_memory_with_format(
        data,
        if mime == "image/jpeg" {
            image::ImageFormat::Jpeg
        } else {
            image::ImageFormat::Png
        },
    )
    .map_err(|_| "could not read this image".to_string())?;
    if (image.width() as u64) * (image.height() as u64) > 40_000_000 {
        return Err("too many pixels · limit 40 MP".to_string());
    }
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
}
