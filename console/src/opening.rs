//! Shows the splash from the second core while the first reads what the
//! dashboard needs, which holds that one up for seconds at a time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;

use flux_core::splash::Splash;
use xbox360_draw::draw::DrawList;
use xbox360_gpu::{Changes, GpuError, Renderer, Samples};
use xbox360_video::Display;

use crate::presenter::Presenter;

/// What the thread hands back.
pub struct Ended {
    pub display: Display,
    pub renderer: Renderer,
    /// To be drawn over the dashboard as it gives way to it.
    pub splash: Splash,
    /// How evenly its frames came.
    pub rate: Option<String>,
}

pub struct Opening {
    done: Arc<AtomicBool>,
    thread: JoinHandle<Result<Ended, GpuError>>,
    /// The time the splash's movement is counted from.
    pub began: Instant,
}

impl Opening {
    /// Hands the display and renderer to a new thread, which calls `place` to
    /// move to its core and draws `splash` until it is told to stop. It draws
    /// no texture, so the textures can be made meanwhile.
    pub fn start(mut display: Display, mut renderer: Renderer, mut splash: Splash, place: fn(), stack: usize) -> std::io::Result<Self> {
        let done = Arc::new(AtomicBool::new(false));
        let stop = done.clone();
        let began = Instant::now();
        let thread = std::thread::Builder::new().stack_size(stack).spawn(move || {
            place();
            let mut presenter = Presenter::new();
            let mut list = DrawList::new();
            let size = display.size();
            let mut following = false;
            while !stop.load(Ordering::Relaxed) {
                let drawing = Instant::now();
                list.clear();
                splash.draw(&mut list, size.width, size.height, began.elapsed().as_secs_f32(), 0.0);
                // Waits for the frame before to reach the screen.
                presenter.show(&mut display, &mut renderer, Changes::default(), Some((&mut list, None)), Samples::One, following, drawing.elapsed())?;
                following = true;
            }
            presenter.flush(&mut display, &mut renderer)?;
            let rate = presenter.pace.report();
            Ok(Ended { display, renderer, splash, rate })
        })?;
        Ok(Self { done, thread, began })
    }

    /// Ends the thread, leaving its last picture on the screen.
    pub fn stop(self) -> Result<Ended, String> {
        self.done.store(true, Ordering::Relaxed);
        match self.thread.join() {
            Ok(ended) => ended.map_err(|e| format!("frame: {e}")),
            Err(_) => Err("the splash thread panicked".to_string()),
        }
    }
}
