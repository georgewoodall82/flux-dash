//! Puts frames on screen, each checked before it is shown: one that did not
//! reach memory is drawn again, and `boot.log` notes that it was.

use std::time::{Duration, Instant};

use xbox360_draw::draw::DrawList;
use xbox360_gpu::{Gpu, GpuError, Samples};
use xbox360_video::Display;

/// Attempts at one frame before it is shown as it is.
const ATTEMPTS: u32 = 4;
/// Marked pixels a drawn frame may still have: the rows below the picture
/// are never drawn, and hold 20.
const DRAWN: usize = 256;
/// How long after the chip is done its pixels may take to reach memory.
const SETTLE: Duration = Duration::from_millis(20);
/// Times a menu of the console's has to be seen drawn before its picture is
/// no longer checked.
const SETTLED: u32 = 8;

pub struct Presenter {
    /// Flips in a row that found the menu drawn.
    settled: u32,
    /// Smoothing kept frames from arriving, so it stays off.
    unsmoothed: bool,
}

/// Waits for the chip, but not for ever: a stopped one must not stop the title.
fn wait_for_chip(display: &Display) {
    let began = Instant::now();
    while !display.ring().pipeline_drained() && began.elapsed() < Duration::from_secs(1) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Whether the frame in the back buffer was drawn over its marks.
fn arrived(display: &mut Display) -> bool {
    let began = Instant::now();
    loop {
        if display.marks_in_back_buffer() < DRAWN {
            return true;
        }
        if began.elapsed() > SETTLE {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Draws `list` into the back buffer, and whether it arrived there.
fn draw(display: &mut Display, gpu: &mut Gpu, list: &DrawList) -> Result<bool, GpuError> {
    display.mark_back_buffer();
    gpu.render_unshown(display, list)?;
    wait_for_chip(display);
    Ok(arrived(display))
}

impl Presenter {
    pub fn new() -> Self {
        Self { settled: 0, unsmoothed: false }
    }

    /// Whether smoothing has been given up on.
    pub fn unsmoothed(&self) -> bool {
        self.unsmoothed
    }

    /// Shows `list` with `samples` of each pixel, and returns how many
    /// attempts it took.
    pub fn show(&mut self, display: &mut Display, gpu: &mut Gpu, list: &DrawList, samples: Samples) -> Result<u32, GpuError> {
        let samples = if self.unsmoothed { Samples::One } else { samples };
        gpu.set_samples(samples);
        let shown = display.system_picture().is_some();
        if !shown {
            self.settled = 0;
        }
        let mut attempts = 0;
        let mut drawn = false;
        while !drawn && attempts < ATTEMPTS {
            drawn = draw(display, gpu, list)?;
            attempts += 1;
        }
        // A frame that only arrives without smoothing means the smoothing is
        // at fault. If it does not arrive either way, it is left on.
        if !drawn && samples != Samples::One {
            gpu.set_samples(Samples::One);
            self.unsmoothed = draw(display, gpu, list)?;
            if !self.unsmoothed {
                gpu.set_samples(samples);
                draw(display, gpu, list)?;
            }
        }
        // A menu's first picture still holds what it last held; it is shown
        // once it is seen drawn.
        let checked = shown && self.settled < SETTLED && display.mark_system_picture();
        display.present_gpu_frame();
        display.finish_flip();
        if checked {
            if (display.marks_in_system_picture() as usize) < DRAWN / 4 {
                self.settled += 1;
                display.trust_system_picture();
            } else {
                self.settled = 0;
            }
        }
        Ok(attempts)
    }

    /// How often in a row a menu's picture has been seen drawn.
    pub fn menu_settled(&self) -> u32 {
        self.settled
    }
}
