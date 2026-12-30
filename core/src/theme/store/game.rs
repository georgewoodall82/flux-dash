//! A game's page in the store: its tile and what it is, what can be done with
//! it, what it is about with pictures from it, and games like it.

use super::{Look, front, tile};
use crate::app::{HEIGHT, WIDTH};
use crate::art::Art;
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::shopart::Piece;
use crate::store::{Act, Area, Game, Have, Store};
use crate::theme::{size_text, wrap};

const TILE: f32 = 212.0;
/// Between the screenshots, and the lines of each column of what the game is
/// about.
const GAP: f32 = 14.0;
const LINES: usize = 4;
const BETWEEN: f32 = 48.0;
/// How far the page goes up to show the games like this one.
const RISE: f32 = 240.0;
const LIKE: f32 = 134.0;

/// The game's wide picture, faint behind its page.
pub(super) fn wallpaper(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, product: u32) {
    let Some(picture) = tile::of(art, store, product, Piece::Back) else { return };
    let screen = Rect::new(0.0, 0.0, WIDTH, HEIGHT);
    let uv = tile::fill_uv(&picture, screen, 0.0);
    let faint = Color::WHITE.alpha(look.wallpaper);
    canvas.image_part(screen, picture.texture, uv, faint, faint.alpha(look.wallpaper * 0.15));
}

fn button_words(store: &Store, product: u32, act: Act) -> (Option<Icon>, String) {
    match act {
        Act::Play(_) => (Some(Icon::Play), "Play".to_string()),
        Act::Addons(count) => (Some(Icon::Gamepad), format!("Add-ons ({count})")),
        Act::Get => match store.having(product) {
            Have::No => (None, "Get".to_string()),
            Have::Installed => (None, "Installed".to_string()),
            Have::Part(..) => (None, "Get more discs".to_string()),
            Have::Waiting => (Some(Icon::Clock), "Waiting".to_string()),
            Have::Downloading(fraction) => (Some(Icon::Clock), format!("Downloading {}%", (fraction * 100.0) as u32)),
        },
    }
}

fn buttons(canvas: &mut Canvas, store: &Store, look: &Look, game: &Game, x: f32, y: f32) {
    let mut x = x;
    for (i, act) in store.acts(game.product).into_iter().enumerate() {
        let (icon, words) = button_words(store, game.product, act);
        let extra = if icon.is_some() { 30.0 } else { 0.0 };
        let at = Rect::new(x, y, (canvas.measure(Face::Body, &words) + extra + 56.0).max(150.0), 46.0);
        let chosen = game.area == Area::Buttons && game.at == i;
        if chosen {
            canvas.round_rect(at.inset(-4.0), 27.0, look.edge);
        }
        let ink = if chosen {
            canvas.round_gradient(at, 23.0, look.accent[0], look.accent[1]);
            look.on_accent
        } else {
            canvas.round_gradient(at, 23.0, look.plain[0], look.plain[1]);
            look.ink
        };
        let wide = canvas.measure(Face::Body, &words) + extra;
        let left = at.cx() - wide / 2.0;
        if let Some(icon) = icon {
            canvas.icon(icon, left + 10.0, at.cy(), 20.0, ink);
        }
        canvas.text_mid(left + extra, at.cy(), Face::Body, ink, &words);
        x += at.w + 16.0;
    }
}

/// How much there is to fetch, and in how many releases and discs.
fn size_line(store: &Store, product: u32) -> String {
    let Some(found) = store.shop.products.get(product as usize) else { return String::new() };
    match found.set {
        Some(set) => {
            let set = set as usize;
            let (versions, discs) = store.shape(set);
            let mut parts = vec![format!("{} to download", size_text(super::set_size(store, set)))];
            if discs > 1 {
                parts.push(format!("{discs} discs"));
            }
            if versions > 1 {
                parts.push(format!("{versions} releases"));
            }
            parts.join("  ·  ")
        }
        None => store.titles.get(found.lead as usize).map_or_else(String::new, |title| format!("{} to download", size_text(title.size))),
    }
}

fn head(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, game: &Game, y: f32) {
    let Some(found) = store.shop.products.get(game.product as usize) else { return };
    let at = Rect::new(look.content.x, y + 4.0, TILE, TILE);
    canvas.shadow(at.offset(0.0, 10.0), 6.0, 26.0, 0.55);
    tile::game(canvas, art, store, game.product, at);
    let x = at.right() + 34.0;
    let room = look.content.right() - x;
    let name = canvas.fit(Face::Title, &found.name, room);
    canvas.text_mid(x - 2.0, y + 28.0, Face::Title, look.ink, &name);
    let publisher = store.shop.facts(game.product).map_or("", |facts| facts.publisher);
    let mut made = front::made(store, game.product);
    if !publisher.is_empty() && !made.contains(publisher) {
        made = if made.is_empty() { publisher.to_string() } else { format!("{made}  ·  {publisher}") };
    }
    let made = canvas.fit(Face::Body, &made, room);
    canvas.text_mid(x, y + 74.0, Face::Body, look.dim, &made);
    if let Some(facts) = store.shop.facts(game.product).filter(|facts| facts.ratings > 0) {
        let wide = tile::stars(canvas, x, y + 108.0, facts.rating, look.star, look.ink.alpha(0.18));
        let words = format!("{:.1}  ·  {} ratings", f32::from(facts.rating) / 100.0, grouped(facts.ratings));
        canvas.text_mid(x + wide + 14.0, y + 108.0, Face::Small, look.dim, &words);
    }
    let size = canvas.fit(Face::Small, &size_line(store, game.product), room);
    canvas.text_mid(x, y + 138.0, Face::Small, look.dim, &size);
    buttons(canvas, store, look, game, x, y + 166.0);
}

/// "424,088".
fn grouped(number: u32) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// Pictures from the game side by side, and what it is about under them.
fn middle(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, game: &Game, y: f32) {
    let content = look.content;
    let Some(found) = store.shop.products.get(game.product as usize) else { return };
    let theirs = store.shop.theirs(game.product);
    if found.id.is_none() && theirs.is_none() {
        canvas.text_mid(content.x, y + 14.0, Face::Small, look.dim, "Nothing is known of this one but its name.");
        return;
    }
    let count = store.shots(game.product);
    let width = (content.w - 3.0 * GAP) / 4.0;
    let height = (width * 9.0 / 16.0).round();
    let mut chosen = None;
    for (i, n) in (1..=4u8).filter(|&n| n <= count).enumerate() {
        let at = Rect::new(content.x + i as f32 * (width + GAP), y, width, height);
        if game.area == Area::Shots && game.at == i {
            chosen = Some((at, n));
            continue;
        }
        shot(canvas, art, store, look, game.product, n, at);
    }
    if let Some((at, n)) = chosen {
        let at = tile::lifted(canvas, look, at);
        shot(canvas, art, store, look, game.product, n, at);
    }

    let top = if count == 0 { y } else { y + height + 16.0 };
    canvas.text_mid(content.x, top + 12.0, Face::Heading, look.dim, "About");
    // Microsoft's words come first, and LaunchBox's where it has none.
    let told = found.id.map(|id| art.details.get(id).about.clone()).filter(|about| !about.is_empty());
    let waiting = found.id.is_some_and(|id| !store.stock.told(id)) && store.stock.busy();
    let about = told.unwrap_or_else(|| match theirs.map(|theirs| theirs.about).filter(|about| !about.is_empty()) {
        _ if waiting => "Fetching what it is about…".to_string(),
        Some(about) => about.to_string(),
        None => "There is no description of it.".to_string(),
    });
    let column = (content.w - BETWEEN) / 2.0;
    let lines = wrap(canvas, Face::Small, &about, column, 2 * LINES);
    // A few lines stay in one column; more are shared evenly between two.
    let each = if lines.len() <= LINES { LINES } else { lines.len().div_ceil(2) };
    for (n, line) in lines.iter().enumerate() {
        let x = content.x + (n / each) as f32 * (column + BETWEEN);
        canvas.text_mid(x, top + 42.0 + (n % each) as f32 * 23.0, Face::Small, look.ink.alpha(look.ink.a * 0.92), line);
    }
}

fn shot(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, product: u32, n: u8, at: Rect) {
    match tile::of(art, store, product, Piece::Shot(n)) {
        Some(picture) => {
            let uv = tile::fill_uv(&picture, at, 0.0);
            canvas.image_part(at, picture.sized(at.w * canvas.scale(), at.h * canvas.scale()), uv, Color::WHITE, Color::WHITE);
        }
        None => canvas.rect(at, look.well),
    }
    canvas.round_frame(at, 2.0, 1.0, Color::WHITE.alpha(0.16));
}

fn similar(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, game: &Game, y: f32) {
    if game.similar.is_empty() {
        return;
    }
    canvas.text_mid(look.content.x, y + 12.0, Face::Heading, if game.area == Area::Similar { look.ink } else { look.dim }, "More like this");
    let gap = (look.content.w - 7.0 * LIKE) / 6.0;
    let place = |i: usize| Rect::new(look.content.x + i as f32 * (LIKE + gap), y + 40.0, LIKE, LIKE);
    let cursor = (game.area == Area::Similar).then_some(game.at);
    for (i, &product) in game.similar.iter().enumerate() {
        if Some(i) != cursor {
            tile::game(canvas, art, store, product, place(i));
            tile::standing(canvas, store, product, place(i));
        }
    }
    if let Some(i) = cursor.filter(|&i| i < game.similar.len()) {
        let product = game.similar[i];
        let at = tile::lifted(canvas, look, place(i));
        tile::game(canvas, art, store, product, at);
        tile::standing(canvas, store, product, at);
        let name = canvas.fit(Face::Body, &store.shop.products[product as usize].name, look.content.w);
        canvas.text_mid(look.content.x, at.bottom() + 28.0, Face::Body, look.ink, &name);
    }
}

pub(super) fn draw(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, game: &Game) {
    let view = Rect::new(0.0, look.content.y - 8.0, WIDTH, look.content.h + 12.0);
    let y = look.content.y - RISE * game.scroll.value;
    canvas.clipped(view, |canvas| {
        head(canvas, art, store, look, game, y);
        middle(canvas, art, store, look, game, y + 236.0);
        similar(canvas, art, store, look, game, y + 564.0);
    });
}

/// A screenshot over the whole screen.
pub(super) fn screenshot(canvas: &mut Canvas, art: &mut Art, store: &Store, product: u32, n: u8) {
    canvas.rect(Rect::new(0.0, 0.0, WIDTH, HEIGHT), Color::rgb(0x020203));
    let at = Rect::centered(WIDTH / 2.0, 344.0, 1152.0, 648.0);
    match tile::of(art, store, product, Piece::Shot(n)) {
        Some(picture) => canvas.image(at, picture.texture, Color::WHITE),
        None => canvas.text_mid_center(at.cx(), at.cy(), Face::Body, Color::WHITE.alpha(0.6), "Fetching…"),
    }
    let count = store.shots(product);
    let name = &store.shop.products[product as usize].name;
    let words = format!("{name}  ·  {n} of {count}");
    canvas.text_mid_right(WIDTH - 64.0, 694.0, Face::Small, Color::WHITE.alpha(0.7), &words);
}
