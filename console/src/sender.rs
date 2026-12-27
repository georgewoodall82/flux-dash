//! Sends the frames from a second core, so that the chip is fed while the next
//! frame is being worked out and the two times do not add up on one core.
//!
//! The thread here owns the display and the renderer. A frame is handed over
//! only once the thread is done with the one before, which paces the loop at
//! the refresh rate and leaves one frame of work in flight.

use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use xbox360_draw::draw::DrawList;
use xbox360_gpu::{Changes, GpuError, Renderer, Samples};
use xbox360_video::{Display, SystemPicture};

use crate::presenter::Presenter;

/// One turn of the main loop, for the thread to show.
pub struct Frame {
    /// The new picture and what it spent on the aisle of games if it shows
    /// one, or `None` to send the last one again.
    pub list: Option<(DrawList, Option<Duration>)>,
    /// Textures made and destroyed since the last one.
    pub changes: Changes,
    pub samples: Samples,
    /// The loop has not rested since the last frame.
    pub following: bool,
    /// How long this one took to work out.
    pub prepared: Duration,
    /// Look at what a menu of the console's is showing.
    pub look: bool,
    /// Hand over what has been counted of the frame rate so far.
    pub count: bool,
}

/// What the thread found on showing a [`Frame`].
pub struct Shown {
    /// An old list, to draw over.
    pub spare: Option<DrawList>,
    /// Attempts the frame shown took, or 0 if none was waiting.
    pub attempts: u32,
    pub took: Duration,
    /// A report on the frame rate that is due.
    pub rate: Option<String>,
    /// The one asked for by [`Frame::count`].
    pub counted: Option<String>,
    pub unsmoothed: bool,
    pub system_picture: Option<SystemPicture>,
    pub menu_settled: u32,
    /// Asked for by [`Frame::look`]: the black and sampled pixels of the
    /// menu's picture, and the written ones of the frame.
    pub looked: Option<(usize, usize, usize)>,
}

enum Order {
    Show(Frame),
    /// No frame is coming to take the last one's place: show it.
    Flush,
}

type Ended = Result<(Display, Renderer, Presenter), GpuError>;

pub struct Sender {
    orders: SyncSender<Order>,
    shown: Receiver<Shown>,
    thread: JoinHandle<Ended>,
    /// A frame has been handed over and not yet asked to be shown.
    pending: bool,
}

/// The thread has ended, which [`Sender::stop`] tells the reason for.
pub struct Stopped;

impl Sender {
    /// Hands the display and renderer to a new thread, which calls `place`
    /// to move to its core.
    pub fn start(mut display: Display, mut renderer: Renderer, mut presenter: Presenter, place: fn(), stack: usize) -> std::io::Result<Self> {
        let (orders, incoming) = mpsc::sync_channel::<Order>(0);
        let (results, shown) = mpsc::channel();
        let thread = std::thread::Builder::new().stack_size(stack).spawn(move || {
            place();
            while let Ok(order) = incoming.recv() {
                let mut frame = match order {
                    Order::Show(frame) => frame,
                    Order::Flush => {
                        presenter.flush(&mut display, &mut renderer)?;
                        continue;
                    }
                };
                let began = Instant::now();
                let next = frame.list.as_mut().map(|(list, aisle)| (list, *aisle));
                let attempts = presenter.show(&mut display, &mut renderer, frame.changes, next, frame.samples, frame.following, frame.prepared)?;
                let looked = frame.look.then(|| {
                    let (black, sampled) = display.black_in_system_picture();
                    (black as usize, sampled as usize, display.sample_shown())
                });
                // The main loop is gone if this fails, and the next receive says so.
                let _ = results.send(Shown {
                    spare: frame.list.map(|(list, _)| list),
                    attempts,
                    took: began.elapsed(),
                    rate: presenter.take_report(),
                    counted: if frame.count { presenter.pace.report() } else { None },
                    unsmoothed: presenter.unsmoothed(),
                    system_picture: display.system_picture(),
                    menu_settled: presenter.menu_settled(),
                    looked,
                });
            }
            presenter.flush(&mut display, &mut renderer)?;
            Ok((display, renderer, presenter))
        })?;
        Ok(Self { orders, shown, thread, pending: false })
    }

    /// Waits for the thread to be free and gives it `frame`.
    pub fn show(&mut self, frame: Frame) -> Result<(), Stopped> {
        self.pending = true;
        self.orders.send(Order::Show(frame)).map_err(|_| Stopped)
    }

    /// Has the frame handed over last shown without waiting for another.
    pub fn flush(&mut self) -> Result<(), Stopped> {
        if std::mem::take(&mut self.pending) {
            self.orders.send(Order::Flush).map_err(|_| Stopped)?;
        }
        Ok(())
    }

    /// What has come back since the last call.
    pub fn results(&self) -> Option<Shown> {
        self.shown.try_recv().ok()
    }

    /// Shows what is left, ends the thread and hands everything back.
    pub fn stop(self) -> Result<(Display, Renderer, Presenter), String> {
        drop(self.orders);
        match self.thread.join() {
            Ok(ended) => ended.map_err(|e| format!("frame: {e}")),
            Err(_) => Err("the sending thread panicked".to_string()),
        }
    }
}
