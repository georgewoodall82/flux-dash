//! The store's tiles and cards. A tile is a square: the front of the box with
//! the header Microsoft prints across its top cut off, and a banner of our own
//! down the left in its place.

use super::{Look, tint};
use crate::archive::Kind;
use crate::art::{Art, Picture};
use crate::assets::Face;
use crate::canvas::{Canvas, Color, Rect};
use crate::covers::STORE_BANNER;
use crate::shop::{self, Item};
use crate::shopart::Piece;
use crate::store::{Have, Store};
use crate::theme::wrap;

/// The share of a tile's width that its banner takes.
const BANNER: f32 = 0.17;

/// The part of `picture` that fills `into` without being stretched, leaving
/// out `top` of its height.
pub(super) fn fill_uv(picture: &Picture, into: Rect, top: f32) -> [f32; 4] {
    let (width, height) = (picture.width.max(1.0), picture.height.max(1.0) * (1.0 - top));
    let (shape, wanted) = (width / height, into.w / into.h.max(1.0));
    if shape > wanted {
        let kept = wanted / shape;
        [(1.0 - kept) / 2.0, top, (1.0 + kept) / 2.0, 1.0]
    } else {
        let kept = shape / wanted * (1.0 - top);
        let above = top + (1.0 - top - kept) / 2.0;
        [0.0, above, 1.0, above + kept]
    }
}

/// A picture of the store's, if it has come.
pub(super) fn picture(art: &mut Art, store: &Store, id: u32, piece: Piece) -> Option<Picture> {
    store.stock.picture(id, piece).and_then(|path| art.file(&path))
}

/// The banner down the left of a tile: white and green for the console's own
/// games, orange for Arcade's, blue for Indie's.
fn banner(canvas: &mut Canvas, strip: Rect, kind: Kind) {
    let w = strip.w;
    let (words, top, foot, ink, mark) = match kind {
        Kind::Arcade => ("ARCADE", Color::rgb(0xfb8c22), Color::rgb(0xe36c0a), Color::WHITE, Color::WHITE),
        Kind::Indie => ("INDIE GAMES", Color::rgb(0x12b0ea), Color::rgb(0x0889c4), Color::WHITE, Color::WHITE),
        Kind::App => ("APP", Color::rgb(0x20aca2), Color::rgb(0x137d76), Color::WHITE, Color::WHITE),
        _ => ("XBOX 360", Color::rgb(0xf8f9f9), Color::rgb(0xc9cdcf), Color::rgb(0x4c5053), Color::rgb(0x5ea922)),
    };
    canvas.gradient_v(strip, top, foot);
    let retail = !matches!(kind, Kind::Arcade | Kind::Indie | Kind::App);
    if retail {
        // The green that curves across the head of a 360's case.
        let cap = Rect::new(strip.x, strip.y, w, w * 1.25);
        canvas.clipped(cap, |canvas| {
            canvas.circle(strip.x + w * 0.15, strip.y - w * 0.55, w * 1.55, Color::rgb(0x7cc52c));
            canvas.circle(strip.x + w * 0.02, strip.y - w * 0.75, w * 1.42, Color::rgb(0x4f9418));
        });
    }
    // A ball with a cross of light, at the foot.
    let (cx, cy, r) = (strip.cx(), strip.bottom() - w * 0.62, w * 0.30);
    canvas.circle(cx, cy, r, mark);
    let cross = if retail { Color::WHITE.alpha(0.9) } else { foot };
    for side in [-1.0, 1.0] {
        canvas.quad([[cx - r * 0.62 * side - 1.0, cy - r * 0.62], [cx - r * 0.62 * side + 1.0, cy - r * 0.62], [cx + r * 0.62 * side + 1.0, cy + r * 0.62], [cx + r * 0.62 * side - 1.0, cy + r * 0.62]], [cross; 4]);
    }
    let room = Rect::new(strip.x, strip.y + w * 1.2, w, strip.h - w * 2.4);
    canvas.sideways_up(room, 1.0, |canvas, across| {
        let scale = (w / 25.0).min(across.w / canvas.measure(Face::Label, words).max(1.0));
        canvas.sized(scale, |canvas| canvas.text_mid_center(across.cx(), across.cy(), Face::Label, ink, words));
    });
    canvas.rect(Rect::new(strip.right() - 1.0, strip.y, 1.0, strip.h), Color::BLACK.alpha(0.28));
}

/// A game's tile filling `at`, a square.
/// A picture of a game in the store, from whoever has one.
pub(super) fn of(art: &mut Art, store: &Store, product: u32, piece: Piece) -> Option<Picture> {
    store.picture_of(product, piece).and_then(|(id, piece)| picture(art, store, id, piece))
}

pub(super) fn game(canvas: &mut Canvas, art: &mut Art, store: &Store, product: u32, at: Rect) {
    let Some(found) = store.shop.products.get(product as usize) else { return };
    let strip = (at.w * BANNER).round();
    let front = Rect::new(at.x + strip, at.y, at.w - strip, at.h);
    let shown = of(art, store, product, Piece::Front);
    match shown {
        Some(picture) => {
            let scale = canvas.scale();
            // A scan of a box has its banner a little higher or lower than the
            // store's picture: where it was found, that is what is cut.
            let banner = if picture.banner > 0.0 { picture.banner } else { STORE_BANNER };
            let uv = fill_uv(&picture, front, banner);
            canvas.image_part(front, picture.sized(front.w * scale, front.h * scale), uv, Color::WHITE, Color::WHITE);
        }
        None => {
            let colour = tint(found.kind);
            canvas.gradient_v(front, colour.mix(Color::BLACK, 0.45), colour.mix(Color::BLACK, 0.80));
            canvas.icon(super::icon_of(found.kind), front.cx(), front.y + front.h * 0.30, front.w * 0.34, Color::WHITE.alpha(0.35));
            let lines = wrap(canvas, Face::Small, &found.name, front.w - 12.0, if at.h > 140.0 { 3 } else { 2 });
            for (n, line) in lines.iter().enumerate() {
                canvas.text_mid_center(front.cx(), front.y + front.h * 0.56 + n as f32 * 19.0, Face::Small, Color::WHITE, line);
            }
        }
    }
    banner(canvas, Rect::new(at.x, at.y, strip, at.h), found.kind);
    canvas.round_frame(at, 2.0, 1.0, Color::WHITE.alpha(0.16));
}

/// What is said on a tile of how its game stands.
pub(super) fn standing(canvas: &mut Canvas, store: &Store, product: u32, at: Rect) {
    let (words, colour) = match store.having(product) {
        Have::No => return,
        Have::Installed => {
            let (cx, cy) = (at.right() - 14.0, at.y + 14.0);
            canvas.circle(cx, cy, 11.0, Color::rgb(0x3f8c0f));
            super::stroke(canvas, [cx - 5.0, cy], [cx - 1.5, cy + 4.0], 2.6, Color::WHITE);
            super::stroke(canvas, [cx - 2.0, cy + 4.0], [cx + 5.5, cy - 4.0], 2.6, Color::WHITE);
            return;
        }
        Have::Part(here, wanted) => (format!("{here}/{wanted} DISCS"), Color::rgb(0x3f8c0f)),
        Have::Waiting => ("WAITING".to_string(), Color::rgb(0x5a626c)),
        Have::Downloading(fraction) => (format!("{}%", (fraction * 100.0) as u32), Color::rgb(0x2f6fd0)),
    };
    super::pill(canvas, at.right() - 6.0, at.y + 17.0, colour, &words);
}

/// The frame and lift of the tile or card the cursor is on: where to draw it.
pub(super) fn lifted(canvas: &mut Canvas, look: &Look, at: Rect) -> Rect {
    let at = at.inset(-6.0);
    canvas.shadow(at.offset(0.0, 8.0), 6.0, 22.0, 0.55);
    canvas.round_rect(at.inset(-4.0), 6.0, look.edge);
    at
}

/// The colours of the publishers' cards, which have no picture.
const PUBLISHER_COLOURS: [u32; 14] = [0x107c10, 0x2b2b30, 0x1c1c66, 0x1765b8, 0xd99a00, 0x0b4ea2, 0x1257a6, 0x9c1b1f, 0x1a4f8b, 0xb01a1a, 0x20262e, 0xa3122a, 0xc4461a, 0x1b5fb4];

/// A series' or publisher's card.
pub(super) fn card(canvas: &mut Canvas, art: &mut Art, store: &Store, item: Item, at: Rect) {
    match item {
        Item::Series(series) => {
            let picture = store.shop.face(series).and_then(|at| of(art, store, at, Piece::Back));
            match picture {
                Some(picture) => {
                    let uv = fill_uv(&picture, at, 0.0);
                    canvas.image_part(at, picture.sized(at.w * canvas.scale(), at.h * canvas.scale()), uv, Color::WHITE, Color::WHITE);
                }
                None => canvas.gradient_v(at, Color::rgb(0x333a46), Color::rgb(0x171a21)),
            }
            canvas.gradient_v(Rect::new(at.x, at.y + at.h * 0.35, at.w, at.h * 0.65), Color::BLACK.alpha(0.0), Color::BLACK.alpha(0.86));
            let name = canvas.fit(Face::Heading, shop::SERIES[series as usize].0, at.w - 24.0);
            canvas.text_mid(at.x + 14.0, at.bottom() - 23.0, Face::Heading, Color::WHITE, &name);
        }
        Item::Publisher(publisher) => {
            let colour = Color::rgb(PUBLISHER_COLOURS[publisher as usize % PUBLISHER_COLOURS.len()]);
            canvas.gradient_v(at, colour.mix(Color::WHITE, 0.10), colour.mix(Color::BLACK, 0.45));
            canvas.glow(at.x + at.w * 0.8, at.y, at.w, at.h * 1.2, Color::WHITE.alpha(0.14));
            let name = canvas.fit(Face::Heading, shop::PUBLISHERS[publisher as usize].0, at.w - 24.0);
            canvas.text_mid_center(at.cx(), at.cy(), Face::Heading, Color::WHITE, &name);
        }
        Item::Game(product) => game(canvas, art, store, product, at),
    }
    canvas.round_frame(at, 2.0, 1.0, Color::WHITE.alpha(0.16));
}

/// How wide [`stars`] are.
pub(super) const STARS: f32 = 5.0 * STAR;
const STAR: f32 = 18.0;

/// Five stars for a rating out of five in hundredths, from `x`: how wide.
pub(super) fn stars(canvas: &mut Canvas, x: f32, cy: f32, rating: u16, lit: Color, unlit: Color) -> f32 {
    crate::theme::stars(canvas, x, cy, STAR, rating, lit, unlit);
    STARS
}

/// A count of add-ons in a corner of a tile.
pub(super) fn count(canvas: &mut Canvas, at: Rect, count: usize) {
    let words = format!("+{count}");
    let wide = canvas.measure(Face::Label, &words) + 18.0;
    let badge = Rect::new(at.right() - wide - 6.0, at.bottom() - 30.0, wide, 24.0);
    canvas.round_rect(badge, 12.0, Color::BLACK.alpha(0.82));
    canvas.text_mid_center(badge.cx(), badge.cy(), Face::Label, Color::WHITE, &words);
}
