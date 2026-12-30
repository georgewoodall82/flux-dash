//! The Marketplace under Prism and Coverflow: large names, little chrome. Prism
//! marks what is chosen in white; Coverflow in its own colour, over its floor.

use super::Look;
use crate::app::{HEIGHT, Model, WIDTH};
use crate::canvas::{Canvas, Color, Rect};
use crate::config::ThemeKind;
use crate::theme::{colours, coverflow};

/// The edges everything keeps to, inside what a television may cut off.
const LEFT: f32 = 64.0;
const RIGHT: f32 = WIDTH - 64.0;

const INK: Color = Color::rgb(0xf3f5f8);
const DIM: Color = Color::rgb(0x9aa2b0);
const NIGHT: Color = Color::rgb(0x0b0d12);

pub(super) fn look(model: &Model) -> Look {
    let palette = colours(model);
    let flow = model.config.theme == ThemeKind::Coverflow;
    let tinted = palette.light.mix(palette.base, 0.45);
    let white = [Color::WHITE, Color::rgb(0xe6e9ee)];
    let purple = [palette.base.mix(palette.light, 0.40), palette.base.mix(palette.dark, 0.20)];
    let (chosen, on_chosen, on_chosen_dim) = if flow { (purple, Color::WHITE, Color::WHITE.alpha(0.86)) } else { (white, NIGHT, Color::rgb(0x4a505c)) };
    Look {
        theme: model.config.theme,
        ink: INK,
        dim: DIM,
        well: Color::WHITE.alpha(0.065),
        rule: Color::WHITE.alpha(0.12),
        accent: chosen,
        on_accent: on_chosen,
        plain: [Color::WHITE.alpha(0.13), Color::WHITE.alpha(0.09)],
        chosen,
        on_chosen,
        on_chosen_dim,
        edge: if flow { Color::WHITE.alpha(0.92) } else { tinted },
        fill: tinted,
        good: Color::rgb(0x8fd93f),
        amber: Color::rgb(0xf2b33d),
        red: Color::rgb(0xff6b5a),
        star: crate::theme::GOLD,
        wallpaper: 0.34,
        content: Rect::new(LEFT, 106.0, RIGHT - LEFT, 548.0),
        list: Rect::new(LEFT, 162.0, 750.0, 0.0),
        row: 62.0,
        panel: Rect::new(848.0, 162.0, RIGHT - 848.0, 450.0),
        dock: Rect::new(860.0, 654.0, 356.0, 62.0),
        radius: 14.0,
    }
}

fn background(canvas: &mut Canvas, model: &Model) {
    let palette = colours(model);
    if model.config.theme == ThemeKind::Coverflow {
        coverflow::background(canvas, palette, 598.0);
        canvas.rect(Rect::new(0.0, 0.0, WIDTH, HEIGHT), Color::rgb(0x05060a).alpha(0.38));
        return;
    }
    let night = Color::rgb(0x07080b).mix(palette.dark, 0.20);
    canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, HEIGHT), night.mix(palette.dark, 0.22), Color::rgb(0x07080b));
    canvas.glow(1100.0, 40.0, 1200.0, 640.0, palette.base.alpha(0.24));
    canvas.glow(120.0, 700.0, 900.0, 420.0, palette.dark.alpha(0.30));
}

pub(super) fn backdrop(canvas: &mut Canvas, model: &Model, _look: &Look) {
    background(canvas, model);
}

pub(super) fn panel(canvas: &mut Canvas, panel: Rect) {
    canvas.round_gradient(panel, 20.0, Color::WHITE.alpha(0.075), Color::WHITE.alpha(0.035));
    canvas.round_frame(panel, 20.0, 1.0, Color::WHITE.alpha(0.09));
}

pub(super) fn line(canvas: &mut Canvas, look: &Look, at: Rect, chosen: bool) -> (Color, Color) {
    if chosen {
        canvas.shadow(at.offset(0.0, 5.0), 14.0, 18.0, 0.50);
        canvas.round_gradient(at, 14.0, look.chosen[0], look.chosen[1]);
        return (look.on_chosen, look.on_chosen_dim);
    }
    canvas.round_rect(at, 14.0, Color::WHITE.alpha(0.04));
    (look.ink, look.dim)
}

pub(super) fn dock_frame(canvas: &mut Canvas, look: &Look, area: Rect, bad: bool) {
    let fill = if bad { look.red.alpha(0.16) } else { Color::rgb(0x222733).alpha(0.96) };
    canvas.round_rect(area, 16.0, fill);
}

pub(super) fn sheet(canvas: &mut Canvas, card: Rect, tint: Color) {
    canvas.shadow(card.offset(0.0, 16.0), 24.0, 48.0, 0.65);
    canvas.round_gradient(card, 24.0, Color::rgb(0x1d2330), Color::rgb(0x12151d));
    canvas.round_frame(card, 24.0, 1.5, Color::WHITE.alpha(0.12));
    canvas.glow(card.x + 120.0, card.y + 40.0, 420.0, 260.0, tint.alpha(0.20));
}
