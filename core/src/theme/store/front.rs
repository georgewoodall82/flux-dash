//! The store's front page: rows to go down, each to go along.

use super::{Look, tile};
use crate::app::WIDTH;
use crate::art::Art;
use crate::assets::Face;
use crate::canvas::{Canvas, Color, Rect};
use crate::config::ThemeKind;
use crate::shop::{Item, Shelf, Style};
use crate::shopart::Piece;
use crate::store::{CARDS, Front, Store, TILES};

const TILE: f32 = 150.0;
const CARD: [f32; 2] = [276.0, 126.0];
/// The large game's height, and so that of the two tiles over two beside it.
const HERO: f32 = 278.0;
/// A row's name stands this high over it, and the next row this far under.
const NAMED: f32 = 38.0;
const BETWEEN: f32 = 20.0;

fn height(shelf: &Shelf) -> f32 {
    NAMED + BETWEEN + match shelf.style {
        Style::Hero => HERO,
        Style::Tiles => TILE,
        Style::Cards => CARD[1],
    }
}

/// How far down the page is at `row`, which may be between two.
fn down(shelves: &[Shelf], row: f32) -> f32 {
    let whole = row.max(0.0) as usize;
    let above: f32 = shelves.iter().take(whole).map(height).sum();
    above + shelves.get(whole).map_or(0.0, height) * row.fract().max(0.0)
}

/// Who made a game and what kind it is, in a line.
pub(super) fn made(store: &Store, product: u32) -> String {
    let Some(facts) = store.shop.facts(product) else { return String::new() };
    let year = facts.released.get(..4).unwrap_or_default();
    let genre = facts.genres.split(',').next().unwrap_or_default();
    [facts.developer, genre, year].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("  ·  ")
}

/// Beside the name of the row the cursor is on: what it is on.
fn about(canvas: &mut Canvas, store: &Store, look: &Look, item: Item, left: f32, right: f32, cy: f32) {
    let Item::Game(product) = item else { return };
    let Some(found) = store.shop.products.get(product as usize) else { return };
    let mut right = right;
    if let Some(facts) = store.shop.facts(product).filter(|facts| facts.ratings > 0) {
        tile::stars(canvas, right - tile::STARS, cy, facts.rating, look.star, look.ink.alpha(0.18));
        right -= tile::STARS + 15.0;
    }
    let made = made(store, product);
    if !made.is_empty() {
        let words = canvas.fit(Face::Small, &made, (right - left) * 0.55);
        right -= canvas.text_mid_right(right, cy, Face::Small, look.dim, &words) + 16.0;
    }
    let name = canvas.fit(Face::Body, &found.name, right - left);
    canvas.text_mid_right(right, cy, Face::Body, look.ink, &name);
}

/// The large game, over its wide picture.
fn hero(canvas: &mut Canvas, art: &mut Art, store: &Store, product: u32, at: Rect) {
    let Some(found) = store.shop.products.get(product as usize) else { return };
    let wide = tile::of(art, store, product, Piece::Back);
    match wide {
        Some(picture) => {
            let uv = tile::fill_uv(&picture, at, 0.0);
            canvas.image_part(at, picture.sized(at.w * canvas.scale(), at.h * canvas.scale()), uv, Color::WHITE, Color::WHITE);
        }
        None => {
            let colour = super::tint(found.kind);
            canvas.gradient_v(at, colour.mix(Color::BLACK, 0.45), colour.mix(Color::BLACK, 0.82));
            let size = at.h * 0.62;
            tile::game(canvas, art, store, product, Rect::new(at.right() - size - 40.0, at.y + 30.0, size, size));
        }
    }
    canvas.gradient_v(Rect::new(at.x, at.y + at.h * 0.42, at.w, at.h * 0.58), Color::BLACK.alpha(0.0), Color::BLACK.alpha(0.88));
    let (x, room) = (at.x + 24.0, at.w - 48.0);
    let name = canvas.fit(Face::Title, &found.name, room);
    canvas.text_mid(x, at.bottom() - 62.0, Face::Title, Color::WHITE, &name);
    let made = canvas.fit(Face::Small, &made(store, product), room - 110.0);
    let after = canvas.text_mid(x, at.bottom() - 24.0, Face::Small, Color::WHITE.alpha(0.86), &made);
    if let Some(facts) = store.shop.facts(product) {
        tile::stars(canvas, x + after + 18.0, at.bottom() - 24.0, facts.rating, crate::theme::GOLD, Color::WHITE.alpha(0.28));
    }
    canvas.round_frame(at, 2.0, 1.0, Color::WHITE.alpha(0.16));
}

/// Where the `n`th of the large game and the four beside it stands.
fn hero_place(at: Rect, n: usize) -> Rect {
    let size = (HERO - 14.0) / 2.0;
    let beside = 2.0 * size + 14.0;
    if n == 0 {
        return Rect::new(at.x, at.y, at.w - beside - 18.0, HERO);
    }
    let (column, row) = (((n - 1) % 2) as f32, ((n - 1) / 2) as f32);
    Rect::new(at.right() - beside + column * (size + 14.0), at.y + row * (size + 14.0), size, size)
}

fn shelf(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, front: &Front, row: usize, y: f32) {
    let shelf = &front.shelves[row];
    let on = row == front.row;
    let title = canvas.fit(Face::Heading, &shelf.title, 480.0);
    let named = canvas.text_mid(look.content.x, y + NAMED / 2.0 - 2.0, Face::Heading, if on { look.ink } else { look.dim }, &title);
    let col = front.cols[row];
    if on && let Some(&item) = shelf.items.get(col) {
        about(canvas, store, look, item, look.content.x + named + 32.0, look.content.right(), y + NAMED / 2.0 - 2.0);
    }
    let y = y + NAMED;
    let draw = |canvas: &mut Canvas, art: &mut Art, n: usize, at: Rect| match (shelf.style, shelf.items[n]) {
        (Style::Hero, Item::Game(product)) if n == 0 => hero(canvas, art, store, product, at),
        (_, Item::Game(product)) => {
            tile::game(canvas, art, store, product, at);
            tile::standing(canvas, store, product, at);
        }
        (_, item) => tile::card(canvas, art, store, item, at),
    };
    let place = |n: usize| -> Rect {
        match shelf.style {
            Style::Hero => hero_place(Rect::new(look.content.x, y, look.content.w, HERO), n),
            Style::Tiles | Style::Cards => {
                let [w, h] = if shelf.style == Style::Cards { CARD } else { [TILE, TILE] };
                let across = if shelf.style == Style::Cards { CARDS } else { TILES };
                let gap = (look.content.w - across as f32 * w) / (across - 1) as f32;
                Rect::new(look.content.x + (n as f32 - front.slides[row].value) * (w + gap), y, w, h)
            }
        }
    };
    let seen = |at: Rect| at.right() > 0.0 && at.x < WIDTH;
    for n in 0..shelf.items.len() {
        if !(on && n == col) && seen(place(n)) {
            draw(canvas, art, n, place(n));
        }
    }
    // Over its neighbours.
    if on && col < shelf.items.len() {
        let at = tile::lifted(canvas, look, place(col));
        draw(canvas, art, col, at);
    }
}

pub(super) fn draw(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, front: &Front) {
    // Where the pages stand on a slate, the rows run to its edges and no
    // further.
    let (left, width) = if look.theme == ThemeKind::Nxe { (look.content.x - 26.0, look.content.w + 52.0) } else { (0.0, WIDTH) };
    let view = Rect::new(left, look.content.y - 6.0, width, look.content.h + 12.0);
    let offset = down(&front.shelves, front.scroll.value);
    canvas.clipped(view, |canvas| {
        let mut y = look.content.y - offset;
        for row in 0..front.shelves.len() {
            let tall = height(&front.shelves[row]);
            // A row is not begun where only the top of its name would show.
            if y + tall > view.y && y + NAMED + 24.0 < view.bottom() {
                shelf(canvas, art, store, look, front, row, y);
            }
            y += tall;
        }
    });
}
