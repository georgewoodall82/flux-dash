//! How far a game being downloaded has got: on its cover, and as the bar each
//! theme has for it.

use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::coming::{Coming, Stage};
use crate::config::ThemeKind;
use crate::library::Game;

/// The kind of bar the theme in use has, and its light and middle colours.
#[derive(Clone, Copy)]
pub struct Look {
    pub theme: ThemeKind,
    pub light: Color,
    pub base: Color,
}

impl Look {
    pub fn new(theme: ThemeKind, accent: u8, palette: super::Palette) -> Self {
        // The Blades are grey by themselves, and their bars were green.
        let palette = if theme == ThemeKind::Blades && accent == 0 { super::palette(ThemeKind::Nxe, 0) } else { palette };
        Self { theme, light: palette.light, base: palette.base }
    }
}

/// What stands still is not in the colour of what moves.
const STILL: [u32; 2] = [0xd5dbe1, 0x8d969f];
const STOPPED: [u32; 2] = [0xffc869, 0xe08a1c];

fn inks(look: Look, coming: &Coming) -> [Color; 2] {
    match coming.stage {
        Stage::Stopped => STOPPED.map(Color::rgb),
        Stage::Waiting(_) | Stage::SignIn => STILL.map(Color::rgb),
        _ => [look.light, look.base],
    }
}

/// The colour of the words saying how it goes.
pub fn ink(canvas: &Canvas, coming: &Coming) -> Color {
    inks(canvas.progress, coming)[0].mix(Color::WHITE, 0.45)
}

/// The sign for one that is not moving.
pub fn sign(coming: &Coming) -> Option<Icon> {
    match coming.stage {
        Stage::Waiting(_) => Some(Icon::Clock),
        Stage::SignIn => Some(Icon::Person),
        Stage::Stopped => Some(Icon::Refresh),
        Stage::Starting | Stage::Downloading | Stage::Installing => None,
    }
}

/// The bar, as the theme has it, in `track`. Where a game is unpacked or
/// converted as it comes, what has come is fainter than what that has been
/// through.
pub fn bar(canvas: &mut Canvas, track: Rect, coming: &Coming) {
    let look = canvas.progress;
    let [light, base] = inks(look, coming);
    let whole = coming.bar().clamp(0.0, 1.0);
    let solid = if coming.stage == Stage::Installing { whole } else { coming.beside.clamp(0.0, whole) };
    // Never narrower than its ends are round.
    let part = |inside: Rect, fraction: f32| Rect { w: (inside.w * fraction).max(inside.h.min(inside.w)), ..inside };
    match look.theme {
        ThemeKind::Prism => {
            let radius = track.h / 2.0;
            canvas.round_rect(track, radius, Color::WHITE.alpha(0.20));
            if whole > solid {
                canvas.round_rect(part(track, whole), radius, light.alpha(0.40));
            }
            if solid > 0.0 {
                canvas.round_rect(part(track, solid), radius, light);
            }
        }
        ThemeKind::Coverflow => {
            // A tube of glass, filled.
            let radius = track.h / 2.0;
            canvas.round_gradient(track, radius, Color::BLACK.alpha(0.75), Color::rgb(0x2a2f38).alpha(0.75));
            let inside = track.inset((track.h * 0.14).min(1.5));
            for (fraction, strength) in [(whole, 0.40), (solid, 1.0)] {
                if fraction > 0.0 {
                    let filled = part(inside, fraction);
                    canvas.round_gradient(filled, filled.h / 2.0, light.alpha(strength), base.alpha(strength));
                }
            }
            if whole > 0.0 {
                let shine = part(inside, whole);
                canvas.round_rect(Rect::new(shine.x + 1.0, shine.y + shine.h * 0.08, (shine.w - 2.0).max(0.0), shine.h * 0.38), shine.h * 0.19, Color::WHITE.alpha(0.38));
            }
            canvas.round_frame(track, radius, 1.0, Color::WHITE.alpha(0.30));
        }
        ThemeKind::Nxe => {
            // Glossy, as all of it is, in a white rim.
            let radius = (track.h * 0.28).min(4.0);
            canvas.round_rect(track, radius, Color::rgb(0xf4f6f7).alpha(0.92));
            let hollow = track.inset((track.h * 0.12).min(1.5));
            canvas.round_gradient(hollow, radius * 0.7, Color::rgb(0x39424a), Color::rgb(0x6d7881));
            let inside = track.inset((track.h * 0.16).min(2.0));
            for (fraction, strength) in [(whole, 0.42), (solid, 1.0)] {
                if fraction > 0.0 {
                    canvas.round_gradient(part(inside, fraction), radius * 0.6, light.alpha(strength), base.alpha(strength));
                }
            }
            if whole > 0.0 {
                let shine = part(inside, whole);
                canvas.gradient_v(Rect { h: shine.h * 0.46, ..shine }, Color::WHITE.alpha(0.55), Color::WHITE.alpha(0.18));
            }
        }
        ThemeKind::Blades => {
            // Square, sunk into the panel, and lit along its middle.
            canvas.rect(track, Color::BLACK.alpha(0.52));
            canvas.rect(Rect::new(track.x, track.bottom(), track.w, 1.0), Color::WHITE.alpha(0.28));
            let inside = track.inset((track.h * 0.16).min(2.0));
            for (fraction, strength) in [(whole, 0.38), (solid, 1.0)] {
                if fraction > 0.0 {
                    let filled = part(inside, fraction);
                    let (upper, lower) = (Rect { h: filled.h * 0.5, ..filled }, Rect::new(filled.x, filled.y + filled.h * 0.5, filled.w, filled.h * 0.5));
                    canvas.gradient_v(upper, light.mix(Color::WHITE, 0.45).alpha(strength), light.alpha(strength));
                    canvas.gradient_v(lower, base.alpha(strength), base.mix(light, 0.55).alpha(strength));
                }
            }
        }
    }
}

/// The part of `rect` that has not come yet goes dark, so that a cover fills
/// from its foot as its game does. `radius` is of the corners.
fn veil(canvas: &mut Canvas, rect: Rect, coming: &Coming, radius: f32) {
    let missing = 1.0 - coming.shown().clamp(0.0, 1.0);
    if missing <= 0.0 {
        return;
    }
    let dark = Color::rgb(0x080a0e).alpha(0.66);
    let part = Rect { h: rect.h * missing, ..rect };
    if radius > 0.0 {
        let foot = (radius - (rect.bottom() - part.bottom())).max(0.0);
        canvas.smooth_corners(part, [radius, radius, foot, foot], dark, dark);
    } else {
        canvas.rect(part, dark);
    }
    if missing < 1.0 && coming.moving() {
        // The light on the surface of what has come.
        let light = canvas.progress.light;
        let glow = (rect.h * 0.05).min(rect.bottom() - part.bottom());
        canvas.gradient_v(Rect { y: part.bottom(), h: glow, ..rect }, light.alpha(0.34), light.alpha(0.0));
        canvas.rect(Rect { y: part.bottom() - rect.h * 0.003, h: rect.h * 0.006, ..rect }, light.mix(Color::WHITE, 0.4).alpha(0.85));
    }
}

/// The same for the spine of its case.
pub fn on_spine(canvas: &mut Canvas, game: &Game, rect: Rect) {
    if let Some(coming) = game.coming.as_ref().filter(|_| game.is_awaited()) {
        veil(canvas, rect, coming, 0.0);
    }
}

/// How far `game` has got, over its cover in `rect`.
pub fn on_cover(canvas: &mut Canvas, game: &Game, rect: Rect, radius: f32) {
    let Some(coming) = &game.coming else { return };
    // One that can be played, with another disc on its way, is not dark.
    if game.is_awaited() {
        veil(canvas, rect, coming, radius);
    } else if !coming.moving() {
        return;
    }
    let turned = canvas.card.map_or(1.0, |card| card.yaw.cos().abs());
    let across = rect.w * turned * canvas.scale();
    let sign = sign(coming).filter(|_| across >= 30.0);
    if let Some(sign) = sign {
        let size = rect.w * 0.17;
        canvas.circle(rect.cx(), rect.y + rect.h * 0.5, size, Color::rgb(0x080a0e).alpha(0.72));
        canvas.icon(sign, rect.cx(), rect.y + rect.h * 0.5, size * 1.25, ink(canvas, coming));
    }
    if !coming.moving() && coming.bar() <= 0.0 {
        return;
    }
    let side = rect.w * 0.08;
    let thick = (rect.w * 0.042).max(4.0 / canvas.scale());
    let track = Rect::new(rect.x + side, rect.bottom() - side * 0.9 - thick, rect.w - side * 2.0, thick);
    // Words only where they can be read.
    let worded = across >= 92.0;
    let tall = if worded { rect.w * 0.25 } else { thick + side * 1.8 };
    // Dark enough all the way behind the words, whatever the cover has there.
    let foot = Rect { y: rect.bottom() - tall, h: tall, ..rect };
    let (clear, dim, dark) = (Color::rgb(0x080a0e).alpha(0.0), Color::rgb(0x080a0e).alpha(0.72), Color::rgb(0x080a0e).alpha(0.90));
    canvas.gradient_v(Rect { y: foot.y - tall * 0.55, h: tall * 0.55, ..rect }, clear, dim);
    if radius > 0.0 {
        canvas.smooth_corners(foot, [0.0, 0.0, radius, radius], dim, dark);
    } else {
        canvas.gradient_v(foot, dim, dark);
    }
    bar(canvas, track, coming);
    if worded {
        let scale = canvas.text_scale * rect.w / 190.0;
        let outer = std::mem::replace(&mut canvas.text_scale, scale);
        let y = track.y - canvas.assets.line_height(Face::Label) * scale - rect.w * 0.012;
        let words = if coming.stage == Stage::Starting { "Starting".to_string() } else { coming.percent() };
        canvas.text(track.x, y, Face::Label, Color::WHITE, &words);
        if coming.stage == Stage::Installing {
            canvas.text_right(track.right(), y, Face::Label, Color::WHITE.alpha(0.80), "Installing");
        }
        canvas.text_scale = outer;
    }
}

/// The bar under a chosen game's name, `width` across from `x`, and what there
/// is to say of it below. `middle` has the words in the middle.
pub fn caption(canvas: &mut Canvas, coming: &Coming, x: f32, y: f32, width: f32, middle: bool, dim: Color) {
    let tall = if canvas.progress.theme == ThemeKind::Prism { 6.0 } else { 11.0 };
    bar(canvas, Rect::new(x, y, width, tall), coming);
    let below = y + tall + 7.0;
    let short = coming.short();
    let room = width.max(if middle { 760.0 } else { 0.0 }) - canvas.measure(Face::Small, &short) - 14.0;
    // As much as there is room for, the most wanted first.
    let mut parts = coming.parts();
    while parts.len() > 1 && canvas.measure(Face::Small, &parts.join("  ·  ")) > room {
        parts.pop();
    }
    let more = canvas.fit(Face::Small, &parts.join("  ·  "), room);
    let long = canvas.measure(Face::Small, &short) + if more.is_empty() { 0.0 } else { 14.0 + canvas.measure(Face::Small, &more) };
    let left = if middle { x + (width - long) / 2.0 } else { x };
    let after = canvas.text_shadowed(left, below, Face::Small, Color::WHITE, &short);
    canvas.text_shadowed(left + after + 14.0, below, Face::Small, dim, &more);
}

/// The same in one line, the words after the bar.
pub fn line(canvas: &mut Canvas, coming: &Coming, x: f32, y: f32, width: f32, room: f32) {
    bar(canvas, Rect::new(x, y, width, 11.0), coming);
    let mut words = coming.parts();
    words.insert(0, coming.short());
    while words.len() > 2 && canvas.measure(Face::Small, &words.join("  ·  ")) > room - width - 16.0 {
        words.pop();
    }
    let words = canvas.fit(Face::Small, &words.join("  ·  "), room - width - 16.0);
    let top = canvas.top_for(Face::Small, y + 5.5);
    canvas.text_shadowed(x + width + 16.0, top, Face::Small, Color::WHITE, &words);
}

/// The panel on a game's page, `width` across and [`PANEL`] tall.
pub fn panel(canvas: &mut Canvas, coming: &Coming, x: f32, y: f32, width: f32) {
    let rect = Rect::new(x, y, width, PANEL);
    match canvas.progress.theme {
        ThemeKind::Blades => {
            canvas.gradient_v(rect, Color::WHITE.alpha(0.16), Color::WHITE.alpha(0.05));
            canvas.rect(Rect { h: 1.5, ..rect }, Color::WHITE.alpha(0.40));
        }
        ThemeKind::Nxe => canvas.round_gradient(rect, 6.0, Color::WHITE.alpha(0.20), Color::WHITE.alpha(0.08)),
        _ => canvas.round_rect(rect, 14.0, Color::WHITE.alpha(0.09)),
    }
    let (left, right) = (x + 18.0, rect.right() - 18.0);
    let mut parts = coming.parts();
    let mut from = left;
    if let Some(sign) = sign(coming) {
        let colour = ink(canvas, coming);
        canvas.icon(sign, left + 11.0, y + 25.0, 22.0, colour);
        from += 32.0;
    }
    let short = coming.short();
    canvas.text_mid(from, y + 25.0, Face::Body, Color::WHITE, &short);
    // The time left has a place of its own.
    if let Some(at) = parts.iter().position(|part| part.ends_with(" left")) {
        canvas.text_mid_right(right, y + 25.0, Face::Body, Color::WHITE.alpha(0.90), &parts.remove(at));
    }
    let tall = if canvas.progress.theme == ThemeKind::Prism { 8.0 } else { 13.0 };
    bar(canvas, Rect::new(left, y + 50.0 - tall / 2.0, right - left, tall), coming);
    let line = canvas.fit(Face::Small, &parts.join("  ·  "), right - left);
    canvas.text_mid(left, y + 75.0, Face::Small, Color::WHITE.alpha(0.70), &line);
}

pub const PANEL: f32 = 94.0;
