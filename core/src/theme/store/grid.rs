//! The store's grids: a tab's games, a series', the add-ons' or the homebrew's.

use super::{Look, button_badge, front, tile};
use crate::app::WIDTH;
use crate::archive::{Kind, Title};
use crate::art::Art;
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::shopart::Piece;
use crate::store::{COLUMNS, Chip, GRID_ROWS, Grid, GridOf, Store, Tile};
use crate::theme::{size_text, wrap};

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
pub(super) fn package(canvas: &mut Canvas, store: &Store, title: &Title, at: Rect) {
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

/// The tile of an add-on or title update: its game's picture, dimmed, under
/// its own name.
fn addon(canvas: &mut Canvas, art: &mut Art, store: &Store, at_title: u32, at: Rect) {
    let Some(title) = store.titles.get(at_title as usize) else { return };
    let owner = store.shop.owner(at_title);
    let colour = super::tint(title.kind);
    match owner.and_then(|owner| tile::of(art, store, owner, Piece::Front)) {
        Some(picture) => {
            let uv = tile::fill_uv(&picture, at, picture.banner);
            let shade = Color::rgb(0x6a6e76);
            canvas.image_part(at, picture.sized(at.w * canvas.scale(), at.h * canvas.scale()), uv, shade, shade);
        }
        None => {
            canvas.gradient_v(at, colour.mix(Color::BLACK, 0.40), colour.mix(Color::BLACK, 0.78));
            canvas.icon(super::icon_of(title.kind), at.cx(), at.y + at.h * 0.32, at.w * 0.34, Color::WHITE.alpha(0.55));
        }
    }
    canvas.gradient_v(Rect::new(at.x, at.y + at.h * 0.28, at.w, at.h * 0.72), Color::BLACK.alpha(0.0), Color::BLACK.alpha(0.90));
    // Its game's name is left off the front of its own, where it has it.
    let (mut name, _) = super::split_name(&title.name);
    if let Some(game) = owner.map(|owner| store.shop.products[owner as usize].name.as_str()) {
        let rest = name.get(..game.len()).filter(|start| start.eq_ignore_ascii_case(game)).map(|_| name[game.len()..].trim_start_matches([' ', '-', ':', '_']));
        name = rest.filter(|rest| !rest.is_empty()).unwrap_or(name);
    }
    let lines = wrap(canvas, Face::Small, name, at.w - 14.0, 3);
    for (n, line) in lines.iter().enumerate() {
        canvas.text_mid_center(at.cx(), at.bottom() - 14.0 - (lines.len() - 1 - n) as f32 * 18.0, Face::Small, Color::WHITE, line);
    }
    match super::state(store, title) {
        Some((colour, words)) => super::pill(canvas, at.right() - 6.0, at.y + 17.0, colour, &words),
        None => super::pill(canvas, at.right() - 6.0, at.y + 17.0, colour.mix(Color::BLACK, 0.2), if title.kind == Kind::Update { "UPDATE" } else { "ADD-ON" }),
    };
    canvas.round_frame(at, 2.0, 1.0, Color::WHITE.alpha(0.16));
}

/// A game there are trainers for, and how many: its picture, or its name
/// under the trainers' sign.
fn trained(canvas: &mut Canvas, art: &mut Art, store: &Store, id: u32, at: Rect) {
    let name = store.trained_name(id);
    match store.shop.by_id(id).filter(|&product| crate::trainers::suits(id, &store.shop.products[product as usize].name)) {
        Some(product) => tile::game(canvas, art, store, product, at),
        None => {
            canvas.gradient_v(at, Color::rgb(0x3a4352), Color::rgb(0x1b2029));
            canvas.icon(Icon::Cheat, at.cx(), at.y + at.h * 0.34, at.w * 0.34, Color::WHITE.alpha(0.85));
            let lines = wrap(canvas, Face::Label, name, at.w - 16.0, 3);
            for (n, line) in lines.iter().enumerate() {
                canvas.text_mid_center(at.cx(), at.bottom() - 16.0 - (lines.len() - 1 - n) as f32 * 20.0, Face::Label, Color::WHITE, line);
            }
            canvas.round_frame(at, 2.0, 1.0, Color::WHITE.alpha(0.16));
        }
    }
    // How many there are, under the trainers' sign.
    let words = crate::trainers::of(id).len().to_string();
    let wide = canvas.measure(Face::Label, &words) + 34.0;
    let badge = Rect::new(at.right() - wide - 6.0, at.y + 6.0, wide, 24.0);
    canvas.round_rect(badge, 12.0, Color::BLACK.alpha(0.82));
    canvas.icon(Icon::Cheat, badge.x + 16.0, badge.cy(), 17.0, Color::rgb(0xf2c32a));
    canvas.text_mid_right(badge.right() - 10.0, badge.cy(), Face::Label, Color::WHITE, &words);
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
        Tile::Addon(title) => addon(canvas, art, store, title, at),
        Tile::Trainers(id) => trained(canvas, art, store, id, at),
        Tile::Loose => {
            canvas.gradient_v(at, Color::rgb(0x3a4352), Color::rgb(0x1b2029));
            canvas.icon(Icon::File, at.cx(), at.y + at.h * 0.34, at.w * 0.34, Color::WHITE.alpha(0.85));
            canvas.text_mid_center(at.cx(), at.bottom() - 40.0, Face::Label, Color::WHITE, "Other add-ons");
            let count = store.shop.loose.len().to_string();
            canvas.text_mid_center(at.cx(), at.bottom() - 18.0, Face::Small, Color::WHITE.alpha(0.7), &count);
        }
    }
}

/// The chips, from `from` across.
fn chips(canvas: &mut Canvas, look: &Look, grid: &Grid, from: f32) {
    let y = look.content.y;
    let room = look.content.right() - from;
    let wide = |canvas: &Canvas, face: Face, pad: f32| grid.chips.iter().map(|chip| canvas.measure(face, &chip.name()) + pad + 8.0).sum::<f32>();
    // Many sit closer and smaller.
    let (face, pad) = if wide(canvas, Face::Body, 26.0) <= room { (Face::Body, 26.0) } else if wide(canvas, Face::Small, 22.0) <= room { (Face::Small, 22.0) } else { (Face::Small, 10.0) };
    let mut x = from;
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
    let thing = match grid.of {
        GridOf::Homebrew => "package",
        GridOf::Search => "result",
        _ => "game",
    };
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
        Some(Tile::Addon(at)) => store.titles.get(at as usize).map_or_else(Default::default, |title| {
            let kind = if title.kind == Kind::Update { "Title update" } else { "Add-on" };
            (title.name.to_string(), format!("{kind}  ·  {}", size_text(title.size)), None)
        }),
        Some(Tile::Loose) => ("Add-ons for games not in the list".to_string(), String::new(), None),
        Some(Tile::Trainers(id)) => {
            let here = if store.owns(id) { "  ·  on this console" } else { "" };
            (store.trained_name(id).to_string(), format!("{}{here}", crate::theme::counted(crate::trainers::of(id).len(), "trainer")), None)
        }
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
    let (x, middle) = (look.content.x, look.content.y + CHIPS / 2.0);
    if grid.of == GridOf::Search {
        // Headed by what was searched for, with any chips after it.
        let words = canvas.fit(Face::Heading, &format!("\"{}\"", grid.title), 420.0);
        let after = x + canvas.text_mid(x, middle, Face::Heading, look.ink, &words) + 24.0;
        if !grid.chips.is_empty() {
            chips(canvas, look, grid, after);
        }
    } else if grid.chips.is_empty() {
        // Named, where there are no chips to say what it is.
        canvas.text_mid(x, middle, Face::Heading, look.ink, &grid.title);
    } else {
        chips(canvas, look, grid, x);
    }
    let top = look.content.y + CHIPS + UNDER;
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
