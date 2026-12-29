//! Games as a list, as the Blades dashboard showed them: names down the left
//! with who made them, and on the right a picture from the chosen one with what
//! it is about underneath.

use crate::app::Model;
use crate::art::Art;
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::library::{Category, Game};
use crate::theme;

const ROW: f32 = 70.0;

/// The store knows nothing of homebrew, whose title ids are made up.
fn store_id(game: &Game) -> Option<u32> {
    game.title_id.filter(|&id| id != 0 && matches!(game.category, Category::Xbox360 | Category::Arcade | Category::Originals))
}

/// A rectangle with its top left and bottom right corners cut.
pub fn chamfered(canvas: &mut Canvas, rect: Rect, cut: f32, color: Color) {
    let (left, top, right, foot) = (rect.x, rect.y, rect.right(), rect.bottom());
    canvas.polygon(&[[left + cut, top], [right, top], [right, foot - cut], [right - cut, foot], [left, foot], [left, top + cut]], color);
}

/// A thin dark line with a light one under it, as between the rows of a list.
pub fn rule(canvas: &mut Canvas, x: f32, y: f32, width: f32, strength: f32) {
    canvas.rect(Rect::new(x, y, width, 2.0), Color::BLACK.alpha(0.34 * strength));
    canvas.rect(Rect::new(x, y + 2.0, width, 1.0), Color::WHITE.alpha(0.16 * strength));
}

fn tag(category: Category) -> &'static str {
    match category {
        Category::Xbox360 => "XBOX 360",
        Category::Arcade => "ARCADE",
        Category::Originals => "XBOX",
        Category::Homebrew => "HOMEBREW",
        Category::Emulators => "EMULATOR",
    }
}

/// Draws `games` in `area`, scrolled to `pos`, all of it `fade` opaque. The
/// names start `drop` below its top, under whatever stands above them.
pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model, games: &[usize], pos: f32, area: Rect, drop: f32, fade: f32) {
    if games.is_empty() {
        return;
    }
    let before = canvas.opacity;
    canvas.opacity = before * fade;
    let below = area.y + drop;
    let visible = ((area.h - drop) / ROW).floor().max(1.0);
    let top = (pos - ((visible - 1.0) / 2.0).floor()).clamp(0.0, (games.len() as f32 - visible).max(0.0));
    let column = (area.w * 0.57).round();
    let rows = Rect::new(area.x, below, column, visible * ROW);
    let row_at = |place: f32| Rect::new(area.x, below + (place - top) * ROW, column, ROW);
    let chosen = (pos.round().max(0.0) as usize).min(games.len() - 1);
    let first = top.floor() as usize;
    let shown = first..(first + visible as usize + 1).min(games.len());
    canvas.clipped(rows, |canvas| {
        // The chosen row is lit; the others sit a little darker than the panel.
        let lit = row_at(pos);
        canvas.gradient_v(Rect::new(lit.x, lit.y, lit.w, lit.h - 2.0), Color::WHITE.alpha(0.34), Color::WHITE.alpha(0.10));
        canvas.rect(Rect::new(lit.x, lit.y, lit.w, 1.5), Color::WHITE.alpha(0.55));
        for place in shown.clone() {
            let row = row_at(place as f32);
            let (index, game) = (games[place], &model.games[games[place]]);
            if place != chosen {
                canvas.gradient_v(Rect::new(row.x, row.y, row.w, row.h - 2.0), Color::BLACK.alpha(0.0), Color::BLACK.alpha(0.12));
            }
            rule(canvas, row.x, row.bottom() - 3.0, row.w, 1.0);
            let picture = Rect::new(row.x + 4.0, row.y + 4.0, 62.0, 62.0);
            canvas.rect(picture.inset(-1.0), Color::BLACK.alpha(0.5));
            theme::tile(canvas, art, index, game, picture);
            let room = row.w - 82.0 - if game.coming.is_some() { 190.0 } else { 104.0 };
            let developer = store_id(game).map(|id| art.details.get(id).developer).filter(|d| !d.is_empty()).unwrap_or_else(|| game.volume.clone());
            let name = canvas.fit(Face::Body, &game.name, room);
            canvas.text_shadowed(row.x + 78.0, row.y + 10.0, Face::Body, Color::WHITE, &name);
            let developer = canvas.fit(Face::Body, &developer, room);
            if let Some(coming) = game.coming.as_ref().filter(|coming| game.is_awaited() || coming.moving()) {
                // How far it has got, in place of who made it and what it is.
                let right = row.right() - 12.0;
                let short = coming.short();
                let wide = canvas.measure(Face::Small, &short);
                let ink = if coming.moving() { Color::WHITE } else { theme::progress::ink(canvas, coming) };
                canvas.text_shadowed(right - wide, row.y + 14.0, Face::Small, ink, &short);
                theme::progress::bar(canvas, Rect::new(row.x + 78.0, row.y + 45.0, right - row.x - 78.0, 10.0), coming);
                if model.config.is_favourite(&game.key()) {
                    canvas.icon(Icon::Star, right - wide - 16.0, row.y + 24.0, 20.0, Color::rgb(0xffd23c));
                }
                continue;
            }
            canvas.text_shadowed(row.x + 78.0, row.y + 36.0, Face::Body, Color::WHITE.alpha(0.92), &developer);
            let label = tag(game.category);
            let width = canvas.measure(Face::Small, label) + 22.0;
            let pill = Rect::new(row.right() - width - 10.0, row.y + 20.0, width, 28.0);
            canvas.round_gradient(pill, 4.0, Color::WHITE.alpha(0.20), Color::WHITE.alpha(0.06));
            canvas.text_center(pill.cx(), pill.y + 4.0, Face::Small, Color::WHITE.alpha(0.86), label);
            if model.config.is_favourite(&game.key()) {
                canvas.icon(Icon::Star, pill.x - 16.0, row.cy(), 20.0, Color::rgb(0xffd23c));
            }
        }
    });
    if (games.len() as f32) > visible {
        // An arrow where there is more below, as the Blades dashboard had.
        let (x, y) = (rows.right() - 14.0, rows.bottom() + 12.0);
        if top + visible < games.len() as f32 {
            canvas.polygon(&[[x - 8.0, y - 4.0], [x + 8.0, y - 4.0], [x, y + 6.0]], Color::WHITE.alpha(0.85));
        }
    }

    let index = games[chosen];
    let game = &model.games[index];
    let side = Rect::new(area.x + column + 24.0, below, area.w - column - 24.0, area.h - drop);
    let frame = Rect::new(side.x, side.y, side.w, (side.w * 9.0 / 16.0).round());
    canvas.rect(frame.inset(-2.0), Color::BLACK.alpha(0.55));
    canvas.rect(frame, Color::rgb(0x0b0f15));
    let info = store_id(game).map(|id| art.details.get(id)).unwrap_or_default();
    match info.picture.as_deref().and_then(|path| art.file(path)) {
        Some(picture) => {
            let across = frame.w * canvas.scale();
            canvas.image(frame, picture.sized(across, across * picture.height / picture.width), Color::WHITE);
        }
        // Until there is a picture, the case itself.
        None => {
            let height = frame.h - 16.0;
            let case = Rect::centered(frame.cx(), frame.cy(), height / theme::CASE_HEIGHT, height);
            theme::cover(canvas, art, index, game, case);
        }
    }
    let mut y = frame.bottom() + 12.0;
    if let Some(coming) = game.coming.as_ref().filter(|coming| game.is_awaited() || coming.moving()) {
        let words = canvas.fit(Face::Small, &coming.line(), side.w);
        canvas.text_shadowed(side.x, y, Face::Small, theme::progress::ink(canvas, coming), &words);
        y += 28.0;
        rule(canvas, side.x, y - 4.0, side.w, 0.8);
        y += 4.0;
    }
    let line = canvas.assets.line_height(Face::Small) + 3.0;
    let room = ((side.bottom() - 8.0 - y) / line).floor().max(0.0) as usize;
    let words = match game.disc_count() {
        _ if !info.about.is_empty() => info.about.clone(),
        Some(discs) => format!("{}  ·  {}  ·  {discs}", game.category.name(), game.volume),
        None => format!("{}  ·  {}", game.category.name(), game.volume),
    };
    for text in theme::wrap(canvas, Face::Small, &words, side.w, room.max(1)).iter().take(room) {
        canvas.text_shadowed(side.x, y, Face::Small, Color::WHITE, text);
        y += line;
    }
    canvas.opacity = before;
}
