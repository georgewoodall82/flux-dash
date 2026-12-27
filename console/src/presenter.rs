//! Puts frames on screen, each checked before it is shown: one that did not
//! reach memory is drawn again, and `boot.log` notes that it was.
//!
//! The chip draws each frame while the processor works out the one after, so
//! that the two times do not add up. A frame is shown when the next is sent,
//! or when [`Presenter::flush`] is told there is none.

use std::time::{Duration, Instant};

use xbox360_draw::draw::DrawList;
use xbox360_gpu::{Changes, GpuError, Renderer, Samples};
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
/// Moving frames that one report on the frame rate covers.
const REPORTED: u32 = 300;
/// A longer time than this from one frame reaching the screen to the next
/// means a refresh was missed.
const LATE: Duration = Duration::from_millis(25);

/// The time one part of each frame took, in all and at most.
#[derive(Clone, Copy, Default)]
struct Part {
    all: Duration,
    most: Duration,
}

impl Part {
    fn add(&mut self, time: Duration) {
        self.all += time;
        self.most = self.most.max(time);
    }

    /// The mean over `frames` and the most, in milliseconds.
    fn describe(self, frames: u32) -> String {
        let ms = |time: Duration| time.as_secs_f32() * 1000.0;
        format!("{:.1} (at most {:.1})", ms(self.all) / frames as f32, ms(self.most))
    }
}

/// What the frames of one kind took.
#[derive(Clone, Copy, Default)]
struct Tally {
    frames: u32,
    missed: u32,
    /// The processor working out what to draw, the part of that spent on the
    /// aisle of games, sending it to the chip, and then waiting for the chip
    /// to be done with the frame before.
    prepare: Part,
    aisle: Part,
    send: Part,
    wait: Part,
}

impl Tally {
    fn describe(self, aisle: bool) -> String {
        let of_it = if aisle { format!(", of which the aisle {}", self.aisle.describe(self.frames)) } else { String::new() };
        format!(
            "{}: {} missed, ms a frame: preparing {}{of_it}, sending {}, waiting for the chip {}",
            self.frames,
            self.missed,
            self.prepare.describe(self.frames),
            self.send.describe(self.frames),
            self.wait.describe(self.frames),
        )
    }
}

/// How evenly frames have been reaching the screen while it moves.
#[derive(Default)]
pub struct Pace {
    /// When the frame before the last one sent reached the screen.
    reached: Option<Instant>,
    longest: Duration,
    /// Frames with the aisle of games in them, and the others.
    aisle: Tally,
    other: Tally,
}

impl Pace {
    /// The frame before reached the screen at `reached`, and this one took
    /// `[prepare, send, wait]`, `aisle` of the first on the aisle of games if
    /// it shows one. `following` is false after a rest, which is no missed
    /// frame. A report once enough frames have been counted.
    fn count(&mut self, reached: Instant, [prepare, send, wait]: [Duration; 3], aisle: Option<Duration>, following: bool) -> Option<String> {
        if let Some(before) = self.reached.replace(reached).filter(|_| following) {
            let gap = reached - before;
            self.longest = self.longest.max(gap);
            let tally = if aisle.is_some() { &mut self.aisle } else { &mut self.other };
            tally.frames += 1;
            tally.missed += u32::from(gap > LATE);
            tally.prepare.add(prepare);
            tally.aisle.add(aisle.unwrap_or_default());
            tally.send.add(send);
            tally.wait.add(wait);
        }
        if self.aisle.frames + self.other.frames < REPORTED { None } else { self.report() }
    }

    /// What has been counted since the last report, and starts again.
    pub fn report(&mut self) -> Option<String> {
        let (aisle, other) = (self.aisle, self.other);
        let frames = aisle.frames + other.frames;
        if frames == 0 {
            return None;
        }
        let mut line = format!("{frames} moving frames, {} missed a refresh, longest {:.0} ms", aisle.missed + other.missed, self.longest.as_secs_f32() * 1000.0);
        if aisle.frames > 0 {
            line += &format!("; with the aisle {}", aisle.describe(true));
        }
        if other.frames > 0 {
            line += &format!("; without it {}", other.describe(false));
        }
        *self = Self { reached: self.reached, ..Self::default() };
        Some(line)
    }
}

pub struct Presenter {
    /// Flips in a row that found the menu drawn.
    settled: u32,
    /// Smoothing kept frames from arriving, so it stays off.
    unsmoothed: bool,
    /// The frame sent to the chip last, kept to be drawn again, and the
    /// samples it was sent with.
    list: DrawList,
    samples: Samples,
    /// It has not been shown yet.
    pending: bool,
    /// What it spent on the aisle of games, if it shows one.
    aisle: Option<Duration>,
    /// How long the processor waited for the frame shown last.
    waited: Duration,
    report: Option<String>,
    pub pace: Pace,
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

/// Sends `list` to the chip, to draw into the back buffer. Returns when the
/// frame before had reached the screen, which is waited for.
fn send(display: &mut Display, gpu: &mut Renderer, list: &DrawList) -> Result<Instant, GpuError> {
    display.mark_back_buffer();
    let reached = Instant::now();
    gpu.render_unshown(display, list)?;
    Ok(reached)
}

/// Whether the frame sent last got to the back buffer, once the chip is done.
fn finished(display: &mut Display) -> bool {
    wait_for_chip(display);
    arrived(display)
}

impl Presenter {
    pub fn new() -> Self {
        Self { settled: 0, unsmoothed: false, list: DrawList::new(), samples: Samples::One, pending: false, aisle: None, waited: Duration::ZERO, report: None, pace: Pace::default() }
    }

    /// Whether smoothing has been given up on.
    pub fn unsmoothed(&self) -> bool {
        self.unsmoothed
    }

    /// A report on the frame rate, when one is due.
    pub fn take_report(&mut self) -> Option<String> {
        self.report.take()
    }

    /// Shows the frame sent last and sends the next, with `samples` of each
    /// pixel: the list in `next`, which is swapped for an old one to be drawn
    /// over, with the time it spent on the aisle of games if it shows one, or
    /// the last one again where there is no new one. `changes` are the
    /// textures made and destroyed since. `following`
    /// says the loop has not rested since the last frame, and `prepared` how
    /// long this one took to work out. Returns how many attempts the frame
    /// shown took, or 0 if none was waiting.
    pub fn show(&mut self, display: &mut Display, renderer: &mut Renderer, changes: Changes, next: Option<(&mut DrawList, Option<Duration>)>, samples: Samples, following: bool, prepared: Duration) -> Result<u32, GpuError> {
        // The frame before is drawn again with the textures it was made with.
        let attempts = self.flush(display, renderer)?;
        renderer.apply(changes);
        if let Some((next, aisle)) = next {
            std::mem::swap(&mut self.list, next);
            self.aisle = aisle;
        }
        self.samples = if self.unsmoothed { Samples::One } else { samples };
        renderer.set_samples(self.samples);
        let reached = send(display, renderer, &self.list)?;
        self.pending = true;
        let sending = reached.elapsed();
        if let Some(report) = self.pace.count(reached, [prepared, sending, self.waited], self.aisle, following) {
            self.report = Some(report);
        }
        Ok(attempts)
    }

    /// Shows the frame the chip was sent last, if it has not been. Returns how
    /// many attempts it took.
    pub fn flush(&mut self, display: &mut Display, renderer: &mut Renderer) -> Result<u32, GpuError> {
        if !std::mem::take(&mut self.pending) {
            return Ok(0);
        }
        let shown = display.system_picture().is_some();
        if !shown {
            self.settled = 0;
        }
        let began = Instant::now();
        let mut drawn = finished(display);
        self.waited = began.elapsed();
        let mut attempts = 1;
        while !drawn && attempts < ATTEMPTS {
            send(display, renderer, &self.list)?;
            drawn = finished(display);
            attempts += 1;
        }
        // A frame that only arrives without smoothing means the smoothing is
        // at fault. If it does not arrive either way, it is left on.
        if !drawn && self.samples != Samples::One {
            renderer.set_samples(Samples::One);
            send(display, renderer, &self.list)?;
            self.unsmoothed = finished(display);
            if !self.unsmoothed {
                renderer.set_samples(self.samples);
                send(display, renderer, &self.list)?;
                finished(display);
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
