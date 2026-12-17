//! Pure cross-platform pixel password-field redaction and JPEG encoding.
//!
//! Ensures every UIA/AX `IsPassword` bounding rectangle is solid-blacked out in the raw
//! RGB frame BEFORE JPEG compression so password characters or bullet shapes never leave
//! the local machine.

use anyhow::{Result, bail};
use drivesky_core::Rect;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ColorType, RgbImage};

/// Blacks out every `password_rects` rectangle intersecting `region` inside the raw RGB24
/// pixel buffer (`rgb`, length `width * height * 3`) BEFORE JPEG encoding.
///
/// Returns the list of clipped global rectangles that were actually redacted.
pub fn blackout_rects(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    region: Rect,
    password_rects: &[Rect],
) -> Vec<Rect> {
    let mut redacted = Vec::new();
    if width == 0 || height == 0 || !region.is_valid() {
        return redacted;
    }
    let expected_len = match (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(3))
    {
        Some(len) if rgb.len() >= len => len,
        _ => return redacted,
    };
    let _ = expected_len;

    let reg_x1 = region.x.saturating_add(region.w);
    let reg_y1 = region.y.saturating_add(region.h);

    for &pw in password_rects {
        if !pw.is_valid() {
            continue;
        }
        let pw_x1 = pw.x.saturating_add(pw.w);
        let pw_y1 = pw.y.saturating_add(pw.h);

        // Intersect in global OS coordinates
        let ix0 = pw.x.max(region.x);
        let iy0 = pw.y.max(region.y);
        let ix1 = pw_x1.min(reg_x1);
        let iy1 = pw_y1.min(reg_y1);

        if ix1 <= ix0 || iy1 <= iy0 {
            continue;
        }

        // Convert to buffer pixel coordinates using conservative floor/ceil so
        // no boundary pixels of a password field leak when scaled.
        let sx = (width as f64) / (region.w as f64);
        let sy = (height as f64) / (region.h as f64);

        let px0 = (((ix0 - region.x) as f64) * sx).floor().clamp(0.0, width as f64) as u32;
        let py0 = (((iy0 - region.y) as f64) * sy).floor().clamp(0.0, height as f64) as u32;
        let px1 = (((ix1 - region.x) as f64) * sx).ceil().clamp(0.0, width as f64) as u32;
        let py1 = (((iy1 - region.y) as f64) * sy).ceil().clamp(0.0, height as f64) as u32;

        if px1 <= px0 || py1 <= py0 {
            continue;
        }

        let stride = (width as usize) * 3;
        let row_start = (px0 as usize) * 3;
        let row_end = (px1 as usize) * 3;

        for y in py0..py1 {
            let offset = (y as usize) * stride;
            rgb[offset + row_start..offset + row_end].fill(0);
        }

        redacted.push(Rect::new(ix0, iy0, ix1 - ix0, iy1 - iy0));
    }

    redacted
}

/// Downscales an RGB24 frame so `max(width, height) <= max_edge` (preserving aspect ratio)
/// and encodes it as JPEG with `quality` (clamped to `1..=100`).
pub fn downscale_and_encode_jpeg(
    rgb: &[u8],
    w: u32,
    h: u32,
    max_edge: u32,
    quality: u8,
) -> Result<(Vec<u8>, u32, u32)> {
    if w == 0 || h == 0 {
        bail!("Cannot encode empty frame ({w}x{h})");
    }
    let expected = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(3))
        .ok_or_else(|| anyhow::anyhow!("Frame dimensions overflow buffer size: {w}x{h}"))?;
    if rgb.len() != expected {
        bail!(
            "RGB buffer length mismatch: expected {expected} bytes for {w}x{h}, got {}",
            rgb.len()
        );
    }

    let img = RgbImage::from_raw(w, h, rgb.to_vec())
        .ok_or_else(|| anyhow::anyhow!("Failed to build RgbImage from raw buffer"))?;

    let final_img = if max_edge > 0 && (w > max_edge || h > max_edge) {
        let scale = (max_edge as f64) / (w.max(h) as f64);
        let tw = ((w as f64) * scale).round().max(1.0) as u32;
        let th = ((h as f64) * scale).round().max(1.0) as u32;
        image::imageops::resize(&img, tw, th, FilterType::Triangle)
    } else {
        img
    };

    let out_w = final_img.width();
    let out_h = final_img.height();
    let mut jpeg_buf = Vec::with_capacity((out_w as usize * out_h as usize) / 4);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg_buf, quality.clamp(1, 100));
    encoder.encode(final_img.as_raw(), out_w, out_h, ColorType::Rgb8.into())?;

    Ok((jpeg_buf, out_w, out_h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blackout_rects_zeros_password_pixels_and_preserves_surrounding() {
        let w = 100u32;
        let h = 80u32;
        let mut rgb = vec![200u8; (w * h * 3) as usize];
        // Region on a negative-origin secondary monitor
        let region = Rect::new(-100, 0, 100, 80);
        let pw = Rect::new(-80, 20, 30, 10); // maps to x=[20..50), y=[20..30)
        let outside = Rect::new(500, 500, 50, 20);

        let redacted = blackout_rects(&mut rgb, w, h, region, &[pw, outside]);
        assert_eq!(redacted, vec![pw]);

        // Inside password rect must be solid black
        for y in 20..30 {
            for x in 20..50 {
                let idx = ((y * w + x) * 3) as usize;
                assert_eq!(&rgb[idx..idx + 3], &[0, 0, 0]);
            }
        }
        // Outside password rect must remain untouched
        let corner = 0usize;
        assert_eq!(&rgb[corner..corner + 3], &[200, 200, 200]);
        let right_of_pw = ((25 * w + 55) * 3) as usize;
        assert_eq!(&rgb[right_of_pw..right_of_pw + 3], &[200, 200, 200]);
    }

    #[test]
    fn blackout_rects_clips_partially_overlapping_password_field() {
        let w = 50u32;
        let h = 50u32;
        let mut rgb = vec![255u8; (w * h * 3) as usize];
        let region = Rect::new(0, 0, 50, 50);
        let partial = Rect::new(-10, -5, 20, 15); // clips to (0, 0, 10, 10)

        let redacted = blackout_rects(&mut rgb, w, h, region, &[partial]);
        assert_eq!(redacted, vec![Rect::new(0, 0, 10, 10)]);
        assert_eq!(&rgb[0..3], &[0, 0, 0]);
        let idx = ((10 * w + 10) * 3) as usize;
        assert_eq!(&rgb[idx..idx + 3], &[255, 255, 255]);
    }

    #[test]
    fn downscale_and_encode_jpeg_produces_valid_jpeg_and_scales_aspect() {
        let w = 400u32;
        let h = 200u32;
        let rgb = vec![120u8; (w * h * 3) as usize];

        let (bytes, out_w, out_h) = downscale_and_encode_jpeg(&rgb, w, h, 200, 80).unwrap();
        assert_eq!((out_w, out_h), (200, 100));
        // JPEG SOI marker 0xFF 0xD8 and EOI marker 0xFF 0xD9
        assert!(bytes.len() > 100);
        assert_eq!(&bytes[0..2], &[0xFF, 0xD8]);
        assert_eq!(&bytes[bytes.len() - 2..], &[0xFF, 0xD9]);

        // Decode back with `image` to ensure valid JPEG bitstream
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!(decoded.width(), 200);
        assert_eq!(decoded.height(), 100);
    }
}
