//! Shows a picture someone sent: one frame, or a short loop. The latest one
//! stays in the rotation as an app of its own.

use crate::apps::{App, Frame};
use crate::buffer::Framebuffer;
use anyhow::{Result, ensure};
use embedded_graphics::pixelcolor::Rgb888;
use std::sync::Arc;

/// One full screen of red, green, blue bytes, row by row
pub const FRAME_BYTES: usize = Framebuffer::LEN * 3;
/// About 300KB: small next to the 2MB of free PSRAM
pub const MAX_FRAMES: usize = 24;
pub const MAX_BYTES: usize = FRAME_BYTES * MAX_FRAMES;
const FRAME_MS: std::ops::RangeInclusive<u32> = 50..=60_000;

/// Clones share the pixels.
#[derive(Clone, Debug)]
pub struct Picture {
    /// Whole frames, back to back
    pixels: Arc<Vec<u8>>,
    frame_ms: f32,
    elapsed_ms: f32,
}

impl Picture {
    pub fn new(pixels: Vec<u8>, frame_ms: u32) -> Result<Self> {
        ensure!(
            !pixels.is_empty()
                && pixels.len() % FRAME_BYTES == 0
                && pixels.len() <= MAX_BYTES,
            "Send 1 to {MAX_FRAMES} frames of {FRAME_BYTES} bytes, not {} bytes",
            pixels.len()
        );
        ensure!(
            FRAME_MS.contains(&frame_ms),
            "frame_ms goes from {} to {}",
            FRAME_MS.start(),
            FRAME_MS.end()
        );
        Ok(Self {
            pixels: Arc::new(pixels),
            frame_ms: frame_ms as f32,
            elapsed_ms: 0.0,
        })
    }
}

impl App for Picture {
    fn update(&mut self, frame: &Frame) {
        let frames = self.pixels.len() / FRAME_BYTES;
        self.elapsed_ms =
            (self.elapsed_ms + frame.dt_ms) % (self.frame_ms * frames as f32);
    }

    fn draw(&self, fb: &mut Framebuffer) {
        let current = (self.elapsed_ms / self.frame_ms) as usize;
        let bytes = self.pixels.chunks_exact(FRAME_BYTES).nth(current);
        let colors = bytes.unwrap_or_default().chunks_exact(3);
        for (pixel, color) in fb.pixels.iter_mut().zip(colors) {
            *pixel = Rgb888::new(color[0], color[1], color[2]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Accel;
    use crate::net::NetworkStatus;
    use googletest::prelude::*;

    fn after(picture: &mut Picture, dt_ms: f32) -> Rgb888 {
        picture.update(&Frame {
            dt_ms,
            network: NetworkStatus::Connecting,
            accel: Accel::default(),
        });
        let mut fb = Framebuffer::new();
        picture.draw(&mut fb);
        fb.pixels[1]
    }

    #[gtest]
    fn loops_through_its_frames() {
        let mut pixels = vec![0; FRAME_BYTES * 2];
        pixels[3..6].copy_from_slice(&[1, 2, 3]);
        pixels[FRAME_BYTES + 3..FRAME_BYTES + 6].copy_from_slice(&[4, 5, 6]);
        let mut picture = Picture::new(pixels, 100).unwrap();
        expect_that!(after(&mut picture, 0.0), eq(Rgb888::new(1, 2, 3)));
        expect_that!(after(&mut picture, 100.0), eq(Rgb888::new(4, 5, 6)));
        expect_that!(after(&mut picture, 100.0), eq(Rgb888::new(1, 2, 3)));
    }

    #[gtest]
    fn takes_only_whole_frames_at_a_sane_speed() {
        for len in [0, FRAME_BYTES - 1, MAX_BYTES + FRAME_BYTES] {
            expect_that!(Picture::new(vec![0; len], 100), err(anything()));
        }
        for frame_ms in [0, 60_001] {
            let frame = vec![0; FRAME_BYTES];
            expect_that!(Picture::new(frame, frame_ms), err(anything()));
        }
    }
}
