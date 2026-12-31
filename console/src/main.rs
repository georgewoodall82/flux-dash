//! Flux on the console.

#![no_main]
#![feature(alloc_error_hook)]
#![feature(xbox360_ext)]

mod avatar;
mod bootlog;
mod console;
mod opening;
mod presenter;
mod profile;
mod scaler_data;
mod sender;
mod trainer;

use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use flux_core::config::Config;
use flux_core::platform::Platform;
use flux_core::splash::{self, Splash};
use flux_core::{App, Redraw};
use xbox360_draw::draw::{DrawList, DrawState, Rgba8, Vertex};
use xbox360::sys::mmio::GpuRegisters;
use xbox360::sys::xboxkrnl::{self, DisplayInformation};
use xbox360_gpu::{Gpu, QuadSplit};
use xbox360_gpu::Samples;
use xbox360_video::{Display, FrameView};

use crate::bootlog::BootLog;
use crate::console::{Console, Leave};
use crate::opening::Opening;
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
/// How long the splash stays for the pictures, once the drives have been
/// looked through: a slow drive must not keep the dashboard back.
const PICTURES_WAITED: Duration = Duration::from_secs(1);
/// Between one look for pictures that have been read and the next.
const PICTURE_SLEEP: Duration = Duration::from_millis(4);
/// How long the GPU may take over the first frame before it counts as stopped.
const FIRST_FRAME_LIMIT: Duration = Duration::from_secs(5);

extern "C" fn main(_context: u32) -> u32 {
    run();
    xbox360::title::terminate()
}

xbox360::sys::bridged!(#[unsafe(no_mangle)] pub _start, main);

/// Writes lines to `boot.log` in one go: each write made to stick takes some
/// hundredths of a second, which the screen would wait for.
fn log_all(log: &mut BootLog, lines: &[String]) {
    log.lines(&lines.iter().map(|line| bootlog::stamped(line)).collect::<Vec<_>>());
    log.flush();
}

/// What the kernel says about the screen: the output mode, and the surface and
/// window it keeps for it.
fn screen_lines(when: &str) -> [String; 2] {
    let mut mode = [0u32; 12];
    let mut information = DisplayInformation::new();
    // SAFETY: the blocks have the 0x30 and 0x58 bytes the kernel fills.
    unsafe {
        xboxkrnl::VdQueryVideoMode(mode.as_mut_ptr());
        xboxkrnl::VdGetCurrentDisplayInformation(information.as_mut_ptr());
    }
    // SAFETY: the block is 22 words of plain data.
    let words: [u32; 22] = unsafe { std::mem::transmute(information) };
    [format!("{when}: video mode {}", hex(&mode)), format!("{when}: display {}", hex(&words))]
}

fn hex(words: &[u32]) -> String {
    words.iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" ")
}

/// The registers that decide what the TV is sent, and three entries of the
/// colour lookup table: all zero there means a black screen.
fn register_lines(when: &str) -> [String; 4] {
    let registers = GpuRegisters::get();
    let read = |index: u16| registers.register(index).read();
    // D1CRTC control and blank, the graphics plane from enable to its end
    // corner, the scaler's enable, and the register D3D unblanks with.
    let crtc = [read(0x1820), read(0x1821)];
    let plane: [u32; 16] = std::array::from_fn(|offset| read(0x1840 + offset as u16));
    let scaler = format!("{when}: scaler enable {:x}, blank {:x}", read(0x1964), read(0x1e4e));
    let lut = [0u32, 128, 255].map(|entry| {
        // SAFETY: selects which table entry the next read returns.
        unsafe { registers.register(0x1922).write(entry) };
        read(0x1925)
    });
    [format!("{when}: crtc {}", hex(&crtc)), format!("{when}: plane {}", hex(&plane)), scaler, format!("{when}: lookup table {}", hex(&lut))]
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

/// Fills the screen with the colour the splash begins as, without the GPU
/// renderer.
fn start_screen(display: &mut Display) {
    let size = display.size();
    let night = splash::NIGHT.premultiplied();
    // Red in the low byte.
    let color = u32::from(night.red()) | u32::from(night.green()) << 8 | u32::from(night.blue()) << 16;
    let pixels = vec![color; size.width as usize * size.height as usize];
    if let Some(frame) = FrameView::new(&pixels, size, size.width) {
        display.present(frame);
        display.finish_flip();
    }
}

/// Left beside the dashboard by a console that could not draw at 1080p: with it
/// there, frames are 720p.
const KEPT_TO_720P: &str = "draw-at-720p.txt";

/// Has frames drawn at 720p from the next start.
fn give_up_full_resolution(log: &mut BootLog) {
    let kept = Path::new(console::HOME).join(KEPT_TO_720P);
    let why = "The graphics chip did not finish a 1080p frame. Delete this file to try 1080p again.\r\n";
    let saved = std::fs::File::create(kept).and_then(|mut file| {
        file.write_all(why.as_bytes())?;
        file.sync_all()
    });
    log.line(&format!("720p from the next start: {}", if saved.is_ok() { "saved" } else { "could not be saved" }));
}

/// Waits for the GPU to finish the first frame. A GPU that never does would
/// leave the dashboard waiting on it for ever.
fn check_first_frame(display: &mut Display, log: &mut BootLog, full: bool) {
    let sent = Instant::now();
    while !display.ring().pipeline_drained() {
        if sent.elapsed() > FIRST_FRAME_LIMIT {
            log.line("the GPU never finished the first frame; leaving");
            if full {
                give_up_full_resolution(log);
            }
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
    // All read before the display is touched.
    let mut before = screen_lines("before").to_vec();
    before.extend(register_lines("before"));
    log_all(&mut log, &before);
    let (width, height) = output_size();
    // Frames are as large as the output, up to 1080p.
    let kept_down = (width, height) == (1920, 1080) && Path::new(console::HOME).join(KEPT_TO_720P).exists();
    if kept_down {
        log.line(&format!("drawing at 720p because of {KEPT_TO_720P}"));
    }
    let full = (width, height) == (1920, 1080) && !kept_down;
    let scaler = scaler_data::for_output(width, height, full);
    log.line(&format!("opening the display for {width}x{height}, scaler {}", if scaler.is_some() { "ready" } else { "not known" }));
    let mut display = Display::new(scaler).map_err(|e| format!("display: {e}"))?;
    let size = display.size();
    log.line(&format!("display open, {}x{}", size.width, size.height));
    start_screen(&mut display);
    let mut gpu = Gpu::new().map_err(|e| format!("GPU: {e}"))?;
    let mut platform = Console::new();
    platform.full_resolution = size.height > 720;
    let mut splash = Splash::new(Config::load(&platform.home_dir()).accent);
    let mut list = DrawList::new();

    // The splash's first picture, which is the colour already there: a GPU
    // that cannot draw it ends the start here.
    splash.draw(&mut list, size.width, size.height, 0.0, 0.0);
    gpu.render(&mut display, &list).map_err(|e| format!("frame: {e}"))?;
    log.line("first frame sent to the GPU");
    check_first_frame(&mut display, &mut log, full);
    let mut after = screen_lines("after").to_vec();
    after.extend(register_lines("after"));
    if let Some(took) = display.takeover() {
        let previous = took.previous;
        after.push(format!("scaler: {} dwords", took.scaler_dwords));
        after.push(format!("held picture: {:#x} {:#x} {:#x} {:#x}", took.kept, previous[0], previous[1], previous[2]));
    }
    log_all(&mut log, &after);
    // Twice if need be: an emulator may skip the first draw of a new kind.
    let split = quad_split(&mut display, &mut gpu, &mut log).or_else(|| quad_split(&mut display, &mut gpu, &mut log));
    gpu.set_quads(split);
    display.set_system_scalers(scaler_data::for_menus(width, height, full));

    // From here the frames go out from another core: the splash's, while this
    // one reads all that the dashboard needs.
    let (mut textures, renderer) = gpu.split();
    let opening = Opening::start(display, renderer, splash, console::to_sender_core, STACK).map_err(|e| format!("splash thread: {e}"))?;
    log.line("splash up; reading settings and artwork");
    let mut app = App::new(platform, &mut textures);
    app.smoothed = app.model.config.smoothing > 1;
    let mut scanned_at = None;
    loop {
        if let Some(volume) = app.model.scanning.as_ref().and_then(|(_, pending)| pending.last()) {
            let line = format!("scanning {}", volume.name);
            app.platform.note(&line);
        }
        app.load(&mut textures);
        if app.model.scanning.is_none() {
            // Asks for the pictures that are on the screen.
            app.draw(&mut list, size.width, size.height);
            let since: &Instant = scanned_at.get_or_insert_with(Instant::now);
            if !app.is_busy() || since.elapsed() > PICTURES_WAITED {
                break;
            }
            std::thread::sleep(PICTURE_SLEEP);
        }
    }
    let began = opening.began;
    let ended = opening.stop()?;
    app.platform.note(&format!("loaded, the splash up for {} ms", began.elapsed().as_millis()));
    if let Some(rate) = ended.rate {
        app.platform.note(&format!("{}p splash: {rate}", size.height));
    }
    let mut sender = Sender::start(ended.display, ended.renderer, Presenter::new(), console::to_sender_core, STACK).map_err(|e| format!("sending thread: {e}"))?;
    // The splash, while it gives way to the dashboard, and since when.
    let mut splash = Some((ended.splash, Instant::now()));
    // Lists that have been sent, to draw over.
    let mut spares: Vec<DrawList> = Vec::new();
    // While a menu is up: since when, the seconds noted and the frames sent.
    let mut menu_since = (Instant::now(), 0, 0u32);
    // The first picture of the dashboard has the whole splash over it.
    if let Some((splash, _)) = &mut splash {
        splash.draw(&mut list, size.width, size.height, began.elapsed().as_secs_f32(), 0.0);
    }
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
                log_all(&mut log, &register_lines("shown"));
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
            let armed = app.platform.trainer.take();
            let home = app.platform.home_dir();
            drop(app);
            drop(textures);
            drop(renderer);
            log.line("leaving: closing the display");
            drop(display);
            log.line("leaving: the display is closed");
            // Last of all: it gives up on a title that is not its game.
            if let Some((path, cheats, menu)) = armed
                && let Err(why) = trainer::start(&mut log, &home, &path, cheats, menu)
            {
                log.line(&format!("trainer: not started, {why}"));
            }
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
        // The splash leaves whether or not anything under it moves.
        let redraw = if splash.is_some() { Redraw::Yes } else { redraw };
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
            if let Some((over, since)) = &mut splash {
                let leaving = since.elapsed().as_secs_f32() / splash::LEAVING;
                over.draw(&mut list, size.width, size.height, began.elapsed().as_secs_f32(), leaving);
                // The last of these frames had nothing of it.
                if leaving >= 1.0 {
                    splash = None;
                }
            }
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
