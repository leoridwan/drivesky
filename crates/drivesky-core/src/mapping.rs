use thiserror::Error;

use crate::types::{CoordinateSpace, Rect};

#[derive(Debug, Error, PartialEq, Eq)]
pub enum MappingError {
    #[error("coordinate ({x}, {y}) is outside frame {width}x{height}")]
    OutOfFrame { x: i32, y: i32, width: u32, height: u32 },
    #[error("pointer {point} outside addressable virtual desktop [{origin}..{end})")]
    OutOfVirtualDesktop { point: i32, origin: i32, end: i32 },
    #[error("invalid virtual desktop dimensions: {width}x{height}")]
    InvalidDesktop { width: i32, height: i32 },
}

/// Maps between model coordinates (Pixels or Norm1000), frame pixels, and OS physical virtual-desktop pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoordinateMapper {
    pub region: Rect,
    pub frame_width: u32,
    pub frame_height: u32,
}

impl CoordinateMapper {
    pub fn new(region: Rect, frame_width: u32, frame_height: u32) -> Self {
        Self {
            region,
            frame_width: frame_width.max(1),
            frame_height: frame_height.max(1),
        }
    }

    /// Converts a model-space coordinate (`Pixels` or `Norm1000`) to frame pixels.
    pub fn model_to_frame(&self, x: f64, y: f64, space: CoordinateSpace) -> Result<(i32, i32), MappingError> {
        let (fx, fy) = match space {
            CoordinateSpace::Pixels => (x.round() as i32, y.round() as i32),
            CoordinateSpace::Norm1000 => {
                let nx = x.clamp(0.0, 999.0) / 1000.0 * (self.frame_width as f64);
                let ny = y.clamp(0.0, 999.0) / 1000.0 * (self.frame_height as f64);
                (
                    (nx as i32).clamp(0, self.frame_width as i32 - 1),
                    (ny as i32).clamp(0, self.frame_height as i32 - 1),
                )
            }
        };
        if fx < 0 || fy < 0 || fx >= self.frame_width as i32 || fy >= self.frame_height as i32 {
            return Err(MappingError::OutOfFrame {
                x: fx,
                y: fy,
                width: self.frame_width,
                height: self.frame_height,
            });
        }
        Ok((fx, fy))
    }

    /// Converts frame pixels to global OS physical pixels (supporting negative secondary monitor origins).
    pub fn frame_to_global(&self, fx: i32, fy: i32) -> Result<(i32, i32), MappingError> {
        if fx < 0 || fy < 0 || fx >= self.frame_width as i32 || fy >= self.frame_height as i32 {
            return Err(MappingError::OutOfFrame {
                x: fx,
                y: fy,
                width: self.frame_width,
                height: self.frame_height,
            });
        }
        let gx = self.region.x as f64 + (fx as f64 + 0.5) * (self.region.w as f64) / (self.frame_width as f64);
        let gy = self.region.y as f64 + (fy as f64 + 0.5) * (self.region.h as f64) / (self.frame_height as f64);
        Ok((gx.floor() as i32, gy.floor() as i32))
    }

    /// Converts global OS pixels back to frame pixels (if within captured region).
    pub fn global_to_frame(&self, gx: i32, gy: i32) -> Option<(i32, i32)> {
        if !self.region.contains(gx, gy) {
            return None;
        }
        let fx = ((gx - self.region.x) as f64 * (self.frame_width as f64) / (self.region.w.max(1) as f64))
            .floor() as i32;
        let fy = ((gy - self.region.y) as f64 * (self.frame_height as f64) / (self.region.h.max(1) as f64))
            .floor() as i32;
        Some((
            fx.clamp(0, self.frame_width as i32 - 1),
            fy.clamp(0, self.frame_height as i32 - 1),
        ))
    }

    /// Maps a global pixel coordinate to Windows `SendInput` 0..65535 virtual-desktop space.
    pub fn global_to_win32_absolute(point: i32, origin: i32, size: i32) -> Result<i32, MappingError> {
        if size <= 0 || size > 65536 {
            return Err(MappingError::InvalidDesktop { width: size, height: size });
        }
        let pixel = (point as i64) - (origin as i64);
        if pixel < 0 || pixel >= size as i64 {
            return Err(MappingError::OutOfVirtualDesktop {
                point,
                origin,
                end: origin.saturating_add(size),
            });
        }
        Ok((((pixel as f64 + 0.5) * 65536.0 / (size as f64)) - 0.5).ceil() as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_negative_secondary_monitor_and_norm1000() {
        let mapper = CoordinateMapper::new(Rect::new(-1920, 0, 1920, 1080), 1280, 720);
        let (fx, fy) = mapper.model_to_frame(500.0, 500.0, CoordinateSpace::Norm1000).unwrap();
        assert_eq!((fx, fy), (640, 360));
        let (gx, gy) = mapper.frame_to_global(fx, fy).unwrap();
        assert!((-962..=-958).contains(&gx));
        assert!((539..=542).contains(&gy));
        assert!(mapper.global_to_frame(gx, gy).is_some());
    }

    #[test]
    fn win32_absolute_hits_pixel_and_rejects_out_of_bounds() {
        assert_eq!(CoordinateMapper::global_to_win32_absolute(0, 0, 1920).unwrap(), 17);
        assert_eq!(CoordinateMapper::global_to_win32_absolute(-1920, -1920, 3840).unwrap(), 9);
        assert!(CoordinateMapper::global_to_win32_absolute(1920, 0, 1920).is_err());
        assert!(CoordinateMapper::global_to_win32_absolute(-1, 0, 1920).is_err());
    }
}
