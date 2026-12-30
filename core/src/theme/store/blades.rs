//! The Marketplace as the Blades dashboard had it: an orange blade to choose
//! from, and pages with an orange head and foot and ruled lines between.

use super::Look;
use crate::app::{HEIGHT, Model, WIDTH};
use crate::assets::Icon;
use crate::canvas::{Canvas, Color, Rect};
use crate::theme;

const INK: Color = Color::rgb(0x2a140c);
const DIM: Color = Color::rgb(0x694032);
const HEAD: [u32; 2] = [0x93301a, 0xc4532c];
const BODY: [u32; 2] = [0xe4b495, 0xcb8b68];
const FOOT: [u32; 2] = [0xc95530, 0x992e17];

/// `own`, or as light a shade of the colour chosen under Appearance.
fn repaint(model: &Model, own: Color) -> Color {
    if model.config.accent == 0 {
        return own;
    }
    let chosen = theme::palette(model.config.theme, model.config.accent).base;
    let light = |c: Color| 0.30 * c.r + 0.59 * c.g + 0.11 * c.b;
    let (wanted, has) = (light(own), light(chosen));
    let shade = if wanted > has { chosen.mix(Color::WHITE, (wanted - has) / (1.0 - has)) } else { chosen.mix(Color::BLACK, 1.0 - wanted / has) };
    Color { a: own.a, ..shade }
}

fn tone(model: &Model, hex: u32) -> Color {
    repaint(model, Color::rgb(hex))
}

pub(super) fn look(model: &Model) -> Look {
    Look {
        theme: model.config.theme,
        ink: INK,
        dim: DIM,
        well: Color::WHITE.alpha(0.36),
        rule: Color::rgb(0x6e3a26).alpha(0.40),
        accent: [tone(model, 0xd8602c), tone(model, 0xa6361a)],
        on_accent: Color::WHITE,
        plain: [Color::rgb(0xfdf4ee), Color::rgb(0xe2cbbd)],
        chosen: [Color::rgb(0xfdfbf9), Color::rgb(0xdcd3cd)],
        on_chosen: Color::rgb(0x1e0f08),
        on_chosen_dim: Color::rgb(0x5c463c),
        edge: tone(model, 0x8a2e16),
        fill: tone(model, 0xb4451f),
        good: Color::rgb(0x2c6408),
        amber: Color::rgb(0x7c4600),
        red: Color::rgb(0xa40e06),
        star: tone(model, 0x8a2e16),
        wallpaper: 0.22,
        content: Rect::new(64.0, 108.0, 1152.0, 540.0),
        list: Rect::new(64.0, 162.0, 750.0, 0.0),
        row: 62.0,
        panel: Rect::new(844.0, 162.0, 372.0, 446.0),
        dock: Rect::new(860.0, 654.0, 356.0, 62.0),
        radius: 8.0,
    }
}

pub(super) fn backdrop(canvas: &mut Canvas, model: &Model, _look: &Look) {
    let band = |canvas: &mut Canvas, y: f32, h: f32, [top, foot]: [u32; 2]| {
        canvas.gradient_v(Rect::new(0.0, y, WIDTH, h), tone(model, top), tone(model, foot));
    };
    band(canvas, 0.0, 96.0, HEAD);
    canvas.gradient_v(Rect::new(0.0, 96.0, WIDTH, 560.0), tone(model, BODY[0]), tone(model, BODY[1]));
    band(canvas, 656.0, HEIGHT - 656.0, FOOT);
    // Rings in the glass, and the light along the bands' edges.
    for (x, y, size) in [(250.0, 470.0, 440.0), (420.0, 650.0, 200.0), (980.0, 40.0, 190.0), (1150.0, 690.0, 150.0)] {
        canvas.icon(Icon::Ring, x, y, size, Color::WHITE.alpha(0.07));
    }
    canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, 48.0), Color::WHITE.alpha(0.12), Color::WHITE.alpha(0.0));
    for y in [95.0, 656.0] {
        canvas.rect(Rect::new(0.0, y, WIDTH, 2.0), Color::rgb(0x6c2412).alpha(0.7));
        canvas.rect(Rect::new(0.0, y + 2.0, WIDTH, 1.0), Color::WHITE.alpha(0.4));
    }
}

pub(super) fn panel(canvas: &mut Canvas, panel: Rect) {
    canvas.shadow(panel.offset(0.0, 4.0), 12.0, 12.0, 0.20);
    canvas.round_gradient(panel, 12.0, Color::WHITE.alpha(0.34), Color::WHITE.alpha(0.16));
    canvas.round_frame(panel, 12.0, 2.5, Color::rgb(0x8a4a30).alpha(0.65));
}

pub(super) fn line(canvas: &mut Canvas, look: &Look, at: Rect, chosen: bool) -> (Color, Color) {
    if chosen {
        canvas.shadow(at.offset(0.0, 3.0), 4.0, 8.0, 0.25);
        canvas.smooth_corners(at, [16.0, 4.0, 4.0, 4.0], look.chosen[0], look.chosen[1]);
        return (look.on_chosen, look.on_chosen_dim);
    }
    canvas.rect(Rect::new(at.x, at.bottom() + 1.0, at.w, 1.5), look.rule);
    canvas.rect(Rect::new(at.x, at.bottom() + 2.5, at.w, 1.0), Color::WHITE.alpha(0.35));
    (look.ink, look.dim)
}

pub(super) fn dock_frame(canvas: &mut Canvas, _look: &Look, area: Rect, bad: bool) {
    let fill = if bad { Color::rgb(0x5c0c06).alpha(0.85) } else { Color::BLACK.alpha(0.28) };
    canvas.round_rect(area, 14.0, fill);
    canvas.round_frame(area, 14.0, 1.5, Color::WHITE.alpha(0.35));
}

pub(super) fn sheet(canvas: &mut Canvas, card: Rect) {
    canvas.shadow(card.offset(0.0, 16.0), 18.0, 48.0, 0.65);
    canvas.round_gradient(card, 16.0, Color::rgb(0xf6e7dc), Color::rgb(0xdcbba6));
    canvas.round_frame(card, 16.0, 3.0, Color::WHITE.alpha(0.85));
}
