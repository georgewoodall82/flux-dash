//! The theme after Aurora's coverflow: a line of covers, the chosen one
//! facing you, the rest turned toward it.

use crate::anim::Smooth;
use crate::app::{Action, Filter, HEIGHT, MenuKind, Model, WIDTH};
use crate::art::Art;
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Card, Color, Rect};
use crate::config::ThemeKind;
use crate::input::Button;
use crate::theme::{self, Key, Palette};

#[derive(Debug)]
pub struct State {
    filter: usize,
    cursors: [usize; Filter::ALL.len()],
    pos: Smooth,
    /// Fades the covers in after the filter changed.
    fade: Smooth,
}

impl Default for State {
    fn default() -> Self {
        Self { filter: 0, cursors: [0; Filter::ALL.len()], pos: Smooth::new(0.0, 11.0), fade: Smooth::new(1.0, 9.0) }
    }
}

impl State {
    fn choose(&mut self, filter: usize) {
        self.filter = filter;
        self.pos.set(self.cursors[filter] as f32);
        self.fade.value = 0.0;
        self.fade.target = 1.0;
    }
}

pub fn press(model: &mut Model, button: Button) -> Option<Action> {
    let filter = model.flow.filter;
    let games = model.games_in(Filter::ALL[filter]);
    let last = games.len().saturating_sub(1);
    let cursor = model.flow.cursors[filter].min(last);
    let selected = games.get(cursor).copied();
    let move_to = |model: &mut Model, to: usize| model.flow.cursors[filter] = to;
    let count = Filter::ALL.len();
    match button {
        Button::Left => move_to(model, cursor.saturating_sub(1)),
        Button::Right => move_to(model, (cursor + 1).min(last)),
        Button::Lb => move_to(model, cursor.saturating_sub(8)),
        Button::Rb => move_to(model, (cursor + 8).min(last)),
        Button::Lt => move_to(model, 0),
        Button::Rt => move_to(model, last),
        Button::Up => model.flow.choose((filter + count - 1) % count),
        Button::Down => model.flow.choose((filter + 1) % count),
        Button::B => {
            if cursor > 0 {
                move_to(model, 0);
            } else if filter != 0 {
                model.flow.choose(0);
            }
        }
        Button::A => return selected.map(Action::Launch),
        Button::Y => return selected.map(|i| Action::Menu(MenuKind::Game(i))),
        Button::X => return selected.map(Action::ToggleFavourite),
        Button::Back => return Some(Action::ToggleTray),
        _ => {}
    }
    None
}

pub fn step(model: &mut Model, dt: f32) -> bool {
    let filter = model.flow.filter;
    let last = model.games_in(Filter::ALL[filter]).len().saturating_sub(1);
    let cursor = model.flow.cursors[filter].min(last);
    model.flow.cursors[filter] = cursor;
    model.flow.pos.target = cursor as f32;
    model.flow.pos.step(dt) | model.flow.fade.step(dt)
}

const FLOOR: f32 = 496.0;
const COVER_W: f32 = 270.0;
const COVER_H: f32 = 374.0;
const COVER_CY: f32 = 300.0;
const SIDE_SCALE: f32 = 0.76;
const SIDE_YAW: f32 = 0.92;
/// Distance from the middle to the first side cover, and between those after.
const SIDE_GAP: f32 = 252.0;
const SIDE_STEP: f32 = 108.0;
/// Covers shown on each side.
const REACH: f32 = 5.5;

fn background(canvas: &mut Canvas, palette: Palette) {
    let Palette { light, base, dark } = palette;
    let night = Color::rgb(0x05060a);
    canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, FLOOR), night.mix(dark, 0.25), night.mix(dark, 0.95));
    canvas.glow(WIDTH / 2.0, 330.0, 1150.0, 620.0, base.alpha(0.62));
    canvas.glow(150.0, 110.0, 640.0, 420.0, light.alpha(0.16));
    canvas.glow(1150.0, 80.0, 560.0, 380.0, base.alpha(0.30));
    const BOKEH: [(f32, f32, f32, f32); 9] = [
        (120.0, 190.0, 130.0, 0.07),
        (262.0, 90.0, 40.0, 0.14),
        (388.0, 160.0, 24.0, 0.18),
        (905.0, 112.0, 36.0, 0.16),
        (1052.0, 190.0, 150.0, 0.06),
        (1200.0, 118.0, 56.0, 0.12),
        (760.0, 64.0, 84.0, 0.07),
        (70.0, 390.0, 60.0, 0.09),
        (1228.0, 420.0, 92.0, 0.08),
    ];
    for (x, y, size, alpha) in BOKEH {
        canvas.icon(Icon::Bokeh, x, y, size, light.alpha(alpha * 2.0));
    }
    canvas.gradient_v(Rect::new(0.0, FLOOR, WIDTH, HEIGHT - FLOOR), night.mix(dark, 0.65), night);
    canvas.glow(WIDTH / 2.0, FLOOR, 1280.0, 46.0, light.alpha(0.38));
}

/// The rectangle and turn of the cover `d` places from the middle.
fn place(d: f32) -> (Rect, f32) {
    let near = d.abs().min(1.0);
    let far = (d.abs() - 1.0).max(0.0);
    let side = if d < 0.0 { -1.0 } else { 1.0 };
    let cx = WIDTH / 2.0 + side * (near * SIDE_GAP + far * SIDE_STEP);
    let scale = 1.0 - (1.0 - SIDE_SCALE) * near;
    // The covers stand on the floor.
    let height = COVER_H * scale;
    let bottom = COVER_CY + COVER_H / 2.0 - (1.0 - scale) * 14.0;
    (Rect::new(cx - COVER_W * scale / 2.0, bottom - height, COVER_W * scale, height), -side * near * SIDE_YAW)
}

fn covers(canvas: &mut Canvas, art: &mut Art, model: &Model, games: &[usize], palette: Palette) {
    let pos = model.flow.pos.value;
    let mut shown: Vec<usize> = (0..games.len()).filter(|&i| (i as f32 - pos).abs() <= REACH).collect();
    shown.sort_by(|&a, &b| (b as f32 - pos).abs().total_cmp(&(a as f32 - pos).abs()));
    for i in shown {
        let d = i as f32 - pos;
        let (rect, yaw) = place(d);
        let index = games[i];
        let game = &model.games[index];
        let edge = ((REACH - d.abs()) / 1.2).clamp(0.0, 1.0);
        canvas.opacity = model.flow.fade.value * edge;
        canvas.card = Some(Card { cx: rect.cx(), cy: rect.cy(), yaw });
        theme::reflection(canvas, art, index, game, rect, 0.34);
        canvas.shadow(rect.offset(0.0, 8.0), 6.0, 26.0, 0.55);
        theme::cover(canvas, art, index, game, rect);
        // Side covers step back into the dark.
        let dim = (d.abs().min(1.0) * 0.28 + (d.abs() - 1.0).max(0.0) * 0.09).min(0.66);
        if dim > 0.0 {
            canvas.rect(rect, Color::BLACK.alpha(dim));
        }
        canvas.gradient_v(Rect { h: rect.h * 0.28, ..rect }, Color::WHITE.alpha(0.16), Color::WHITE.alpha(0.0));
        let focus = (1.0 - d.abs()).max(0.0);
        if focus > 0.0 {
            canvas.round_frame(rect.inset(-4.0), 6.0, 3.0, palette.light.mix(Color::WHITE, 0.5).alpha(focus));
        }
        if model.config.is_favourite(&game.key()) {
            canvas.icon(Icon::Star, rect.right() - 22.0, rect.y + 22.0, 32.0, Color::rgb(0xffd23c));
        }
        canvas.card = None;
    }
    canvas.opacity = 1.0;
}

pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model) {
    let palette = theme::palette(ThemeKind::Coverflow, model.config.accent);
    background(canvas, palette);

    let filter = model.flow.filter;
    let games = model.games_in(Filter::ALL[filter]);
    let dim_white = Color::WHITE.alpha(0.66);

    canvas.text_center(WIDTH / 2.0, 30.0, Face::Heading, Color::WHITE, Filter::ALL[filter].name());
    for (y, up) in [(22.0, true), (76.0, false)] {
        let (x, tip) = (WIDTH / 2.0, if up { -5.0 } else { 5.0 });
        canvas.polygon(&[[x - 9.0, y], [x, y + tip], [x + 9.0, y]], Color::WHITE.alpha(0.55));
    }
    canvas.text_right(WIDTH - 60.0, 30.0, Face::Light, Color::WHITE, &model.clock_text());
    if let Some(t) = model.info.temperatures {
        let text = format!("CPU {:.0}°   GPU {:.0}°", t.cpu, t.gpu);
        canvas.text_right(WIDTH - 60.0, 72.0, Face::Small, dim_white, &text);
    }

    let cursor = model.flow.cursors[filter];
    if let Some(&selected) = games.get(cursor) {
        covers(canvas, art, model, &games, palette);
        let game = &model.games[selected];
        canvas.text(60.0, 36.0, Face::Body, dim_white, &format!("{} of {}", cursor + 1, games.len()));
        let name = canvas.fit(Face::Title, &game.name, 1100.0);
        // Keeps the reflections from muddying the words.
        canvas.glow(WIDTH / 2.0, 602.0, 1000.0, 190.0, Color::BLACK.alpha(0.85));
        canvas.text_center(WIDTH / 2.0, 556.0, Face::Title, Color::WHITE, &name);
        let mut detail = format!("{}  ·  {}", game.category.name(), game.volume);
        if let Some(id) = game.title_id.filter(|&id| id != 0) {
            detail.push_str(&format!("  ·  {id:08X}"));
        }
        canvas.text_center(WIDTH / 2.0, 616.0, Face::Small, dim_white, &detail);
    } else {
        let (title, hint) = if model.scanning.is_some() {
            ("Scanning…", "Looking through your drives")
        } else {
            match Filter::ALL[filter] {
                Filter::Favourites => ("No favourites", "Press X on a game to add it here"),
                Filter::Recent => ("Nothing played yet", "Games you start appear here"),
                _ => ("No games here", "Add games to your drives, then scan again from the menu"),
            }
        };
        canvas.icon(Icon::Disc, WIDTH / 2.0, 250.0, 170.0, Color::WHITE.alpha(0.30));
        canvas.text_center(WIDTH / 2.0, 372.0, Face::Title, Color::WHITE, title);
        canvas.text_center(WIDTH / 2.0, 436.0, Face::Body, dim_white, hint);
    }

    theme::legend(
        canvas,
        232.0,
        680.0,
        dim_white,
        &[(Key::A, "Play"), (Key::Y, "Details"), (Key::X, "Favourite"), (Key::Bumpers, "Jump"), (Key::UpDown, "List"), (Key::Start, "Menu")],
    );
}
