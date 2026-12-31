//! The first start's screens, in Prism's manner whatever theme is chosen:
//! night lit by the accent colour, large type, glass rows, and everything
//! arriving rather than appearing.

use std::f32::consts::TAU;

use crate::app::{HEIGHT, Model, WIDTH};
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::config::ThemeKind;
use crate::setup::{Extra, Kind, Setup, Stage, State, Xbox};
use crate::theme::{self, Key, Palette};

const MIDDLE: f32 = WIDTH / 2.0;
/// The rows of what may be added, and of what is being done.
const ROW_WIDTH: f32 = 900.0;
const ROW_LEFT: f32 = (WIDTH - ROW_WIDTH) / 2.0;
const ROW: f32 = 96.0;
const PITCH: f32 = 108.0;
const GOOD: Color = Color::rgb(0x4ecb71);
const BAD: Color = Color::rgb(0xe8604c);

fn white(alpha: f32) -> Color {
    Color::WHITE.alpha(alpha)
}

/// From 0 to 1 over `length` seconds after `delay`, slowing as it arrives.
fn eased(since: f32, delay: f32, length: f32) -> f32 {
    let t = ((since - delay) / length).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Draws with everything rising into place and fading in, `delay` seconds
/// after the stage began.
fn rise(canvas: &mut Canvas, since: f32, delay: f32, draw: impl FnOnce(&mut Canvas, f32)) {
    let arrived = eased(since, delay, 0.5);
    if arrived <= 0.0 {
        return;
    }
    let before = canvas.opacity;
    canvas.opacity = before * arrived;
    draw(canvas, (1.0 - arrived) * 26.0);
    canvas.opacity = before;
}

/// A stretch of a ring, from `from` to `to` as shares of the whole, clockwise
/// from the top.
fn arc(canvas: &mut Canvas, cx: f32, cy: f32, radius: f32, width: f32, from: f32, to: f32, color: Color) {
    let steps = ((to - from) * 64.0).ceil().max(0.0) as usize;
    let at = |share: f32, radius: f32| {
        let (sin, cos) = (share * TAU).sin_cos();
        [cx + sin * radius, cy - cos * radius]
    };
    for step in 0..steps {
        let a = from + (to - from) * step as f32 / steps as f32;
        let b = from + (to - from) * (step + 1) as f32 / steps as f32;
        let inner = radius - width;
        canvas.quad([at(a, radius), at(b, radius), at(b, inner), at(a, inner)], [color; 4]);
    }
}

/// A thick line with round ends, drawn as far as `share` along it.
fn stroke(canvas: &mut Canvas, a: [f32; 2], b: [f32; 2], width: f32, share: f32, color: Color) {
    if share <= 0.0 {
        return;
    }
    let end = [a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share];
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length = (dx * dx + dy * dy).sqrt().max(0.001);
    let (nx, ny) = (-dy / length * width / 2.0, dx / length * width / 2.0);
    canvas.quad([[a[0] + nx, a[1] + ny], [end[0] + nx, end[1] + ny], [end[0] - nx, end[1] - ny], [a[0] - nx, a[1] - ny]], [color; 4]);
    canvas.circle(a[0], a[1], width / 2.0, color);
    canvas.circle(end[0], end[1], width / 2.0, color);
}

/// A tick that draws itself, `size` across.
fn tick(canvas: &mut Canvas, cx: f32, cy: f32, size: f32, share: f32, color: Color) {
    let start = [cx - size * 0.36, cy + size * 0.02];
    let turn = [cx - size * 0.10, cy + size * 0.28];
    let end = [cx + size * 0.38, cy - size * 0.24];
    let width = size * 0.13;
    stroke(canvas, start, turn, width, (share / 0.4).min(1.0), color);
    stroke(canvas, turn, end, width, ((share - 0.4) / 0.6).clamp(0.0, 1.0), color);
}

/// Night, lit from a few places that drift.
fn background(canvas: &mut Canvas, palette: Palette, time: f32) {
    let night = Color::rgb(0x07080d);
    canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, HEIGHT), night.mix(palette.dark, 0.5), night);
    let drift = |speed: f32, phase: f32, reach: f32| (time * speed + phase).sin() * reach;
    canvas.glow(250.0 + drift(0.23, 0.0, 130.0), 150.0 + drift(0.17, 1.0, 70.0), 900.0, 700.0, palette.base.alpha(0.34));
    canvas.glow(1080.0 + drift(0.19, 2.0, 150.0), 560.0 + drift(0.27, 3.0, 80.0), 1000.0, 760.0, palette.light.alpha(0.17));
    canvas.glow(760.0 + drift(0.13, 4.0, 260.0), 40.0 + drift(0.31, 5.0, 50.0), 700.0, 420.0, palette.base.mix(palette.light, 0.5).alpha(0.16));
    // Motes rising slowly.
    for n in 0..22u32 {
        let seed = n as f32 * 0.618_034;
        let x = (seed.fract() * WIDTH) + drift(0.4, n as f32, 14.0);
        let y = HEIGHT + 20.0 - ((time * (9.0 + (n % 5) as f32 * 4.0) + seed * 2400.0) % (HEIGHT + 40.0));
        let size = 2.0 + (n % 3) as f32 * 1.5;
        canvas.circle(x, y, size, white(0.05 + 0.04 * (n % 4) as f32));
    }
}

/// Where in setup this is, along the top.
fn steps(canvas: &mut Canvas, palette: Palette, stage: Stage, since: f32) {
    let place = match stage {
        Stage::Welcome => return,
        Stage::Dashboard => 0,
        Stage::Extras => 1,
        Stage::Working | Stage::Done => 2,
    };
    let mut x = MIDDLE - 60.0;
    for n in 0..3 {
        // The step's own dot stretches into a pill.
        let width = if n == place {
            10.0 + 34.0 * eased(since, 0.0, 0.4)
        } else if n + 1 == place {
            10.0 + 34.0 * (1.0 - eased(since, 0.0, 0.4))
        } else {
            10.0
        };
        let color = if n <= place { palette.light } else { white(0.22) };
        canvas.round_rect(Rect::new(x, 46.0, width, 10.0), 5.0, color);
        x += width + 12.0;
    }
}

/// A button the A button presses, glowing while it is the one in hand.
fn button(canvas: &mut Canvas, palette: Palette, cx: f32, cy: f32, label: &str, held: bool, time: f32) {
    let width = canvas.measure(Face::Heading, label) + 112.0;
    let rect = Rect::centered(cx, cy, width, 62.0);
    if held {
        let pulse = 0.5 + 0.5 * (time * 2.4).sin();
        canvas.glow(cx, cy, width * 1.7, 170.0, palette.light.alpha(0.20 + 0.14 * pulse));
        canvas.shadow(rect.offset(0.0, 8.0), 31.0, 26.0, 0.45);
        canvas.round_gradient(rect, 31.0, palette.light, palette.base);
    } else {
        canvas.round_rect(rect, 31.0, white(0.10));
    }
    let badge = rect.x + 34.0;
    canvas.circle(badge, cy, 15.0, white(if held { 0.95 } else { 0.30 }));
    canvas.letter(badge, cy, Face::Label, if held { palette.dark } else { Color::WHITE }, 'A');
    canvas.text(badge + 30.0, cy - 17.0, Face::Heading, Color::WHITE, label);
}

fn title(canvas: &mut Canvas, since: f32, heading: &str, under: &str) {
    rise(canvas, since, 0.0, |canvas, drop| canvas.text_center(MIDDLE, 92.0 + drop, Face::Display, Color::WHITE, heading));
    rise(canvas, since, 0.08, |canvas, drop| canvas.text_center(MIDDLE, 176.0 + drop, Face::Body, white(0.66), under));
}

/// Flux's own letter, its three strokes drawn one after another.
fn mark(canvas: &mut Canvas, cx: f32, cy: f32, size: f32, since: f32) {
    let at = |x: f32, y: f32| [cx + x * size, cy + y * size];
    let strokes = [(at(-22.0, 38.0), at(-22.0, -38.0)), (at(-22.0, -38.0), at(29.0, -38.0)), (at(-22.0, -2.0), at(17.0, -2.0))];
    for (n, (from, to)) in strokes.into_iter().enumerate() {
        stroke(canvas, from, to, 19.0 * size, eased(since, 0.25 + n as f32 * 0.22, 0.4), Color::WHITE);
    }
}

fn welcome(canvas: &mut Canvas, palette: Palette, setup: &Setup) {
    let (since, time) = (setup.since, setup.time);
    let (cx, cy) = (MIDDLE, 222.0);
    // Rings going out from the mark, one after another.
    for n in 0..3 {
        let share = (time * 0.32 + n as f32 / 3.0).fract();
        let radius = 80.0 + share * 190.0;
        let alpha = (1.0 - share).powi(2) * 0.38 * eased(since, 0.3, 1.0);
        canvas.round_frame(Rect::centered(cx, cy, radius * 2.0, radius * 2.0), radius, 2.0, palette.light.alpha(alpha));
    }
    // The mark swells into being, a little past its size and back.
    let t = (since / 0.7).clamp(0.0, 1.0);
    let size = 1.0 + 2.2 * (t - 1.0).powi(3) + 1.2 * (t - 1.0).powi(2);
    canvas.glow(cx, cy, 420.0, 420.0, palette.light.alpha(0.42 * t));
    if size > 0.05 {
        let disc = Rect::centered(cx, cy, 148.0 * size, 148.0 * size);
        canvas.shadow(disc.offset(0.0, 10.0), disc.w / 2.0, 30.0, 0.35);
        canvas.round_gradient(disc, disc.w / 2.0, palette.light, palette.base.mix(palette.dark, 0.35));
        mark(canvas, cx, cy, size, since);
    }
    // The name, a letter after another.
    let heading = "Welcome to Flux";
    let mut x = MIDDLE - canvas.measure(Face::Hero, heading) / 2.0;
    for (at, letter) in heading.chars().enumerate() {
        let text = letter.to_string();
        let width = canvas.measure(Face::Hero, &text);
        rise(canvas, since, 0.35 + at as f32 * 0.035, |canvas, drop| {
            canvas.text(x, 354.0 + drop, Face::Hero, Color::WHITE, &text);
        });
        x += width;
    }
    rise(canvas, since, 1.0, |canvas, drop| canvas.text_center(MIDDLE, 436.0 + drop, Face::Light, white(0.72), "A few choices, and your console is ready."));
    rise(canvas, since, 1.25, |canvas, drop| button(canvas, palette, MIDDLE, 548.0 + drop, "Get started", true, time));
    rise(canvas, since, 1.4, |canvas, _| theme::legend(canvas, 64.0, 670.0, white(0.6), &[(Key::B, "Skip setup")]));
}

/// The name of what a path starts, as `Aurora` of `Hdd:\Aurora\Aurora.xex`.
fn program(path: &str) -> &str {
    let file = path.rsplit('\\').next().unwrap_or(path);
    let name = file.rsplit_once('.').map_or(file, |(name, _)| name);
    let folder = path.rsplit('\\').nth(1).filter(|folder| !folder.ends_with(':'));
    if name.eq_ignore_ascii_case("default") { folder.unwrap_or(name) } else { name }
}

fn dashboard(canvas: &mut Canvas, palette: Palette, setup: &Setup) {
    let (since, time) = (setup.since, setup.time);
    title(canvas, since, "Start with Flux?", "When the console turns on, and when you leave a game.");
    if !setup.can_take_over() {
        rise(canvas, since, 0.16, |canvas, drop| {
            let panel = Rect::new(ROW_LEFT, 258.0 + drop, ROW_WIDTH, 210.0);
            canvas.round_rect(panel, 24.0, white(0.07));
            canvas.icon(Icon::Info, MIDDLE, panel.y + 58.0, 56.0, palette.light);
            canvas.text_center(MIDDLE, panel.y + 104.0, Face::Heading, Color::WHITE, "Flux can't change that here");
            canvas.text_center(MIDDLE, panel.y + 148.0, Face::Body, white(0.66), "It takes DashLaunch running, and Flux on the hard drive or a USB drive.");
        });
        rise(canvas, since, 0.3, |canvas, drop| button(canvas, palette, MIDDLE, 562.0 + drop, "Continue", true, time));
        rise(canvas, since, 0.4, |canvas, _| theme::legend(canvas, 64.0, 670.0, white(0.6), &[(Key::B, "Back")]));
        return;
    }
    let keep = if setup.is_flux {
        "Go back to what started before Flux."
    } else {
        "Flux stays an app you open when you want it."
    };
    let cards = [
        (Icon::Home, "Make Flux my dashboard", "The console starts straight into Flux."),
        (Icon::Grid, if setup.is_flux { "Stop starting with Flux" } else { "Keep it as an app" }, keep),
    ];
    for (at, (icon, name, about)) in cards.into_iter().enumerate() {
        // How much the cursor is on it, as it glides across.
        let held = (1.0 - (setup.slide.value - at as f32).abs()).clamp(0.0, 1.0);
        rise(canvas, since, 0.16 + at as f32 * 0.09, |canvas, drop| {
            let x = MIDDLE + if at == 0 { -440.0 } else { 20.0 };
            let card = Rect::new(x, 232.0 + drop, 420.0, 300.0).inset(-10.0 * held);
            canvas.shadow(card.offset(0.0, 14.0), 26.0, 34.0, 0.25 + 0.25 * held);
            canvas.glow(card.cx(), card.cy(), card.w * 1.5, card.h * 1.6, palette.light.alpha(0.20 * held));
            canvas.round_gradient(card, 26.0, white(0.07 + 0.07 * held), white(0.03 + 0.03 * held));
            canvas.round_frame(card, 26.0, 1.0 + 2.0 * held, palette.light.alpha(0.12 + 0.88 * held));
            canvas.circle(card.cx(), card.y + 88.0, 52.0, palette.base.alpha(0.30 + 0.55 * held));
            canvas.icon(icon, card.cx(), card.y + 88.0, 56.0, white(0.7 + 0.3 * held));
            canvas.text_center(card.cx(), card.y + 168.0, Face::Heading, white(0.7 + 0.3 * held), name);
            let lines = theme::wrap(canvas, Face::Body, about, card.w - 72.0, 2);
            for (line, text) in lines.iter().enumerate() {
                canvas.text_center(card.cx(), card.y + 214.0 + line as f32 * 30.0, Face::Body, white(0.45 + 0.25 * held), text);
            }
        });
    }
    let now = match &setup.current {
        _ if setup.is_flux => "Flux is what the console starts with now.".to_string(),
        Some(path) => format!("Now the console starts with {}.", program(path)),
        None => "Now the console starts with its own dashboard.".to_string(),
    };
    if let Some(path) = setup.way_back() {
        let way = format!("Choose Flux, and holding X as the console starts still opens {}.", program(path));
        rise(canvas, since, 0.38, |canvas, drop| canvas.text_center(MIDDLE, 602.0 + drop, Face::Small, white(0.45), &way));
    }
    rise(canvas, since, 0.34, |canvas, drop| canvas.text_center(MIDDLE, 570.0 + drop, Face::Body, white(0.55), &now));
    rise(canvas, since, 0.4, |canvas, _| theme::legend(canvas, 64.0, 670.0, white(0.6), &[(Key::A, "Choose"), (Key::B, "Back")]));
}

fn icon_of(kind: Kind) -> Icon {
    match kind {
        Kind::Dashboard => Icon::Home,
        Kind::Partition => Icon::Hdd,
        Kind::Emulator => Icon::Classic,
        Kind::Indie => Icon::Arcade,
    }
}

/// What a row offers, and what is said of it when there is nothing to do.
fn about(setup: &Setup, extra: Extra) -> (&'static str, &'static str, &'static str) {
    let none = if setup.console.hard_drive.is_none() { "Needs a hard drive" } else { "" };
    match extra.kind {
        Kind::Partition => {
            let state = if setup.xbox == Xbox::NoDrive { "Needs a hard drive" } else { "Already there" };
            ("Original Xbox partition", "Room on the hard drive for the emulator. Only ever made where there is none.", state)
        }
        Kind::Emulator => {
            let what = if setup.xbox == Xbox::Retail {
                "You have Microsoft's. The community's plays many more games. 40 MB"
            } else {
                "Plays Original Xbox games. The community's, from ConsoleMods. 40 MB"
            };
            let state = if setup.xbox == Xbox::Ready { "Installed" } else if setup.xbox == Xbox::NoDrive { "Needs a hard drive" } else { "Not available" };
            ("Original Xbox emulator", what, state)
        }
        _ => {
            let state = if setup.indie { "Installed" } else { none };
            ("Indie games update", "Indie games won't start without it. 28 MB, from XboxUnity", state)
        }
    }
}

fn row(at: usize, drop: f32) -> Rect {
    Rect::new(ROW_LEFT, 228.0 + at as f32 * PITCH + drop, ROW_WIDTH, ROW)
}

fn extras(canvas: &mut Canvas, palette: Palette, setup: &Setup) {
    let (since, time) = (setup.since, setup.time);
    title(canvas, since, "Anything missing?", "What a console that never went on Xbox Live lacks for older and indie games.");
    for (at, &extra) in setup.extras.iter().enumerate() {
        let held = (1.0 - (setup.slide.value - at as f32).abs()).clamp(0.0, 1.0);
        let on = setup.knobs[at].value;
        let (name, what, state) = about(setup, extra);
        rise(canvas, since, 0.16 + at as f32 * 0.08, |canvas, drop| {
            let rect = row(at, drop).inset(-6.0 * held);
            canvas.shadow(rect.offset(0.0, 8.0), 20.0, 22.0, 0.20 + 0.20 * held);
            canvas.round_rect(rect, 20.0, white(0.05 + 0.08 * held));
            canvas.round_frame(rect, 20.0, 1.0 + held, palette.light.alpha(0.08 + 0.82 * held));
            let cy = rect.cy();
            canvas.circle(rect.x + 56.0, cy, 30.0, palette.base.alpha(0.25 + 0.45 * on.max(held * 0.5)));
            canvas.icon(icon_of(extra.kind), rect.x + 56.0, cy, 34.0, white(0.9));
            canvas.text(rect.x + 110.0, cy - 34.0, Face::Heading, white(if extra.open { 1.0 } else { 0.6 }), name);
            canvas.text(rect.x + 110.0, cy + 6.0, Face::Small, white(0.55), what);
            if extra.open {
                let track = Rect::new(rect.right() - 98.0, cy - 17.0, 66.0, 34.0);
                canvas.round_rect(track, 17.0, white(0.16).mix(palette.light, on));
                let knob = track.x + 17.0 + 32.0 * on;
                canvas.shadow(Rect::centered(knob, cy + 2.0, 26.0, 26.0), 13.0, 6.0, 0.4);
                canvas.circle(knob, cy, 13.0, Color::WHITE);
            } else {
                let width = canvas.measure(Face::Label, state);
                canvas.text_right(rect.right() - 32.0, cy - 11.0, Face::Label, white(0.6), state);
                if matches!(state, "Installed" | "Already there") {
                    tick(canvas, rect.right() - 58.0 - width, cy, 24.0, 1.0, GOOD);
                }
            }
        });
    }
    let held = setup.at == setup.extras.len();
    let label = if setup.plan().is_empty() { "Continue" } else { "Set it up" };
    rise(canvas, since, 0.42, |canvas, drop| button(canvas, palette, MIDDLE, 594.0 + drop, label, held, time));
    let choose = if held { "Choose" } else { "On or off" };
    rise(canvas, since, 0.46, |canvas, _| theme::legend(canvas, 64.0, 670.0, white(0.6), &[(Key::A, choose), (Key::B, "Back"), (Key::Start, "Go ahead")]));
}

fn task_name(kind: Kind, take_over: bool) -> &'static str {
    match kind {
        Kind::Dashboard if take_over => "Starting with Flux",
        Kind::Dashboard => "Putting your old start back",
        Kind::Partition => "Original Xbox partition",
        Kind::Emulator => "Original Xbox emulator",
        Kind::Indie => "Indie games update",
    }
}

fn working(canvas: &mut Canvas, palette: Palette, setup: &Setup) {
    let (since, time) = (setup.since, setup.time);
    title(canvas, since, "Setting up", "Leave the console on. This takes a minute or two.");
    for (at, task) in setup.tasks.iter().enumerate() {
        rise(canvas, since, 0.12 + at as f32 * 0.07, |canvas, drop| {
            let rect = Rect::new(ROW_LEFT, 224.0 + at as f32 * 92.0 + drop, ROW_WIDTH, 80.0);
            let busy = matches!(task.state, State::Working(_));
            canvas.round_rect(rect, 18.0, white(if busy { 0.10 } else { 0.05 }));
            let (cx, cy) = (rect.x + 48.0, rect.cy());
            arc(canvas, cx, cy, 24.0, 4.0, 0.0, 1.0, white(0.12));
            match &task.state {
                State::Working(share) => {
                    // A sweep that goes round until there is a share to show.
                    let (from, length) = if *share > 0.0 { (0.0, *share) } else { ((time * 0.9).fract(), 0.22) };
                    arc(canvas, cx, cy, 24.0, 4.0, from, from + length, palette.light);
                    canvas.icon(icon_of(task.kind), cx, cy, 24.0, Color::WHITE);
                }
                State::Done(_) => {
                    arc(canvas, cx, cy, 24.0, 4.0, 0.0, 1.0, GOOD);
                    tick(canvas, cx, cy, 30.0, 1.0, GOOD);
                }
                State::Failed(_) => {
                    arc(canvas, cx, cy, 24.0, 4.0, 0.0, 1.0, BAD);
                    stroke(canvas, [cx - 8.0, cy - 8.0], [cx + 8.0, cy + 8.0], 4.0, 1.0, BAD);
                    stroke(canvas, [cx + 8.0, cy - 8.0], [cx - 8.0, cy + 8.0], 4.0, 1.0, BAD);
                }
                State::Waiting => canvas.icon(icon_of(task.kind), cx, cy, 24.0, white(0.4)),
            }
            let lit = if matches!(task.state, State::Waiting) { 0.5 } else { 1.0 };
            canvas.text(rect.x + 96.0, cy - 28.0, Face::Heading, white(lit), task_name(task.kind, setup.take_over));
            match &task.state {
                State::Working(share) => {
                    let bar = Rect::new(rect.x + 96.0, cy + 14.0, ROW_WIDTH - 196.0, 8.0);
                    canvas.round_rect(bar, 4.0, white(0.14));
                    if *share > 0.0 {
                        canvas.round_rect(Rect::new(bar.x, bar.y, (bar.w * share).max(8.0), bar.h), 4.0, palette.light);
                        canvas.text_right(rect.right() - 28.0, cy + 6.0, Face::Label, white(0.8), &format!("{}%", (share * 100.0) as u32));
                    }
                }
                State::Waiting => drop_line(canvas, rect, "Waiting", white(0.4)),
                State::Done(note) => drop_line(canvas, rect, note, white(0.6)),
                State::Failed(why) => drop_line(canvas, rect, why, BAD),
            }
        });
    }
    rise(canvas, since, 0.4, |canvas, _| theme::legend(canvas, 64.0, 670.0, white(0.6), &[(Key::B, "Carry on in the background")]));
}

/// The line under a row's name, cut to fit.
fn drop_line(canvas: &mut Canvas, rect: Rect, text: &str, color: Color) {
    let line = theme::wrap(canvas, Face::Small, text, ROW_WIDTH - 130.0, 1);
    canvas.text(rect.x + 96.0, rect.cy() + 6.0, Face::Small, color, line.first().map_or("", String::as_str));
}

fn done(canvas: &mut Canvas, palette: Palette, setup: &Setup) {
    let (since, time) = (setup.since, setup.time);
    let failed: Vec<_> = setup.tasks.iter().filter_map(|task| match &task.state {
        State::Failed(why) => Some((task.kind, why.as_str())),
        _ => None,
    }).collect();
    let good = failed.is_empty();
    let color = if good { GOOD } else { palette.light };
    let (cx, cy) = (MIDDLE, 196.0);
    // The ring closes, then the tick draws itself inside it.
    canvas.glow(cx, cy, 440.0, 440.0, color.alpha(0.30 * eased(since, 0.5, 0.8)));
    canvas.circle(cx, cy, 70.0 * eased(since, 0.45, 0.4), color.alpha(0.16));
    arc(canvas, cx, cy, 80.0, 8.0, 0.0, eased(since, 0.0, 0.7), color);
    let drawn = ((since - 0.55) / 0.45).clamp(0.0, 1.0);
    if good {
        tick(canvas, cx, cy, 92.0, drawn, Color::WHITE);
    } else {
        stroke(canvas, [cx, cy - 34.0], [cx, cy + 8.0], 12.0, drawn, Color::WHITE);
        if drawn >= 1.0 {
            canvas.circle(cx, cy + 34.0, 7.0, Color::WHITE);
        }
    }
    // A burst as the tick lands.
    let burst = ((since - 0.95) / 0.9).clamp(0.0, 1.0);
    if burst > 0.0 && burst < 1.0 {
        for n in 0..14 {
            let angle = n as f32 / 14.0 * TAU + 0.2;
            let reach = 96.0 + eased(burst, 0.0, 1.0) * (60.0 + (n % 3) as f32 * 26.0);
            let tint = if n % 2 == 0 { color } else { palette.light };
            canvas.circle(cx + angle.sin() * reach, cy - angle.cos() * reach, 5.0 * (1.0 - burst), tint.alpha(1.0 - burst));
        }
    }
    let heading = if good { "You're all set" } else { "Nearly there" };
    rise(canvas, since, 0.6, |canvas, drop| canvas.text_center(MIDDLE, 312.0 + drop, Face::Hero, Color::WHITE, heading));
    // What was done, a line each: what failed first.
    let mut lines: Vec<(bool, &str, &str)> = failed.iter().map(|&(kind, why)| (false, task_name(kind, setup.take_over), why)).collect();
    for task in &setup.tasks {
        if let State::Done(note) = &task.state {
            lines.push((true, task_name(task.kind, setup.take_over), note));
        }
    }
    lines.truncate(4);
    let tall = lines.len() as f32 * 38.0;
    if !lines.is_empty() {
        rise(canvas, since, 0.75, |canvas, drop| canvas.round_rect(Rect::new(ROW_LEFT, 398.0 + drop, ROW_WIDTH, tall + 8.0), 18.0, white(0.05)));
    }
    for (at, &(ok, name, note)) in lines.iter().enumerate() {
        rise(canvas, since, 0.75 + at as f32 * 0.07, |canvas, drop| {
            let cy = 421.0 + at as f32 * 38.0 + drop;
            let cx = ROW_LEFT + 34.0;
            if ok {
                tick(canvas, cx, cy, 24.0, 1.0, GOOD);
            } else {
                stroke(canvas, [cx - 7.0, cy - 7.0], [cx + 7.0, cy + 7.0], 3.5, 1.0, BAD);
                stroke(canvas, [cx + 7.0, cy - 7.0], [cx - 7.0, cy + 7.0], 3.5, 1.0, BAD);
            }
            let across = canvas.text_mid(ROW_LEFT + 64.0, cy, Face::Body, Color::WHITE, name);
            let line = theme::wrap(canvas, Face::Small, note, ROW_WIDTH - 112.0 - across, 1);
            canvas.text_mid_right(ROW_LEFT + ROW_WIDTH - 24.0, cy, Face::Small, if ok { white(0.6) } else { BAD }, line.first().map_or("", String::as_str));
        });
    }
    let after = if !good {
        Some("Settings, Set up this console, tries again.")
    } else {
        setup.tasks.is_empty().then_some("Nothing needed changing.")
    };
    // Under a list and a word on it, the button moves down to make room.
    let button_y = if after.is_some() && !lines.is_empty() { 642.0 } else { 610.0 };
    if let Some(after) = after {
        let y = if lines.is_empty() { 420.0 } else { 414.0 + tall };
        rise(canvas, since, 1.0, |canvas, drop| canvas.text_center(MIDDLE, y + drop, Face::Body, white(0.6), after));
    }
    rise(canvas, since, 1.1, |canvas, drop| button(canvas, palette, MIDDLE, button_y + drop, "Start using Flux", true, time));
}

pub fn draw(canvas: &mut Canvas, model: &Model, setup: &Setup) {
    let palette = theme::palette(ThemeKind::Prism, model.config.accent);
    background(canvas, palette, setup.time);
    steps(canvas, palette, setup.stage, setup.since);
    match setup.stage {
        Stage::Welcome => welcome(canvas, palette, setup),
        Stage::Dashboard => dashboard(canvas, palette, setup),
        Stage::Extras => extras(canvas, palette, setup),
        Stage::Working => working(canvas, palette, setup),
        Stage::Done => done(canvas, palette, setup),
    }
}
