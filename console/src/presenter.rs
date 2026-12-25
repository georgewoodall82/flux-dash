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

/// Times a menu has to be seen drawn before the timing is taken as found.
const SETTLED: u32 = 8;
/// Flips to time for a menu whose picture has not come yet.
const PICTURE_WAIT: u32 = 30;

pub struct Presenter {
    plain: DrawList,
    /// Plain frames drawn behind the one that arrived, while a menu of the
    /// console's is shown. The chip draws the menu when the frame is flipped,
    /// in its own turn, and these move that turn. At no more than two, none
    /// falls on the turn that draws, so the real frame stays as it was.
    behind: u32,
    /// Flips in a row that found the menu drawn.
    settled: u32,
    /// Plain frames drawn behind the last one flipped.
    last_behind: u32,
    /// Times a plain frame behind a real one was drawn after all.
    strays: u32,
    /// Flips so far that expected a menu and had no picture for it.
    waited: u32,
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
        Self { plain: DrawList::new(), behind: 2, settled: 0, last_behind: 0, strays: 0, waited: 0 }
    }

    /// Shows `list`, and returns how many attempts it took. `menu_open` says
    /// that a menu of the console's is coming or up.
    pub fn show(&mut self, display: &mut Display, gpu: &mut Gpu, list: &DrawList, menu_open: bool) -> Result<u32, GpuError> {
        let shown = display.system_picture().is_some();
        if !shown {
            self.settled = 0;
        }
        // From before the menu's first picture, so that it is drawn too. Not
        // for long: until the picture comes, the other buffer is on screen.
        self.waited = if menu_open && !shown { self.waited.saturating_add(1) } else { 0 };
        let behind = if shown || (menu_open && self.waited <= PICTURE_WAIT) { self.behind } else { 0 };
        // Enough to come round to the turn that draws, counting those left
        // behind the last frame. A real frame on any other turn is slow.
        for _ in 0..(AHEAD + 3 - self.last_behind) % 3 {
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
        if behind > 0 {
            // Into the other buffer: the frame just drawn must not be wiped.
            display.turn_buffers();
            display.mark_back_buffer();
            for _ in 0..behind {
                gpu.render_unshown(display, &self.plain)?;
                wait_for_chip(display);
            }
            if display.marks_in_back_buffer() < DRAWN {
                self.strays += 1;
            }
            display.turn_buffers();
        }
        self.last_behind = behind;
        let checked = shown && self.settled < SETTLED && display.mark_system_picture();
        display.present_gpu_frame();
        display.finish_flip();
        if checked {
            if (display.marks_in_system_picture() as usize) < DRAWN / 4 {
                self.settled += 1;
                display.trust_system_picture();
            } else {
                self.settled = 0;
                self.behind = (self.behind + 1) % 3;
            }
        }
        Ok(attempts)
    }

    /// The timing in use for menus, how often in a row it has worked, and how
    /// often a plain frame was drawn that should not have been.
    pub fn menu_timing(&self) -> (u32, u32, u32) {
        (self.behind, self.settled, self.strays)
    }
}
