//! The Marketplace as the New Xbox Experience had it: an orange room, a row of
//! cards to choose from, and dark slates with a lime line for what is chosen.

use super::Look;
use crate::app::Model;
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::config::ThemeKind;
use crate::store::Page;
use crate::theme::{self, nxe as room};

const WALL: room::Wall = [
    [0x3c0b06, 0x641708, 0x8a2e08, 0x6a1c0a, 0x3a0d08],
    [0x55110a, 0x8e260c, 0xb8540c, 0x932c0e, 0x56140c],
    [0x781c0c, 0xb4400e, 0xe18012, 0xb84a12, 0x74200f],
    [0x8e2a10, 0xcc5a12, 0xf29c20, 0xce6416, 0x8c3014],
    [0xa45024, 0xde8a34, 0xfac45a, 0xdc8c36, 0xa4582c],
    [0xdcc0a4, 0xf0d6b0, 0xfae6c0, 0xecd0aa, 0xd4b494],
    [0xf4ece6, 0xecdccc, 0xdcc8b4, 0xc0aa96, 0xa08a78],
];

const INK: Color = Color::rgb(0xeef2f6);
const DIM: Color = Color::rgb(0xa9b5c0);
const LIME: [Color; 2] = [Color::rgb(0x9ecb33), Color::rgb(0x659618)];

pub(super) fn look(model: &Model) -> Look {
    Look {
        theme: model.config.theme,
        ink: INK,
        dim: DIM,
        well: Color::WHITE.alpha(0.08),
        rule: Color::WHITE.alpha(0.14),
        accent: LIME,
        on_accent: Color::WHITE,
        plain: [Color::rgb(0x66737f), Color::rgb(0x505b66)],
        chosen: LIME,
        on_chosen: Color::WHITE,
        on_chosen_dim: Color::WHITE.alpha(0.88),
        edge: Color::WHITE.alpha(0.9),
        fill: Color::rgb(0x9ecb33),
        good: Color::rgb(0xbce860),
        amber: Color::rgb(0xffcf5a),
        red: Color::rgb(0xff9a88),
        star: crate::theme::GOLD,
        wallpaper: 0.30,
        content: Rect::new(64.0, 108.0, 1152.0, 540.0),
        list: Rect::new(64.0, 162.0, 750.0, 0.0),
        row: 60.0,
        panel: Rect::new(844.0, 162.0, 372.0, 436.0),
        dock: Rect::new(860.0, 654.0, 356.0, 62.0),
        radius: 6.0,
    }
}

fn slate(canvas: &mut Canvas, at: Rect) {
    canvas.shadow(at.offset(0.0, 10.0), 8.0, 24.0, 0.40);
    canvas.round_gradient(at, 6.0, Color::rgb(0x414c57).alpha(0.97), Color::rgb(0x2b333b).alpha(0.97));
    canvas.round_frame(at, 6.0, 1.0, Color::WHITE.alpha(0.14));
}

/// The Marketplace's walls.
pub(super) fn walls(canvas: &mut Canvas, model: &Model) {
    // A colour chosen under Appearance paints the walls, over the green ones
    // the theme's own tints are made from.
    match model.config.accent {
        0 => room::room(canvas, &WALL, None),
        1 => room::room(canvas, &room::GREEN_WALL, None),
        accent => room::room(canvas, &room::GREEN_WALL, Some(theme::palette(ThemeKind::Nxe, accent))),
    }
}

/// The room, and a slate for the pages to be read on.
pub(super) fn backdrop(canvas: &mut Canvas, model: &Model, look: &Look) {
    walls(canvas, model);
    let under = Rect::new(look.content.x - 26.0, look.content.y - 12.0, look.content.w + 52.0, look.content.h + 18.0);
    canvas.shadow(under.offset(0.0, 10.0), 8.0, 24.0, 0.40);
    canvas.round_gradient(under, 8.0, Color::rgb(0x39434d).alpha(0.94), Color::rgb(0x1f252b).alpha(0.95));
    canvas.round_frame(under, 8.0, 1.0, Color::WHITE.alpha(0.14));
}

pub(super) fn panel(canvas: &mut Canvas, panel: Rect) {
    canvas.round_rect(panel, 6.0, Color::WHITE.alpha(0.07));
    canvas.round_frame(panel, 6.0, 1.0, Color::WHITE.alpha(0.14));
}

pub(super) fn line(canvas: &mut Canvas, look: &Look, at: Rect, chosen: bool) -> (Color, Color) {
    if chosen {
        canvas.round_gradient(at, 4.0, look.chosen[0], look.chosen[1]);
        return (look.on_chosen, look.on_chosen_dim);
    }
    canvas.rect(Rect::new(at.x + 2.0, at.bottom() + 1.5, at.w - 4.0, 1.0), Color::WHITE.alpha(0.09));
    (look.ink, look.dim)
}

pub(super) fn dock_frame(canvas: &mut Canvas, _look: &Look, area: Rect, bad: bool) {
    slate(canvas, area);
    if bad {
        canvas.round_rect(area, 6.0, Color::rgb(0xc8321e).alpha(0.35));
    }
}

pub(super) fn sheet(canvas: &mut Canvas, card: Rect) {
    canvas.shadow(card.offset(0.0, 16.0), 10.0, 48.0, 0.65);
    canvas.round_gradient(card, 8.0, Color::rgb(0x47535f), Color::rgb(0x272e36));
    canvas.round_frame(card, 8.0, 1.5, Color::WHITE.alpha(0.18));
}

/// The colours of a card, top to foot.
fn shades(page: Page) -> [u32; 2] {
    match page {
        Page::Home => [0x9ecb33, 0x2f5a0c],
        Page::Games => [0xa4d22c, 0x3c6e10],
        Page::Arcade => [0xf8a51c, 0x9a3c08],
        Page::Indie => [0x3aa8e8, 0x124c86],
        Page::Addons => [0x9a78e0, 0x3b2380],
        Page::Trainers => [0x2fc4b2, 0x0d5650],
        Page::Homebrew => [0xd64a68, 0x6a1430],
    }
}

/// One card of the row: its picture, and its words on a shadow at the foot.
/// The reflection is drawn without them.
pub(super) fn card(canvas: &mut Canvas, rect: Rect, s: f32, page: Page, icon: Icon, about: Option<[&str; 2]>) {
    let [top, foot] = shades(page).map(Color::rgb);
    canvas.round_gradient(rect, 7.0 * s, top, foot);
    canvas.clipped(rect.inset(1.0), |canvas| {
        canvas.glow(rect.cx(), rect.y + rect.h * 0.1, rect.w * 1.2, rect.h * 0.8, Color::WHITE.alpha(0.28));
        for (u, v, size) in [(0.12, 0.22, 56.0), (0.86, 0.18, 36.0), (0.90, 0.52, 70.0), (0.08, 0.60, 30.0), (0.74, 0.34, 16.0), (0.24, 0.40, 14.0)] {
            canvas.icon(Icon::Ring, rect.x + rect.w * u, rect.y + rect.h * v, size * s, Color::WHITE.alpha(0.14));
        }
    });
    let cy = rect.y + rect.h * 0.35;
    canvas.glow(rect.cx(), cy + 8.0 * s, 220.0 * s, 220.0 * s, Color::BLACK.alpha(0.20));
    canvas.icon(icon, rect.cx(), cy + 4.0 * s, 150.0 * s, Color::BLACK.alpha(0.22));
    canvas.icon(icon, rect.cx(), cy, 150.0 * s, Color::WHITE);
    let band = Rect::new(rect.x, rect.bottom() - 130.0 * s, rect.w, 130.0 * s);
    canvas.smooth_corners(band, [0.0, 0.0, 7.0 * s, 7.0 * s], Color::BLACK.alpha(0.0), Color::BLACK.alpha(0.66));
    if let Some(about) = about {
        let x = rect.x + 18.0 * s;
        canvas.sized(1.22 * s, |canvas| {
            canvas.text_mid(x, rect.bottom() - 72.0 * s, Face::Body, Color::WHITE, page.name());
        });
        canvas.sized(s, |canvas| {
            for (n, words) in about.iter().enumerate() {
                canvas.text_mid(x, rect.bottom() - (40.0 - n as f32 * 21.0) * s, Face::Small, Color::WHITE.alpha(0.85), words);
            }
        });
    }
    canvas.round_frame(rect, 7.0 * s, 1.0, Color::WHITE.alpha(0.20));
}
