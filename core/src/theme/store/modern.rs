//! The Marketplace under Prism and Coverflow: large names, little chrome. Prism
//! marks what is chosen in white; Coverflow in its own colour, over its floor.

use super::{Look, button_badge, choices, counted_shown, drive, nothing, scrollbar, source, standing};
use crate::app::{HEIGHT, Model, WIDTH};
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::config::ThemeKind;
use crate::store::Page;
use crate::theme::{bar, colours, coverflow};

/// The edges everything keeps to, inside what a television may cut off.
pub(super) const LEFT: f32 = 64.0;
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
        list: Rect::new(LEFT, 164.0, 750.0, 0.0),
        row: 62.0,
        panel: Rect::new(848.0, 164.0, RIGHT - 848.0, 430.0),
        dock: Rect::new(LEFT, 603.0, RIGHT - LEFT, 54.0),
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

/// A key's name in an outline, and how wide it was.
fn key_cap(canvas: &mut Canvas, x: f32, cy: f32, name: &str) -> f32 {
    let at = Rect::new(x, cy - 12.0, canvas.measure(Face::Label, name) + 16.0, 24.0);
    canvas.round_frame(at, 7.0, 1.5, Color::WHITE.alpha(0.35));
    canvas.text_mid_center(at.cx(), cy, Face::Label, DIM, name);
    at.w
}

pub(super) fn backdrop(canvas: &mut Canvas, model: &Model, look: &Look, listing: bool) {
    background(canvas, model);
    let store = &model.store;
    let palette = colours(model);
    // Where this is: a small line over a large name.
    let over = if store.page == Page::Hub { source(Page::Hub).to_uppercase() } else { format!("MARKETPLACE  ·  {}", source(store.page).to_uppercase()) };
    canvas.round_rect(Rect::new(LEFT, 36.0, 4.0, 14.0), 2.0, look.fill);
    canvas.text_mid(LEFT + 12.0, 43.0, Face::Label, palette.light.mix(Color::WHITE, 0.2), &over);
    canvas.text_mid(LEFT - 2.0, 79.0, Face::Title, INK, store.page.name());

    // On the right, the drive and the account.
    let (lit, name, below) = standing(store);
    let circle = RIGHT - 18.0;
    canvas.circle(circle, 60.0, 18.0, if lit { look.fill } else { Color::WHITE.alpha(0.10) });
    let icon = if store.page == Page::Homebrew { Icon::Refresh } else { Icon::Person };
    canvas.icon(icon, circle, 60.0, 22.0, if lit && look.fill.r + look.fill.g + look.fill.b > 2.2 { NIGHT } else { Color::WHITE });
    let name = canvas.fit(Face::Label, &name, 170.0);
    let wide = canvas.text_mid_right(circle - 30.0, 49.0, Face::Label, INK, &name);
    let under = canvas.text_mid_right(circle - 30.0, 71.0, Face::Small, DIM, below);
    let edge = circle - 30.0 - wide.max(under) - 26.0;
    canvas.rect(Rect::new(edge, 40.0, 1.0, 40.0), Color::WHITE.alpha(0.14));
    let (icon, name, free, used) = drive(model);
    let words = if free.is_empty() { name } else { format!("{name}  ·  {free}") };
    let wide = canvas.text_mid_right(edge - 24.0, 49.0, Face::Label, INK, &words);
    canvas.icon(icon, edge - 24.0 - wide - 18.0, 49.0, 22.0, INK);
    if let Some(used) = used {
        bar(canvas, Rect::new(edge - 24.0 - wide, 68.0, wide, 6.0), used, Color::WHITE.alpha(0.14), look.fill);
    }
    if !listing {
        return;
    }

    // The tabs, between the bumpers that move along them, and the search.
    let tabs = store.tabs();
    let field = Rect::new(if tabs.len() > 6 { 996.0 } else { 848.0 }, 108.0, 0.0, 40.0);
    let field = Rect::new(field.x, field.y, RIGHT - field.x, field.h);
    let wide = |canvas: &Canvas, face: Face, gap: f32| tabs.iter().map(|tab| canvas.measure(face, &tab.name()) + gap).sum::<f32>();
    let room = field.x - LEFT - 112.0;
    let (face, gap) = if wide(canvas, Face::Body, 34.0) <= room {
        (Face::Body, 34.0)
    } else {
        (Face::Small, ((room - wide(canvas, Face::Small, 0.0)) / tabs.len() as f32).clamp(10.0, 28.0))
    };
    let mut x = LEFT + key_cap(canvas, LEFT, 128.0, "LB") + 8.0;
    for (i, tab) in tabs.iter().enumerate() {
        let name = tab.name();
        let width = canvas.measure(face, &name) + gap;
        let at = Rect::new(x, 111.0, width, 34.0);
        if i == store.tab {
            canvas.round_gradient(at, 17.0, look.chosen[0], look.chosen[1]);
            canvas.text_mid_center(at.cx(), at.cy(), face, look.on_chosen, &name);
        } else {
            canvas.text_mid_center(at.cx(), at.cy(), face, DIM, &name);
        }
        x += width;
    }
    key_cap(canvas, x + 8.0, 128.0, "RB");

    canvas.round_rect(field, 20.0, Color::WHITE.alpha(0.08));
    button_badge(canvas, field.x + 22.0, field.cy(), 13.0, 'Y', Color::rgb(0xe0a40c), Color::WHITE);
    let count = if field.w < 300.0 { String::new() } else { counted_shown(store) };
    let taken = canvas.text_mid_right(field.right() - 18.0, field.cy(), Face::Small, DIM, &count);
    let (words, ink) = if store.query.is_empty() { ("Search", DIM) } else { (store.query.as_str(), INK) };
    let words = canvas.fit(Face::Body, words, field.w - 68.0 - taken);
    canvas.text_mid(field.x + 44.0, field.cy(), Face::Body, ink, &words);

    if nothing(store).is_none() {
        canvas.round_gradient(look.panel, 20.0, Color::WHITE.alpha(0.075), Color::WHITE.alpha(0.035));
        canvas.round_frame(look.panel, 20.0, 1.0, Color::WHITE.alpha(0.09));
    }
    scrollbar(canvas, look, store, look.list.right() + 10.0);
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

/// The three pages as tall tiles; the chosen one rises.
pub(super) fn hub(canvas: &mut Canvas, model: &Model, look: &Look) {
    let store = &model.store;
    let flow = model.config.theme == ThemeKind::Coverflow;
    let width = (RIGHT - LEFT - 2.0 * 28.0) / 3.0;
    let tall = if flow { 372.0 } else { 438.0 };
    for (i, (page, icon, kind, about, count)) in choices(store).into_iter().enumerate() {
        let near = (1.0 - (store.slide.value - i as f32).abs()).clamp(0.0, 1.0);
        let at = Rect::new(LEFT + i as f32 * (width + 28.0), 136.0 - 10.0 * near, width, tall);
        let colour = super::tint(kind);
        let tile = |canvas: &mut Canvas| {
            canvas.round_gradient(at, 26.0, NIGHT.mix(colour, 0.22 + 0.36 * near), NIGHT.mix(colour, 0.06 + 0.08 * near));
            canvas.glow(at.cx(), at.y + at.h * 0.3, 320.0, 260.0, colour.mix(Color::WHITE, 0.15).alpha(0.12 + 0.34 * near));
            let cy = at.y + at.h * 0.31;
            canvas.icon(icon, at.cx(), cy + 5.0, 138.0, Color::BLACK.alpha(0.28));
            canvas.icon(icon, at.cx(), cy, 138.0, Color::WHITE.alpha(0.72 + 0.28 * near));
            let x = at.x + 30.0;
            canvas.text_mid(x, at.bottom() - 138.0, Face::Heading, Color::WHITE, page.name());
            for (n, words) in about.iter().enumerate() {
                canvas.text_mid(x, at.bottom() - 104.0 + n as f32 * 23.0, Face::Small, INK.alpha(0.68 + 0.2 * near), words);
            }
            canvas.rect(Rect::new(x, at.bottom() - 54.0, at.w - 60.0, 1.0), Color::WHITE.alpha(0.16));
            let count = canvas.fit(Face::Label, &count, at.w - 60.0);
            canvas.text_mid(x, at.bottom() - 29.0, Face::Label, INK.alpha(0.6 + 0.4 * near), &count);
            canvas.round_frame(at, 26.0, 1.2, Color::WHITE.alpha(0.12));
        };
        // The floor gives back the tile, not its words.
        if flow {
            canvas.mirrored(at.bottom() + 4.0, 90.0, 0.22, |canvas| canvas.round_gradient(at, 26.0, NIGHT.mix(colour, 0.22 + 0.36 * near), NIGHT.mix(colour, 0.06 + 0.08 * near)));
        }
        if near > 0.0 {
            canvas.shadow(at.offset(0.0, 16.0), 26.0, 40.0, 0.60 * near);
            canvas.round_rect(at.inset(-4.0), 29.0, look.edge.alpha(look.edge.a * near));
        }
        tile(canvas);
    }
}
