//! The theme after Aurora's coverflow: a line of covers, the chosen one
//! facing you, the rest turned toward it.

use crate::anim::Smooth;
use crate::app::{Action, Filter, HEIGHT, Model, WIDTH};
use crate::art::Art;
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Card, Color, Rect};
use crate::config::{BoxStyle, GameList, ThemeKind};
use crate::input::Button;
use crate::theme::{self, Key, Palette, listing, nxe, shelf};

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
        Self { filter: 0, cursors: [0; Filter::ALL.len()], pos: Smooth::new(0.0, 9.0), fade: Smooth::new(1.0, 9.0) }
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

/// The library that is showing, and the place of the game chosen in it.
pub fn showing(state: &State) -> Option<(Filter, usize)> {
    Some((Filter::ALL[state.filter], state.cursors[state.filter]))
}

/// The game chosen in each library, and how far along the one showing it is.
pub fn cursors(state: &mut State) -> (&mut [usize], Option<(usize, &mut Smooth)>) {
    (&mut state.cursors, Some((state.filter, &mut state.pos)))
}

/// The library showing and the card selected in it.
pub fn whereabouts(model: &Model) -> (usize, bool, usize) {
    (model.flow.filter, false, model.flow.cursors[model.flow.filter])
}

pub fn press(model: &mut Model, button: Button) -> Option<Action> {
    let filter = model.flow.filter;
    let games = model.games_in(Filter::ALL[filter]);
    let last = games.len().saturating_sub(1);
    let cursor = model.flow.cursors[filter].min(last);
    let selected = games.get(cursor).copied();
    let move_to = |model: &mut Model, to: usize| model.flow.cursors[filter] = to;
    // Along the row, past whose ends some lists go round.
    let travel = |model: &mut Model, by: isize| {
        let (to, turns) = model.config.game_list().travel(cursor, by, games.len());
        model.flow.cursors[filter] = to;
        // The row goes on the way it was going.
        model.flow.pos.value -= (turns * games.len() as isize) as f32;
    };
    let count = Filter::ALL.len();
    // A list runs down the screen, so the libraries are left and right of it.
    if model.config.game_list() == GameList::List {
        match button {
            Button::Up => travel(model, -1),
            Button::Down => travel(model, 1),
            Button::Left => model.flow.choose((filter + count - 1) % count),
            Button::Right => model.flow.choose((filter + 1) % count),
            _ => return other(model, button, filter, cursor, last, selected),
        }
        return None;
    }
    match button {
        Button::Left => travel(model, -1),
        Button::Right => travel(model, 1),
        Button::Lt => move_to(model, 0),
        Button::Rt => move_to(model, last),
        Button::Up => model.flow.choose((filter + count - 1) % count),
        Button::Down => model.flow.choose((filter + 1) % count),
        _ => return other(model, button, filter, cursor, last, selected),
    }
    None
}

/// The buttons that do the same however the games are laid out.
fn other(model: &mut Model, button: Button, filter: usize, cursor: usize, last: usize, selected: Option<usize>) -> Option<Action> {
    let move_to = |model: &mut Model, to: usize| model.flow.cursors[filter] = to;
    match button {
        Button::Lb => {
            let (to, _) = model.config.game_list().travel(cursor, -8, last + 1);
            move_to(model, to);
        }
        Button::Rb => {
            let (to, _) = model.config.game_list().travel(cursor, 8, last + 1);
            move_to(model, to);
        }
        Button::B => {
            if cursor > 0 {
                move_to(model, 0);
            } else if filter != 0 {
                model.flow.choose(0);
            }
        }
        Button::A => return selected.map(Action::Launch),
        Button::Y => return selected.map(|i| Action::Details(i)),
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
/// How far above its place in the NXE theme the row stands, to clear the name.
const ROW_LIFT: f32 = 56.0;
const STAGE: shelf::Stage = shelf::Stage { k: 1.0, dx: 0.0, dy: 0.0 };
const COVER_H: f32 = 374.0;
const COVER_W: f32 = COVER_H / theme::CASE_HEIGHT;
const COVER_CY: f32 = 288.0;
const SIDE_SCALE: f32 = 0.76;
/// The turn of the middle box, so that its spine shows, and of those at the
/// sides, which stand almost edge on.
const MIDDLE_YAW: f32 = 0.30;
const BOX_YAW: f32 = 0.92;
/// The size of a side box, its place beside the middle and between boxes, and
/// how many are shown a side.
const BOX_SCALE: f32 = 0.70;
const BOX_GAP: f32 = 236.0;
const BOX_STEP: f32 = 76.0;
const BOX_REACH: f32 = 8.0;
/// Space between flat covers.
const FLAT_GAP: f32 = 22.0;
/// Covers shown on each side.
const REACH: f32 = 4.5;

pub(super) fn background(canvas: &mut Canvas, palette: Palette, floor: f32) {
    let Palette { light, base, dark } = palette;
    let night = Color::rgb(0x05060a);
    canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, floor), night.mix(dark, 0.25), night.mix(dark, 0.95));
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
    canvas.gradient_v(Rect::new(0.0, floor, WIDTH, HEIGHT - floor), night.mix(dark, 0.65), night);
    canvas.glow(WIDTH / 2.0, floor, 1280.0, 46.0, light.alpha(0.38));
}

/// Eases `t` from 0 to 1, slowly at both ends.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The rectangle and turn of the cover `d` places from the middle. Between
/// the middle and the first place a box goes back before it turns away, and
/// coming the other way turns to face before it comes forward.
fn place(d: f32, style: BoxStyle) -> (Rect, f32) {
    let near = d.abs().min(1.0);
    let far = (d.abs() - 1.0).max(0.0);
    let side = if d < 0.0 { -1.0 } else { 1.0 };
    let (cx, scale, yaw) = match style {
        BoxStyle::Solid => {
            let scale = 1.0 - (1.0 - BOX_SCALE) * ease(near / 0.6);
            let turn = ease((near - 0.35) / 0.65);
            let yaw = MIDDLE_YAW * (1.0 - turn) - side * BOX_YAW * turn;
            (WIDTH / 2.0 + side * (near * BOX_GAP + far * BOX_STEP), scale, yaw)
        }
        // Side by side, none hiding another.
        BoxStyle::Flat => {
            let first = COVER_W * (1.0 + SIDE_SCALE) / 2.0 + FLAT_GAP;
            let step = COVER_W * SIDE_SCALE + FLAT_GAP;
            (WIDTH / 2.0 + side * (near * first + far * step), 1.0 - (1.0 - SIDE_SCALE) * near, 0.0)
        }
    };
    // The covers stand on the floor.
    let height = COVER_H * scale;
    let bottom = COVER_CY + COVER_H / 2.0 - (1.0 - scale) * 14.0;
    (Rect::new(cx - COVER_W * scale / 2.0, bottom - height, COVER_W * scale, height), yaw)
}

/// Where a line of covers stands: the height of the middle one, the middle
/// of the line across, and of that cover down.
#[derive(Clone, Copy)]
pub struct Line {
    pub height: f32,
    pub cx: f32,
    pub cy: f32,
    /// How strongly the covers show in the floor.
    pub shine: f32,
}

const OWN_LINE: Line = Line { height: COVER_H, cx: WIDTH / 2.0, cy: COVER_CY, shine: 0.36 };

/// Draws `games` as a line of covers with the one at `pos` in the middle, all
/// of them `fade` opaque.
pub fn covers(canvas: &mut Canvas, art: &mut Art, model: &Model, games: &[usize], pos: f32, fade: f32, line: Line) {
    let style = model.config.boxes;
    // The whole line scales with its height.
    let k = line.height / COVER_H;
    let reach = match style {
        BoxStyle::Solid => BOX_REACH,
        BoxStyle::Flat => REACH,
    } / k;
    let mut shown: Vec<usize> = (0..games.len()).filter(|&i| (i as f32 - pos).abs() <= reach).collect();
    shown.sort_by(|&a, &b| (b as f32 - pos).abs().total_cmp(&(a as f32 - pos).abs()));
    for i in shown {
        let d = i as f32 - pos;
        let (own, yaw) = place(d, style);
        let rect = Rect::new(line.cx + (own.x - WIDTH / 2.0) * k, line.cy + (own.y - COVER_CY) * k, own.w * k, own.h * k);
        let index = games[i];
        let game = &model.games[index];
        let edge = ((reach - d.abs()) / 1.2).clamp(0.0, 1.0);
        let fade = fade * edge;
        // Side covers step back into the dark.
        let dim = (d.abs().min(1.0) * 0.18 + (d.abs() - 1.0).max(0.0) * 0.05).min(0.50);
        // The whole case, fading out down the floor.
        let (axis, depth) = (rect.bottom() + 0.5, rect.h + 8.0);
        canvas.opacity = fade;
        let front = match style {
            BoxStyle::Solid => {
                canvas.mirrored(axis, depth, line.shine, |canvas| {
                    theme::case(canvas, art, index, game, rect, yaw, dim);
                });
                // A shadow where it stands, narrower as it turns.
                canvas.glow(rect.cx(), rect.bottom() + 2.0, rect.w * (0.55 + 0.80 * yaw.cos()), 30.0 * k, Color::BLACK.alpha(0.55));
                theme::case(canvas, art, index, game, rect, yaw, dim)
            }
            BoxStyle::Flat => {
                canvas.mirrored(axis, depth, line.shine, |canvas| theme::cover(canvas, art, index, game, rect));
                canvas.shadow(rect.offset(0.0, 8.0 * k), 6.0, 26.0 * k, 0.55);
                theme::case(canvas, art, index, game, rect, 0.0, dim);
                Card::flat(rect.cx(), rect.cy(), 0.0)
            }
        };
        canvas.card = Some(front);
        if model.config.is_favourite(&game.key()) {
            canvas.icon(Icon::Star, rect.right() - 22.0 * k, rect.y + 22.0 * k, 32.0 * k, Color::rgb(0xffd23c));
        }
        canvas.card = None;
    }
    canvas.opacity = 1.0;
}

/// The floor darkens evenly towards the front, taking the reflections with
/// it, so that they do not muddy the words.
fn scrim(canvas: &mut Canvas) {
    let night = Color::rgb(0x05060a);
    let (from, to) = (FLOOR - 10.0, 566.0);
    canvas.gradient_v(Rect::new(0.0, from, WIDTH, to - from), night.alpha(0.0), night.alpha(0.62));
    canvas.gradient_v(Rect::new(0.0, to, WIDTH, HEIGHT - to), night.alpha(0.62), night.alpha(0.90));
}

pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model) {
    let palette = theme::palette(ThemeKind::Coverflow, model.config.accent);
    let list = model.config.game_list();
    let floor = match list {
        GameList::Coverflow => FLOOR,
        // The NXE's row recedes towards a horizon, so the floor reaches up.
        GameList::Nxe => nxe::row_horizon(ROW_LIFT),
        GameList::List => FLOOR + 90.0,
        _ => shelf::floor(list),
    };
    background(canvas, palette, floor);

    let filter = model.flow.filter;
    let games = model.games_in(Filter::ALL[filter]);
    let dim_white = Color::WHITE.alpha(0.66);

    canvas.text_center(WIDTH / 2.0, 30.0, Face::Heading, Color::WHITE, Filter::ALL[filter].name());
    // Arrows the way the other libraries are: beside the name of a list's,
    // above and below it otherwise.
    let pale = Color::WHITE.alpha(0.55);
    if list == GameList::List {
        let reach = canvas.measure(Face::Heading, Filter::ALL[filter].name()) / 2.0 + 24.0;
        for side in [-1.0, 1.0] {
            let (x, y) = (WIDTH / 2.0 + side * reach, 48.0);
            canvas.polygon(&[[x, y - 9.0], [x + side * 5.0, y], [x, y + 9.0]], pale);
        }
    } else {
        for (y, up) in [(22.0, true), (76.0, false)] {
            let (x, tip) = (WIDTH / 2.0, if up { -5.0 } else { 5.0 });
            canvas.polygon(&[[x - 9.0, y], [x, y + tip], [x + 9.0, y]], pale);
        }
    }
    canvas.text_right(WIDTH - 60.0, 30.0, Face::Light, Color::WHITE, &model.clock_text());
    if let Some(t) = model.info.temperatures {
        let text = format!("CPU {:.0}°   GPU {:.0}°", t.cpu, t.gpu);
        canvas.text_right(WIDTH - 60.0, 72.0, Face::Small, dim_white, &text);
    }

    theme::disc_badge(canvas, art, model, 176.0, 22.0, false, palette.light);

    let cursor = model.flow.cursors[filter];
    if let Some(&selected) = games.get(cursor) {
        let (pos, fade) = (model.flow.pos.value, model.flow.fade.value);
        // The aisle runs off the bottom corner, in front of the darkening.
        if list == GameList::Aisle {
            scrim(canvas);
        }
        match list {
            GameList::Coverflow => covers(canvas, art, model, &games, pos, fade, OWN_LINE),
            GameList::Nxe => nxe::game_row(canvas, art, model, &games, pos, [0.0, -ROW_LIFT], fade),
            GameList::List => listing::draw(canvas, art, model, &games, pos, Rect::new(90.0, 110.0, 1100.0, 530.0), 0.0, fade),
            _ => shelf::draw(canvas, art, model, &games, pos, fade, STAGE),
        }
        let game = &model.games[selected];
        canvas.text(60.0, 36.0, Face::Body, dim_white, &format!("{} of {}", cursor + 1, games.len()));
        let name = canvas.fit(Face::Title, &game.name, 1100.0);
        // The list says all this itself.
        if list == GameList::List {
            legend(canvas, list, dim_white, game.is_awaited());
            return;
        }
        if list != GameList::Aisle {
            scrim(canvas);
        }
        canvas.text_center(WIDTH / 2.0, 558.0, Face::Title, Color::BLACK.alpha(0.55), &name);
        canvas.text_center(WIDTH / 2.0, 556.0, Face::Title, Color::WHITE, &name);
        if let Some(coming) = game.coming.as_ref().filter(|coming| game.is_awaited() || coming.moving()) {
            theme::progress::caption(canvas, coming, WIDTH / 2.0 - 230.0, 619.0, 460.0, true, dim_white);
            legend(canvas, list, dim_white, game.is_awaited());
            return;
        }
        let mut detail = format!("{}  ·  {}", game.category.name(), game.volume);
        if let Some(discs) = game.disc_count() {
            detail.push_str(&format!("  ·  {discs}"));
        }
        let info = crate::page::info(art, game);
        if info.released.len() >= 4 {
            detail.push_str(&format!("  ·  {}", &info.released[..4]));
        }
        if !info.developer.is_empty() {
            detail.push_str(&format!("  ·  {}", info.developer));
        }
        let detail = canvas.fit(Face::Small, &detail, 900.0);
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

    legend(canvas, list, dim_white, false);
}

/// `awaited` is of a chosen game that is still being downloaded.
fn legend(canvas: &mut Canvas, list: GameList, colour: Color, awaited: bool) {
    // Up and down move along a list, and do the choosing of one otherwise.
    let upright = if list == GameList::List { "Game" } else { "List" };
    let mut keys = vec![(Key::A, "Play"), (Key::Y, "Details"), (Key::X, "Favourite"), (Key::Bumpers, "Jump"), (Key::UpDown, upright), (Key::Start, "Menu")];
    if awaited {
        keys.remove(0);
        keys[0] = (Key::A, "Details");
    }
    theme::legend(canvas, 232.0, 680.0, colour, &keys);
}
