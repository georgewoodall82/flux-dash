//! The Marketplace as the Blades dashboard had it: an orange blade to choose
//! from, and pages with an orange head and foot and ruled lines between.

use super::{Look, button_badge, drive, nothing, place_text, scrollbar, source, standing};
use crate::app::{HEIGHT, Model, WIDTH};
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::store::Page;
use crate::theme::{self, Key, blades as chrome, legend};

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
    let dock = Rect::new(396.0, 608.0, 600.0, 68.0);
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
        list: Rect::new(132.0, 146.0, 640.0, 0.0),
        row: 62.0,
        panel: Rect::new(800.0, 146.0, 356.0, 436.0),
        dock,
        radius: 8.0,
    }
}

pub(super) fn backdrop(canvas: &mut Canvas, model: &Model, look: &Look, listing: bool) {
    let store = &model.store;
    let band = |canvas: &mut Canvas, y: f32, h: f32, [top, foot]: [u32; 2]| {
        canvas.gradient_v(Rect::new(0.0, y, WIDTH, h), tone(model, top), tone(model, foot));
    };
    band(canvas, 0.0, 134.0, HEAD);
    canvas.gradient_v(Rect::new(0.0, 134.0, WIDTH, 466.0), tone(model, BODY[0]), tone(model, BODY[1]));
    band(canvas, 600.0, HEIGHT - 600.0, FOOT);
    // Rings in the glass, and the light along the bands' edges.
    for (x, y, size) in [(250.0, 470.0, 440.0), (420.0, 650.0, 200.0), (980.0, 40.0, 190.0), (1150.0, 690.0, 150.0)] {
        canvas.icon(Icon::Ring, x, y, size, Color::WHITE.alpha(0.07));
    }
    canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, 60.0), Color::WHITE.alpha(0.12), Color::WHITE.alpha(0.0));
    canvas.rect(Rect::new(0.0, 133.0, WIDTH, 2.0), Color::rgb(0x6c2412).alpha(0.7));
    canvas.rect(Rect::new(0.0, 135.0, WIDTH, 1.0), Color::WHITE.alpha(0.4));
    canvas.rect(Rect::new(0.0, 600.0, WIDTH, 2.0), Color::rgb(0x6c2412).alpha(0.7));
    canvas.rect(Rect::new(0.0, 602.0, WIDTH, 1.0), Color::WHITE.alpha(0.4));

    canvas.sized(1.45, |canvas| {
        canvas.text_mid(141.0, 50.0, Face::Heading, Color::BLACK.alpha(0.3), store.page.name());
        canvas.text_mid(140.0, 48.0, Face::Heading, Color::WHITE, store.page.name());
    });
    // Which drive, and whose account.
    let (icon, name, free, _) = drive(model);
    let words = if free.is_empty() { name } else { format!("{name}  ·  {free}") };
    let wide = canvas.text_mid_right(1156.0, 34.0, Face::Body, Color::WHITE, &words);
    canvas.icon(icon, 1156.0 - wide - 20.0, 34.0, 22.0, Color::WHITE);
    let (_, who, below) = standing(store);
    let words = if store.account.is_some() && store.page != Page::Homebrew { format!("{below} as {who}") } else { format!("{who}  ·  {}", source(store.page)) };
    canvas.text_mid_right(1156.0, 62.0, Face::Small, Color::WHITE.alpha(0.82), &words);
    if !listing {
        return;
    }

    // The tabs, with the search at their end.
    let tabs = store.tabs();
    let search = Rect::new(if tabs.len() > 6 { 996.0 } else { 800.0 }, 90.0, 0.0, 34.0);
    let search = Rect::new(search.x, search.y, 1156.0 - search.x, search.h);
    let wide = |canvas: &Canvas, face: Face, gap: f32| tabs.iter().map(|tab| canvas.measure(face, &tab.name()) + gap).sum::<f32>();
    let room = search.x - 140.0 - 16.0;
    let (face, gap) = if wide(canvas, Face::Body, 30.0) <= room {
        (Face::Body, 30.0)
    } else {
        (Face::Small, ((room - wide(canvas, Face::Small, 0.0)) / tabs.len() as f32).clamp(8.0, 24.0))
    };
    let mut x = 140.0;
    for (i, tab) in tabs.iter().enumerate() {
        let name = tab.name();
        let width = canvas.measure(face, &name) + gap;
        let at = Rect::new(x, 90.0, width, 34.0);
        if i == store.tab {
            canvas.round_gradient(at, 17.0, look.chosen[0], look.chosen[1]);
            canvas.text_mid_center(at.cx(), at.cy(), face, look.edge, &name);
        } else {
            canvas.text_mid_center(at.cx(), at.cy(), face, Color::WHITE.alpha(0.88), &name);
        }
        x += width;
    }
    canvas.round_rect(search, 17.0, Color::WHITE.alpha(0.20));
    canvas.round_frame(search, 17.0, 1.0, Color::WHITE.alpha(0.45));
    button_badge(canvas, search.x + 19.0, search.cy(), 12.0, 'Y', Color::rgb(0xe0a40c), Color::WHITE);
    let words = if store.query.is_empty() { "Search" } else { &store.query };
    let words = canvas.fit(Face::Body, words, search.w - 56.0);
    canvas.text_mid(search.x + 40.0, search.cy(), Face::Body, Color::WHITE, &words);

    // The frame beside the list, and under it where the cursor is.
    if nothing(store).is_none() {
        canvas.shadow(look.panel.offset(0.0, 4.0), 12.0, 12.0, 0.20);
        canvas.round_gradient(look.panel, 12.0, Color::WHITE.alpha(0.34), Color::WHITE.alpha(0.16));
        canvas.round_frame(look.panel, 12.0, 2.5, Color::rgb(0x8a4a30).alpha(0.65));
    }
    canvas.text_mid(look.list.x + 4.0, 588.0, Face::Small, look.dim, &place_text(store));
    canvas.text_mid_right(look.list.right() - 4.0, 588.0, Face::Small, look.dim, "LB RB section  ·  LT RT jump");
    scrollbar(canvas, look, store, look.list.right() + 8.0);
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

/// The buttons, as the blades' feet have them: the drive's and the account's at
/// the left, going on and back at the right.
pub(super) fn hints(canvas: &mut Canvas, hub: bool, keys: &[(Key, &str)]) {
    let (left, right) = if hub { (164.0, 932.0) } else { (150.0, 1148.0) };
    // Start and Back stand beside the drive's button, or in its place.
    let beside = if keys.iter().any(|(key, _)| matches!(key, Key::X | Key::Y)) { left + 122.0 } else { left - 12.0 };
    for &(key, words) in keys {
        match key {
            Key::A => chrome::hint_right(canvas, right, 654.0, "A", 0x5ba313, words, true),
            Key::B => chrome::hint_right(canvas, right, 622.0, "B", 0xc8321e, words, true),
            Key::Y => chrome::hint(canvas, left, 622.0, "Y", 0xe0a40c, words, true),
            Key::X => chrome::hint(canvas, left, 654.0, "X", 0x1464c8, words, true),
            Key::Start => legend(canvas, beside, 622.0, Color::WHITE, &[(Key::Start, words)]),
            Key::Back => legend(canvas, beside, 654.0, Color::WHITE, &[(Key::Back, words)]),
            // Said under the list.
            _ => {}
        }
    }
}
