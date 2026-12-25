//! Puts frames on screen on a console whose graphics chip draws only one
//! attempt in three: seen on a retail console, cause not known. The cycle
//! moves on with each frame drawn, shown or not (flips do not move it). So
//! two frames of one plain colour, about 1 ms each and never shown, go ahead
//! of every real one to put it on the attempt that draws. Each real frame is
//! still checked before it is shown, and drawn again if it did not arrive.

use std::time::{Duration, Instant};

use xbox360_draw::draw::DrawList;
use xbox360_gpu::{Gpu, GpuError};
use xbox360_video::Display;

/// Plain frames drawn ahead of each real one.
const AHEAD: u32 = 2;
/// Attempts at one frame before it is shown as it is.
const ATTEMPTS: u32 = 4;
/// Marked pixels a drawn frame may still have: the rows below the picture
/// are never drawn, and hold 20.
const DRAWN: usize = 256;
/// How long after the chip is done its pixels may take to reach memory.
const SETTLE: Duration = Duration::from_millis(20);

pub struct Presenter {
    plain: DrawList,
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

impl Presenter {
    pub fn new() -> Self {
        Self { plain: DrawList::new() }
    }

    /// Shows `list`, and returns how many attempts it took.
    pub fn show(&mut self, display: &mut Display, gpu: &mut Gpu, list: &DrawList) -> Result<u32, GpuError> {
        for _ in 0..AHEAD {
            gpu.render_unshown(display, &self.plain)?;
            wait_for_chip(display);
        }
        let mut attempts = 0;
        loop {
            display.mark_back_buffer();
            gpu.render_unshown(display, list)?;
            attempts += 1;
            wait_for_chip(display);
            if arrived(display) || attempts == ATTEMPTS {
                break;
            }
        }
        display.present_gpu_frame();
        display.finish_flip();
        Ok(attempts)
    }
}
