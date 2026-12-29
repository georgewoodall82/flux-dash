//! Flux on the console.

#![no_main]
#![feature(alloc_error_hook)]
#![feature(xbox360_ext)]

mod avatar;
mod bootlog;
mod console;
mod presenter;
mod profile;
mod scaler_data;
mod sender;

use std::time::{Duration, Instant};

use flux_core::platform::Platform;
use flux_core::{App, Redraw};
use xbox360_draw::draw::{DrawList, DrawState, Rgba8, Vertex};
use xbox360::sys::mmio::GpuRegisters;
use xbox360::sys::xboxkrnl::{self, DisplayInformation};
use xbox360_gpu::{Gpu, QuadSplit};
use xbox360_gpu::Samples;
use xbox360_video::{Display, FrameView};

use crate::bootlog::BootLog;
use crate::console::{Console, Leave};
use crate::presenter::Presenter;
use crate::sender::{Frame, Sender};

/// How long the loop sleeps when there is nothing to draw: often enough for
/// the controller to feel immediate.
/// A step of the drawing loop this long is a stall worth noting.
const SLOW: Duration = Duration::from_millis(250);
const IDLE_SLEEP: Duration = Duration::from_millis(16);
/// How long leaving waits for the sound of the choice to be heard.
const LAST_SOUND: Duration = Duration::from_millis(200);
/// Extra sleep between idle animation frames, for half the frame rate.
const AMBIENT_SLEEP: Duration = Duration::from_millis(15);
/// The title's first thread can have as little as 16 KiB of stack, which
/// drawing overflows, so the dashboard runs on a thread of its own.
const STACK: usize = 1 << 20;
/// Frames that needed drawing again that are noted in `boot.log`, at most.
const REDRAWS_NOTED: u32 = 20;
/// Reports on the frame rate in `boot.log`, at most.
const RATES_NOTED: u32 = 40;
/// How often a frame goes out when nothing has changed. The console's own menus
/// are drawn onto the title's frames, so some must always be coming.
const KEEP_ALIVE: Duration = Duration::from_millis(250);
/// Seconds after sign-in or the disc tray in which `boot.log` notes that the
/// dashboard is still going.
const WATCHED_SECONDS: u64 = 10;
/// Games listed in `boot.log` after a scan, at most.
const LOGGED_GAMES: usize = 60;
/// The blue of the screen shown while starting: red in the low byte.
const START_COLOR: u32 = 0x00a0_4000;
/// How long the GPU may take over the first frame before it counts as stopped.
const FIRST_FRAME_LIMIT: Duration = Duration::from_secs(5);

extern "C" fn main(_context: u32) -> u32 {
    run();
    xbox360::title::terminate()
}

xbox360::sys::bridged!(#[unsafe(no_mangle)] pub _start, main);

/// Writes what the kernel says about the screen: the output mode, and the
/// surface and window it keeps for it.
fn log_screen(log: &mut BootLog, when: &str) {
    let mut mode = [0u32; 12];
    let mut information = DisplayInformation::new();
    // SAFETY: the blocks have the 0x30 and 0x58 bytes the kernel fills.
    unsafe {
        xboxkrnl::VdQueryVideoMode(mode.as_mut_ptr());
        xboxkrnl::VdGetCurrentDisplayInformation(information.as_mut_ptr());
    }
    // SAFETY: the block is 22 words of plain data.
    let words: [u32; 22] = unsafe { std::mem::transmute(information) };
    log.line(&format!("{when}: video mode {}", hex(&mode)));
    log.line(&format!("{when}: display {}", hex(&words)));
}

fn hex(words: &[u32]) -> String {
    words.iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" ")
}

/// Logs the registers that decide what the TV is sent, and three entries of
/// the colour lookup table: all zero there means a black screen.
fn log_registers(log: &mut BootLog, when: &str) {
    let registers = GpuRegisters::get();
    let read = |index: u16| registers.register(index).read();
    // D1CRTC control and blank, the graphics plane from enable to its end
    // corner, the scaler's enable, and the register D3D unblanks with.
    let crtc = [read(0x1820), read(0x1821)];
    log.line(&format!("{when}: crtc {}", hex(&crtc)));
    let plane: [u32; 16] = std::array::from_fn(|offset| read(0x1840 + offset as u16));
    log.line(&format!("{when}: plane {}", hex(&plane)));
    log.line(&format!("{when}: scaler enable {:x}, blank {:x}", read(0x1964), read(0x1e4e)));
    let lut = [0u32, 128, 255].map(|entry| {
        // SAFETY: selects which table entry the next read returns.
        unsafe { registers.register(0x1922).write(entry) };
        read(0x1925)
    });
    log.line(&format!("{when}: lookup table {}", hex(&lut)));
}

/// The size of the picture the console sends the TV, width then height.
fn output_size() -> (u32, u32) {
    let mut information = DisplayInformation::new();
    // SAFETY: the block is 0x58 writable bytes.
    unsafe { xboxkrnl::VdGetCurrentDisplayInformation(information.as_mut_ptr()) };
    // SAFETY: the block is 22 words of plain data.
    let words: [u32; 22] = unsafe { std::mem::transmute(information) };
    // Offsets 0x48 and 0x4a, where D3D reads them.
    (words[18] >> 16, words[18] & 0xffff)
}

/// Puts a plain colour on screen without the GPU renderer: a console that
/// stays blue got as far as the display, and stopped after it.
fn start_screen(display: &mut Display) {
    let size = display.size();
    let pixels = vec![START_COLOR; size.width as usize * size.height as usize];
    if let Some(frame) = FrameView::new(&pixels, size, size.width) {
        display.present(frame);
        display.finish_flip();
    }
}

/// Waits for the GPU to finish the first frame. A GPU that never does would
/// leave the dashboard waiting on it for ever.
fn check_first_frame(display: &mut Display, log: &mut BootLog) {
    let sent = Instant::now();
    while !display.ring().pipeline_drained() {
        if sent.elapsed() > FIRST_FRAME_LIMIT {
            log.line("the GPU never finished the first frame; leaving");
            // Dropping the display would wait for the GPU as well.
            xbox360::title::return_to_dashboard();
        }
        std::thread::sleep(IDLE_SLEEP);
    }
    // The copy to the screen's buffer can still be on its way to memory.
    std::thread::sleep(Duration::from_millis(100));
    log.line(&format!("GPU finished the first frame, {} of 1024 sampled pixels written", display.sample_shown()));
}

/// Which way the chip cuts a quad list's quads, found by drawing one that is
/// white in one corner only and reading it back: cut from that corner nearly
/// all of it is lit, cut the other way half of it is black. `None` if it shows
/// neither, and the frames then go as triangles.
fn quad_split(display: &mut Display, gpu: &mut Gpu, log: &mut BootLog) -> Option<QuadSplit> {
    let size = display.size();
    let (width, height) = (size.width as f32, size.height as f32);
    let corner = |x, y, color| Vertex { position: [x, y], color, ..Vertex::default() };
    let black = Rgba8(0);
    let corners = [corner(0.0, 0.0, Rgba8::WHITE), corner(width, 0.0, black), corner(width, height, black), corner(0.0, height, black)];
    let mut list = DrawList::new();
    list.set_clear_color(Some(black));
    list.push(DrawState::default(), &corners, &[[0, 1, 2], [0, 2, 3]]).ok()?;
    gpu.set_quads(Some(QuadSplit::FirstThird));
    display.mark_back_buffer();
    gpu.render_unshown(display, &list).ok()?;
    let sent = Instant::now();
    while !display.ring().pipeline_drained() {
        if sent.elapsed() > FIRST_FRAME_LIMIT {
            log.line("quads: the GPU never finished the test");
            return None;
        }
        std::thread::sleep(IDLE_SLEEP);
    }
    std::thread::sleep(Duration::from_millis(100));
    let (mut drawn, mut dark) = (0, 0);
    for word in display.back_samples() {
        drawn += 1;
        // Black has three zero bytes, whatever its alpha.
        if word.to_be_bytes().iter().filter(|&&byte| byte == 0).count() >= 3 {
            dark += 1;
        }
    }
    let split = match dark * 100 / drawn.max(1) {
        _ if drawn < 512 => None,
        0..=10 => Some(QuadSplit::FirstThird),
        40..=60 => Some(QuadSplit::SecondFourth),
        _ => None,
    };
    log.line(&format!("quads: {dark} of {drawn} sampled pixels black, cut {split:?}"));
    split
}

/// The renderer's samples for the smoothing setting.
fn samples(smoothing: u8) -> Samples {
    match smoothing {
        4 => Samples::Four,
        2 => Samples::Two,
        _ => Samples::One,
    }
}

/// Shows the dashboard until something else is to be started, then shuts the
/// display down.
fn dashboard() -> Result<Leave, String> {
    let mut log = BootLog::append();
    log_screen(&mut log, "before");
    log_registers(&mut log, "before");
    let (width, height) = output_size();
    let scaler = scaler_data::for_output(width, height);
    log.line(&format!("opening the display for {width}x{height}, scaler {}", if scaler.is_some() { "ready" } else { "not known" }));
    let mut display = Display::new(scaler).map_err(|e| format!("display: {e}"))?;
    let size = display.size();
    log.line(&format!("display open, {}x{}", size.width, size.height));
    start_screen(&mut display);
    // The flip and the packets after it run on the graphics chip.
    std::thread::sleep(std::time::Duration::from_millis(200));
    log_screen(&mut log, "after");
    log_registers(&mut log, "after");
    if let Some(took) = display.takeover() {
        let previous = took.previous;
        log.line(&format!("scaler: {} dwords", took.scaler_dwords));
        log.line(&format!("held picture: {:#x} {:#x} {:#x} {:#x}", took.kept, previous[0], previous[1], previous[2]));
    }
    log.line("blue start screen sent");
    let mut gpu = Gpu::new().map_err(|e| format!("GPU: {e}"))?;
    log.line("renderer ready; reading settings and artwork");
    let mut app = App::new(Console::new(), &mut gpu);
    let mut list = DrawList::new();

    // The first picture comes before any drive is scanned.
    log.line("drawing the first frame");
    app.smoothed = app.model.config.smoothing > 1;
    app.draw(&mut list, size.width, size.height);
    gpu.set_samples(samples(app.model.config.smoothing));
    gpu.render(&mut display, &list).map_err(|e| format!("frame: {e}"))?;
    log.line("first frame sent to the GPU");
    check_first_frame(&mut display, &mut log);
    // Twice if need be: an emulator may skip the first draw of a new kind.
    let split = quad_split(&mut display, &mut gpu, &mut log).or_else(|| quad_split(&mut display, &mut gpu, &mut log));
    gpu.set_quads(split);
    display.set_system_scalers(scaler_data::for_menus(width, height));
    // From here the frames go out from another core, and this one only makes
    // the textures and works out what to draw.
    let (mut textures, renderer) = gpu.split();
    let mut sender = Sender::start(display, renderer, Presenter::new(), console::to_sender_core, STACK).map_err(|e| format!("sending thread: {e}"))?;
    // Lists that have been sent, to draw over.
    let mut spares: Vec<DrawList> = Vec::new();
    // While a menu is up: since when, the seconds noted and the frames sent.
    let mut menu_since = (Instant::now(), 0, 0u32);
    // Shown again the way every later frame is, so that it surely arrives.
    let first = Frame {
        list: Some((std::mem::replace(&mut list, DrawList::new()), app.aisle)),
        changes: textures.take_changes(),
        samples: samples(app.model.config.smoothing),
        following: false,
        prepared: Duration::ZERO,
        look: false,
        count: false,
    };
    if sender.show(first).is_err() {
        return Err(sender.stop().err().unwrap_or_default());
    }
    // Whether `list` holds a picture not handed over yet.
    let mut fresh = false;

    let mut redraws_noted = 0;
    let mut rates_noted = 0;
    // Whether the loop has slept since the last frame was sent.
    let mut rested = true;
    let mut smoothed_noted = false;
    // The sending thread has given up on smoothing.
    let mut unsmoothed = false;
    let mut last = Instant::now();
    let mut scanning = None;
    let mut scanned = false;
    let mut menu_open = false;
    let mut system_picture = None;
    let mut menu_settled = 0;
    let mut sent = Instant::now();
    // Since when the dashboard is being watched, and the seconds noted.
    let mut watched: Option<(Instant, u64)> = None;
    loop {
        let now = Instant::now();
        // A long stall must not become a long jump.
        let dt = (now - last).as_secs_f32().min(0.05);
        last = now;

        while let Some(shown) = sender.results() {
            spares.extend(shown.spare.filter(|_| spares.len() < 2));
            menu_settled = shown.menu_settled;
            if let Some(rate) = shown.rate.filter(|_| rates_noted < RATES_NOTED) {
                rates_noted += 1;
                app.platform.note(&format!("{}p {}: {rate}", size.height, app.model.config.theme.name()));
            }
            if let Some(rate) = shown.counted {
                app.platform.note(&format!("{}p {}: {rate}", size.height, app.model.config.theme.name()));
            }
            if let Some((black, sampled, written)) = shown.looked {
                app.platform.note(&format!(
                    "menu up {} s: {} frames, drawn {menu_settled} times running, menu picture {black} of {sampled} black, frame {written} of 1024 written",
                    menu_since.1, menu_since.2
                ));
            }
            if shown.took >= SLOW {
                app.platform.note(&format!("slow: showing took {} ms", shown.took.as_millis()));
            }
            if app.smoothed && !smoothed_noted && shown.attempts > 0 {
                smoothed_noted = true;
                app.platform.note(&format!("first smoothed frame: {} attempts", shown.attempts));
            }
            if shown.attempts > 1 && redraws_noted < REDRAWS_NOTED {
                redraws_noted += 1;
                app.platform.note(&format!("a frame took {} attempts", shown.attempts));
            }
            if shown.unsmoothed && !unsmoothed {
                unsmoothed = true;
                app.platform.note("smoothed frames did not arrive; smoothing is off until the next start");
                // Drawn again with the soft edges that smoothing does without.
                app.smoothed = false;
                app.draw(&mut list, size.width, size.height);
                fresh = true;
            }
            let picture = shown.system_picture;
            if picture.map(|p| (p.address, p.width, p.height)) != system_picture.map(|p: xbox360_video::SystemPicture| (p.address, p.width, p.height)) {
                system_picture = picture;
                log_registers(&mut log, "shown");
                app.platform.note(&match picture {
                    Some(p) => format!("showing the system's picture: {:#x} (at {:#x}, writable {}), format {}, {}x{}", p.address, p.base, p.writable, p.format, p.width, p.height),
                    None => "showing the dashboard's own picture again".to_string(),
                });
            }
        }

        match &app.model.scanning {
            Some((_, pending)) => {
                scanned = false;
                let next = pending.last().map(|v| v.name.clone());
                if next.is_some() && next != scanning {
                    app.platform.note(&format!("scanning {}", next.as_deref().unwrap_or_default()));
                    scanning = next;
                }
            }
            None if !scanned => {
                for folder in &app.model.config.scan {
                    app.platform.note(&format!("chosen folder {folder}"));
                }
                app.platform.note(&format!("running, {} games found", app.model.games.len()));
                for game in app.model.games.iter().take(LOGGED_GAMES) {
                    app.platform.note(&format!("  {:?} {}", game.kind, game.path.display()));
                }
                scanned = true;
                scanning = None;
            }
            None => {}
        }

        let pad = console::controller();
        let updating = Instant::now();
        let redraw = app.update(&pad, dt, &mut textures);
        if updating.elapsed() >= SLOW {
            app.platform.note(&format!("slow: updating took {} ms", updating.elapsed().as_millis()));
        }
        if let Some(leave) = app.platform.leave.take() {
            // Each step is noted: a launch that fails is found by the last.
            log.line("leaving: waiting for the graphics chip");
            let (mut display, renderer, mut presenter) = sender.stop()?;
            if let Some(rate) = presenter.pace.report() {
                log.line(&format!("{}p: {rate}", size.height));
            }
            // Long enough to hear what was chosen.
            std::thread::sleep(LAST_SOUND);
            // The renderer's memory is freed first, so it must be done with it.
            display.finish_flip();
            log.line("leaving: closing the renderer");
            drop(app);
            drop(textures);
            drop(renderer);
            log.line("leaving: closing the display");
            drop(display);
            log.line("leaving: the display is closed");
            return Ok(leave);
        }
        // A menu of the console's needs every frame while it is up, and one
        // more once it has gone.
        let open = xbox360::xam::ui::is_ui_active();
        let was_open = std::mem::replace(&mut menu_open, open);
        let mut count = false;
        if open != was_open {
            app.platform.note(if open { "a system menu opened" } else { "the system menu closed" });
            menu_since = (now, 0, 0);
            // What was counted is noted now: the Guide is a way out of Flux,
            // and a report not yet due would be lost.
            count = open;
        }
        let mut look = false;
        if open {
            menu_since.2 += 1;
            let seconds = menu_since.0.elapsed().as_secs();
            if seconds > menu_since.1 && seconds <= 30 {
                menu_since.1 = seconds;
                look = true;
            }
        }
        if std::mem::take(&mut app.platform.watch) {
            watched = Some((now, 0));
        }
        if let Some((since, noted)) = &mut watched {
            let seconds = since.elapsed().as_secs();
            if seconds > *noted {
                *noted = seconds;
                app.platform.note(&format!("still running after {seconds} s"));
                if seconds >= WATCHED_SECONDS {
                    watched = None;
                }
            }
        }
        if redraw == Redraw::No && !open && !was_open && sent.elapsed() < KEEP_ALIVE {
            // No frame is coming to take the last one's place.
            if sender.flush().is_err() {
                return Err(sender.stop().err().unwrap_or_default());
            }
            std::thread::sleep(IDLE_SLEEP);
            rested = true;
            continue;
        }
        if redraw != Redraw::No {
            app.smoothed = app.model.config.smoothing > 1 && !unsmoothed;
            let drawing = Instant::now();
            app.draw(&mut list, size.width, size.height);
            fresh = true;
            if drawing.elapsed() >= SLOW {
                app.platform.note(&format!("slow: drawing took {} ms", drawing.elapsed().as_millis()));
            }
        }
        sent = Instant::now();
        let next = std::mem::take(&mut fresh).then(|| (std::mem::replace(&mut list, spares.pop().unwrap_or_else(DrawList::new)), app.aisle));
        let frame = Frame {
            list: next,
            changes: textures.take_changes(),
            samples: samples(app.model.config.smoothing),
            following: !std::mem::take(&mut rested),
            // Everything since the controller was read.
            prepared: updating.elapsed(),
            look,
            count,
        };
        // Waits for the frame before to be done with, which paces the loop at
        // the refresh rate.
        if sender.show(frame).is_err() {
            return Err(sender.stop().err().unwrap_or_default());
        }
        if redraw == Redraw::Ambient {
            std::thread::sleep(AMBIENT_SLEEP);
            rested = true;
        }
    }
}

fn run() {
    BootLog::create().line("Flux started");
    std::panic::set_hook(Box::new(|info| BootLog::append().line(&format!("panic: {info}"))));
    // Running out of memory ends the program without a panic.
    std::alloc::set_alloc_error_hook(|layout| {
        let left = console::memory().unwrap_or_default();
        BootLog::append().line(&format!("out of memory: {} bytes could not be had; {left}", layout.size()));
    });
    if let Some(memory) = console::memory() {
        BootLog::append().line(&format!("memory: {memory}"));
    }
    let ran = std::thread::Builder::new()
        .stack_size(STACK)
        // The display and GPU are gone by the time anything is started, and
        // starting it takes more stack than the first thread may have.
        .spawn(|| dashboard().map(Leave::go))
        .map_err(|e| format!("thread: {e}"))
        .and_then(|thread| thread.join().map_err(|_| "the dashboard stopped unexpectedly".to_string())?);
    if let Err(error) = ran {
        BootLog::append().line(&error);
    }
}
