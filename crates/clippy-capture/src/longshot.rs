//! 以可重用的相邻帧事务与流式跟踪拼接长截图。
use crate::CaptureError;

mod canvas;
pub mod overlap;
mod registration;
pub mod session;
pub mod stream;
pub use session::{LongshotAppendOutcome, LongshotSession, LongshotSnapshot};
pub use stream::{LongshotStreamTracker, StreamEvent, TrackingState};

/// 资源边界只在此处定义；后续会话层必须复用而不是另设一组限制。
const MAX_FRAMES: usize = 64;
const MAX_WIDTH: u32 = 16_384;
const MAX_HEIGHT: u32 = 65_536;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;
const MAX_RAW_BYTES: u64 = 256 * 1024 * 1024;
const RGBA_BYTES_PER_PIXEL: u64 = 4;
const PREVIEW_MAX_WIDTH: u32 = 320;
const PREVIEW_MAX_HEIGHT: u32 = 360;
const PREVIEW_MAX_PNG_BYTES: usize = 1024 * 1024;

fn validate_preview_png_bytes(png: Vec<u8>) -> Result<Vec<u8>, CaptureError> {
    if png.is_empty() {
        return Err(CaptureError::Codec("长截图预览 PNG 为空".to_string()));
    }
    if png.len() > PREVIEW_MAX_PNG_BYTES {
        return Err(CaptureError::LongshotResourceLimit);
    }
    Ok(png)
}

fn scaled_height(height: u32, numerator: u32, denominator: u32) -> Result<u32, CaptureError> {
    let scaled = u64::from(height)
        .checked_mul(u64::from(numerator))
        .ok_or(CaptureError::LongshotResourceLimit)?
        / u64::from(denominator);
    u32::try_from(scaled.max(1)).map_err(|_| CaptureError::LongshotResourceLimit)
}

fn validate_dimensions(width: u32, height: u32) -> Result<(), CaptureError> {
    if width > MAX_WIDTH || height > MAX_HEIGHT {
        return Err(CaptureError::LongshotResourceLimit);
    }
    let pixels = checked_pixel_count(width, height)?;
    if pixels > MAX_PIXELS {
        return Err(CaptureError::LongshotResourceLimit);
    }
    let bytes = pixels
        .checked_mul(RGBA_BYTES_PER_PIXEL)
        .ok_or(CaptureError::LongshotResourceLimit)?;
    if bytes > MAX_RAW_BYTES || usize::try_from(bytes).is_err() {
        return Err(CaptureError::LongshotResourceLimit);
    }
    Ok(())
}

fn checked_pixel_count(width: u32, height: u32) -> Result<u64, CaptureError> {
    u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or(CaptureError::LongshotResourceLimit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn solid(width: u32, height: u32, pixel: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(pixel))
    }

    fn decode(png: &[u8]) -> RgbaImage {
        image::load_from_memory(png)
            .expect("预览 PNG 应可解码")
            .into_rgba8()
    }

    fn coordinate_image(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            Rgba([(x & 0xff) as u8, (y & 0xff) as u8, (y >> 8) as u8, 255])
        })
    }

    #[test]
    fn rejects_global_dimension_and_resource_limits() {
        for (width, height) in [
            (MAX_WIDTH + 1, 1),
            (1, MAX_HEIGHT + 1),
            (MAX_WIDTH, MAX_PIXELS as u32 / MAX_WIDTH + 1),
        ] {
            assert!(matches!(
                validate_dimensions(width, height),
                Err(CaptureError::LongshotResourceLimit)
            ));
        }
        assert!(matches!(
            checked_pixel_count(u32::MAX, u32::MAX),
            Ok(pixel_count) if pixel_count > MAX_PIXELS
        ));
    }

    #[test]
    fn session_preview_keeps_full_small_image_and_bounds_large_views() {
        let small = coordinate_image(32, 32);
        let session = LongshotSession::start(small.clone()).unwrap();
        let preview = decode(&session.preview_tail_png().unwrap());
        assert_eq!(preview.dimensions(), (32, 32));
        assert_eq!(preview.into_raw(), small.into_raw());

        let wide = coordinate_image(640, 200);
        let session = LongshotSession::start(wide).unwrap();
        let preview = session.preview_pixels().unwrap();
        assert_eq!(preview.dimensions(), (320, 100));

        let tall = coordinate_image(320, 1000);
        let session = LongshotSession::start(tall).unwrap();
        let vp = session.preview_viewport_pixels(160, 480).unwrap();
        assert_eq!(vp.dimensions(), (160, 480));
        let full_vp = session.preview_viewport_pixels(160, 600).unwrap();
        assert_eq!(full_vp.dimensions(), (160, 500));
        assert_eq!(solid(8, 24, [1, 2, 3, 255]).dimensions(), (8, 24));
    }

    #[test]
    fn preview_png_budget_rejects_empty_and_oversized_payloads() {
        assert!(matches!(
            validate_preview_png_bytes(Vec::new()),
            Err(CaptureError::Codec(message)) if message == "长截图预览 PNG 为空"
        ));
        assert!(matches!(
            validate_preview_png_bytes(vec![0; PREVIEW_MAX_PNG_BYTES + 1]),
            Err(CaptureError::LongshotResourceLimit)
        ));
        assert_eq!(
            validate_preview_png_bytes(vec![1; PREVIEW_MAX_PNG_BYTES])
                .expect("精确上限应被接受")
                .len(),
            PREVIEW_MAX_PNG_BYTES
        );
    }
}
