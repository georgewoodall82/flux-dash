//! The store's grids: a tab's games, a series', the add-ons' or the homebrew's.

use super::{Look, button_badge, front, tile};
use crate::app::WIDTH;
use crate::archive::Title;
use crate::art::Art;
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::store::{COLUMNS, Chip, GRID_ROWS, Grid, GridOf, Store, Tile};
use crate::theme::wrap;

const TILE: f32 = 146.0;
const GAP_DOWN: f32 = 13.0;
/// The chips' row, and the space under it.
const CHIPS: f32 = 32.0;
const UNDER: f32 = 11.0;

fn place(look: &Look, grid: &Grid, top: f32, n: usize) -> Rect {
    let gap = (look.content.w - COLUMNS as f32 * TILE) / (COLUMNS - 1) as f32;
    let (column, row) = (n % COLUMNS, n / COLUMNS);
    Rect::new(look.content.x + column as f32 * (TILE + gap), top + (row as f32 - grid.scroll.value) * (TILE + GAP_DOWN), TILE, TILE)
}

/// The sign and colour of a package, by the list it is in.
fn sign(title: &Title) -> (Icon, Color) {
    let category = title.brew.as_ref().map_or("", |package| package.category.as_str());
    match category {
        "Emulators" => (Icon::Emulator, Color::rgb(0x8552cc)),
        "Dashboards" => (Icon::Home, Color::rgb(0x2f74c8)),
        "Games" => (Icon::Gamepad, Color::rgb(0x4c9a1c)),
        "LIVE" => (Icon::Network, Color::rgb(0xd0761a)),
        "Other" => (Icon::Gear, Color::rgb(0x64707e)),
        _ => (super::icon_of(title.kind), super::tint(title.kind)),
    }
}

/// A homebrew package's tile: its kind's colour and sign, and its name.
fn package(canvas: &mut Canvas, store: &Store, title: &Title, at: Rect) {
    let (icon, colour) = sign(title);
    canvas.gradient_v(at, colour.mix(Color::BLACK, 0.18), colour.mix(Color::BLACK, 0.68));
    canvas.glow(at.cx(), at.y + at.h * 0.35, at.w * 1.1, at.h * 0.8, colour.mix(Color::WHITE, 0.2).alpha(0.35));
    canvas.icon(icon, at.cx(), at.y + at.h * 0.34, at.w * 0.40, Color::WHITE.alpha(0.90));
    let lines = wrap(canvas, Face::Label, &title.name, at.w - 16.0, 2);
    for (n, line) in lines.iter().enumerate() {
        canvas.text_mid_center(at.cx(), at.bottom() - 16.0 - (lines.len() - 1 - n) as f32 * 20.0, Face::Label, Color::WHITE, line);
    }
    if store.has_update(title) {
        super::pill(canvas, at.right() - 6.0, at.y + 17.0, Color::rgb(0xc98511), "UPDATE");
    } else if store.is_installed(title) {
        super::pill(canvas, at.right() - 6.0, at.y + 17.0, Color::rgb(0x3f8c0f), "INSTALLED");
    } else if store.is_queued(title) {
        super::pill(canvas, at.right() - 6.0, at.y + 17.0, Color::rgb(0x2f6fd0), "COMING");
    }
    canvas.round_frame(at, 2.0, 1.0, Color::WHITE.alpha(0.16));
}

fn draw_tile(canvas: &mut Canvas, art: &mut Art, store: &Store, grid: &Grid, n: usize, at: Rect) {
    match grid.tiles[n] {
        Tile::Game(product) => {
            tile::game(canvas, art, store, product, at);
            if grid.of == GridOf::Addons {
                tile::count(canvas, at, store.shop.products[product as usize].addons.len());
            } else {
                tile::standing(canvas, store, product, at);
            }
        }
        Tile::Package(at_brew) => {
            if let Some(title) = store.brew.get(at_brew as usize) {
                package(canvas, store, title, at);
            }
        }
        Tile::Loose => {
            canvas.gradient_v(at, Color::rgb(0x3a4352), Color::rgb(0x1b2029));
            canvas.icon(Icon::File, at.cx(), at.y + at.h * 0.34, at.w * 0.34, Color::WHITE.alpha(0.85));
            canvas.text_mid_center(at.cx(), at.bottom() - 40.0, Face::Label, Color::WHITE, "Other add-ons");
            let count = store.shop.loose.len().to_string();
            canvas.text_mid_center(at.cx(), at.bottom() - 18.0, Face::Small, Color::WHITE.alpha(0.7), &count);
        }
    }
}

fn chips(canvas: &mut Canvas, look: &Look, grid: &Grid) {
    let y = look.content.y;
    let wide = |canvas: &Canvas, face: Face, pad: f32| grid.chips.iter().map(|chip| canvas.measure(face, &chip.name()) + pad + 8.0).sum::<f32>();
    // Many sit closer and smaller.
    let (face, pad) = if wide(canvas, Face::Body, 26.0) <= look.content.w { (Face::Body, 26.0) } else if wide(canvas, Face::Small, 22.0) <= look.content.w { (Face::Small, 22.0) } else { (Face::Small, 10.0) };
    let mut x = look.content.x;
    for (i, chip) in grid.chips.iter().enumerate() {
        let name = chip.name();
        let at = Rect::new(x, y, canvas.measure(face, &name) + pad, CHIPS);
        let chosen = i == grid.chip;
        if chosen && grid.on_chips {
            canvas.round_rect(at.inset(-3.0), CHIPS / 2.0 + 3.0, look.edge);
        }
        let ink = if chosen {
            canvas.round_gradient(at, CHIPS / 2.0, look.chosen[0], look.chosen[1]);
            look.on_chosen
        } else {
            canvas.round_rect(at, CHIPS / 2.0, look.well);
            if matches!(chip, Chip::Updates(_)) { look.amber } else { look.ink }
        };
        canvas.text_mid_center(at.cx(), at.cy(), face, ink, &name);
        x += at.w + 8.0;
    }
}

/// Under the grid: what the cursor is on, how many there are and in what
/// order.
fn foot(canvas: &mut Canvas, store: &Store, look: &Look, grid: &Grid, cy: f32) {
    let (x, mut right) = (look.content.x, look.content.right());
    let count = grid.tiles.iter().filter(|tile| !matches!(tile, Tile::Loose)).count();
    let thing = if grid.of == GridOf::Homebrew { "package" } else { "game" };
    right -= canvas.text_mid_right(right, cy, Face::Small, look.dim, &crate::theme::counted(count, thing));
    if matches!(grid.of, GridOf::Aisle(_) | GridOf::Collection(_)) {
        right -= 22.0 + canvas.text_mid_right(right - 22.0, cy, Face::Small, look.ink, grid.order.name());
        button_badge(canvas, right - 18.0, cy, 11.0, 'X', Color::rgb(0x1464c8), Color::WHITE);
        right -= 40.0;
    }
    if grid.on_chips {
        return;
    }
    let (name, more, rating) = match grid.tile() {
        Some(Tile::Game(product)) => {
            let found = &store.shop.products[product as usize];
            let more = if grid.of == GridOf::Addons { crate::theme::counted(found.addons.len(), "add-on") } else { front::made(store, product) };
            (found.name.clone(), more, store.shop.facts(product).filter(|facts| facts.ratings > 0).map(|facts| facts.rating))
        }
        Some(Tile::Package(at)) => store.brew.get(at as usize).map_or_else(Default::default, |title| (title.name.to_string(), title.brew.as_ref().map_or_else(String::new, |package| super::by_line(package)), None)),
        Some(Tile::Loose) => ("Add-ons for games not in the list".to_string(), String::new(), None),
        None => return,
    };
    let room = right - x - 24.0;
    let name = canvas.fit(Face::Body, &name, room * 0.55);
    let mut at = x + canvas.text_mid(x, cy, Face::Body, look.ink, &name) + 16.0;
    let more = canvas.fit(Face::Small, &more, (right - at - tile::STARS - 24.0).max(0.0));
    at += canvas.text_mid(at, cy, Face::Small, look.dim, &more) + 16.0;
    if let Some(rating) = rating {
        tile::stars(canvas, at, cy, rating, look.star, look.ink.alpha(0.18));
    }
}

pub(super) fn draw(canvas: &mut Canvas, art: &mut Art, store: &Store, look: &Look, grid: &Grid) {
    let top = if grid.chips.is_empty() {
        // Named, where there are no chips to say what it is.
        canvas.text_mid(look.content.x, look.content.y + CHIPS / 2.0, Face::Heading, look.ink, &grid.title);
        look.content.y + CHIPS + UNDER
    } else {
        chips(canvas, look, grid);
        look.content.y + CHIPS + UNDER
    };
    let rows = GRID_ROWS as f32;
    let tall = rows * TILE + (rows - 1.0) * GAP_DOWN;
    let view = Rect::new(0.0, top - 10.0, WIDTH, tall + 18.0);
    let cursor = (!grid.on_chips).then_some(grid.at);
    canvas.clipped(view, |canvas| {
        for n in 0..grid.tiles.len() {
            let at = place(look, grid, top, n);
            if Some(n) != cursor && at.bottom() > view.y && at.y < view.bottom() {
                draw_tile(canvas, art, store, grid, n, at);
            }
        }
        if let Some(n) = cursor.filter(|&n| n < grid.tiles.len()) {
            let at = tile::lifted(canvas, look, place(look, grid, top, n));
            draw_tile(canvas, art, store, grid, n, at);
        }
    });
    if grid.tiles.is_empty() {
        canvas.text_mid_center(look.content.cx(), top + tall / 2.0, Face::Heading, look.dim, "Nothing here");
    }
    foot(canvas, store, look, grid, look.content.bottom() - 9.0);
}
