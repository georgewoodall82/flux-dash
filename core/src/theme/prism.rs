//! Prism: the chosen game's picture fills the screen, what it is stands over
//! it in large type, the covers run along the foot, and the whole interface
//! takes its colour from the cover.

use xbox360_draw::draw::TextureId;

use crate::anim::Smooth;
use crate::app::{Action, Filter, HEIGHT, Model, WIDTH};
use crate::art::{Art, Picture};
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::config::{GameList, ThemeKind};
use crate::input::Button;
use crate::library::{Category, Game};
use crate::covers;
use crate::page;
use crate::theme::{self, Palette, WRAP_SPINE, progress};

const FILTERS: usize = Filter::ALL.len();
/// The left edge everything lines up on, and the right one.
const LEFT: f32 = 64.0;
const RIGHT: f32 = WIDTH - 64.0;
/// The covers along the foot: the chosen one, the others, the space between
/// and the line they stand on.
const BIG: f32 = 200.0;
const SMALL: f32 = 164.0;
const GAP: f32 = 16.0;
const FOOT: f32 = 664.0;
/// About the share of a cover's height that its banner takes at the top. It is
/// cut off, where the picture has one.
const BANNER: f32 = 0.125;
/// Width of a card for its height: a cover's without the banner.
const SHAPE: f32 = 1.0 / (theme::CASE_HEIGHT * (1.0 - BANNER));
/// Rows of the list, and how many are shown.
const ROW: f32 = 58.0;
const ROWS: usize = 9;

#[derive(Debug)]
pub struct State {
    filter: usize,
    cursors: [usize; FILTERS],
    /// Where the covers have slid to.
    pos: Smooth,
    /// Fades everything in after the library changed.
    fade: Smooth,
    /// Brings the words in after another game was chosen.
    words: Smooth,
    /// The game chosen, and the one whose picture is up and was before it.
    chosen: Option<usize>,
    shown: Option<usize>,
    before: Option<usize>,
    /// From the picture before to the one shown.
    blend: Smooth,
    /// Red, green and blue of the colour in use.
    tint: [Smooth; 3],
}

impl Default for State {
    fn default() -> Self {
        let tint = [96.0, 128.0, 232.0].map(|channel| Smooth::new(channel, 6.0));
        Self {
            filter: 0,
            cursors: [0; FILTERS],
            pos: Smooth::new(0.0, 12.0),
            fade: Smooth::new(1.0, 9.0),
            words: Smooth::new(1.0, 10.0),
            chosen: None,
            shown: None,
            before: None,
            blend: Smooth::new(1.0, 6.0),
            tint,
        }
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

/// The libraries with anything in them, and the one that is open.
fn libraries(model: &Model) -> Vec<usize> {
    (0..FILTERS).filter(|&at| at == 0 || at == model.prism.filter || !model.games_in(Filter::ALL[at]).is_empty()).collect()
}

fn neighbour(model: &Model, by: isize) -> usize {
    let tabs = libraries(model);
    let at = tabs.iter().position(|&tab| tab == model.prism.filter).unwrap_or(0);
    tabs[(at as isize + by).rem_euclid(tabs.len() as isize) as usize]
}

/// The library that is showing, and the place of the game chosen in it.
pub fn showing(state: &State) -> Option<(Filter, usize)> {
    Some((Filter::ALL[state.filter], state.cursors[state.filter]))
}

/// The game chosen in each library, and how far along the one showing it is.
pub fn cursors(state: &mut State) -> (&mut [usize], Option<(usize, &mut Smooth)>) {
    (&mut state.cursors, Some((state.filter, &mut state.pos)))
}

/// The games have moved about: `to` says where each is now.
pub fn renumber(state: &mut State, to: &dyn Fn(usize) -> Option<usize>) {
    for game in [&mut state.chosen, &mut state.shown, &mut state.before] {
        *game = game.and_then(to);
    }
}

/// The library showing and the game selected in it.
pub fn whereabouts(model: &Model) -> (usize, bool, usize) {
    (model.prism.filter, false, model.prism.cursors[model.prism.filter])
}

pub fn press(model: &mut Model, button: Button) -> Option<Action> {
    let filter = model.prism.filter;
    let games = model.games_in(Filter::ALL[filter]);
    let last = games.len().saturating_sub(1);
    let cursor = model.prism.cursors[filter].min(last);
    let selected = games.get(cursor).copied();
    let list = model.config.game_list() == GameList::List;
    // Along a list is up and down, along the covers left and right; the other
    // pair changes library, as the bumpers do.
    let (back, on, earlier, later) = if list {
        (Button::Up, Button::Down, Button::Left, Button::Right)
    } else {
        (Button::Left, Button::Right, Button::Up, Button::Down)
    };
    let mut to = cursor;
    match button {
        b if b == back => to = cursor.saturating_sub(1),
        b if b == on => to = (cursor + 1).min(last),
        Button::Lt => to = cursor.saturating_sub(8),
        Button::Rt => to = (cursor + 8).min(last),
        b if b == earlier || b == Button::Lb => {
            let next = neighbour(model, -1);
            model.prism.choose(next);
            return None;
        }
        b if b == later || b == Button::Rb => {
            let next = neighbour(model, 1);
            model.prism.choose(next);
            return None;
        }
        Button::B if cursor > 0 => to = 0,
        Button::B if filter != 0 => {
            model.prism.choose(0);
            return None;
        }
        Button::A => return selected.map(Action::Launch),
        Button::Y => return selected.map(Action::Details),
        Button::X => return selected.map(Action::ToggleFavourite),
        Button::Back => return Some(Action::ToggleTray),
        _ => {}
    }
    model.prism.cursors[filter] = to;
    None
}

/// The store's picture of a game, if one has been fetched.
fn scene(art: &mut Art, game: &Game) -> Option<std::path::PathBuf> {
    art.details.get(page::published(game)?).picture
}

/// The colour a game gives the screen.
fn colour_of(art: &mut Art, index: usize, game: &Game) -> Option<[u8; 3]> {
    if game.cover.is_none() && game.thumbnail.is_none() {
        let colour = theme::plastic(game.category);
        return Some([colour.r, colour.g, colour.b].map(|channel| (channel * 255.0) as u8));
    }
    art.get(index, game, BIG * SHAPE, BIG).map(|cover| cover.tint)
}

/// Moves the theme on by `dt` seconds. True while something is changing.
pub fn step(model: &mut Model, art: &mut Art, dt: f32) -> bool {
    if model.config.theme != ThemeKind::Prism {
        return false;
    }
    // A library that has emptied, such as the favourites, is left open.
    let filter = model.prism.filter;
    let games = model.games_in(Filter::ALL[filter]);
    let cursor = model.prism.cursors[filter].min(games.len().saturating_sub(1));
    model.prism.cursors[filter] = cursor;
    model.prism.pos.target = cursor as f32;
    let chosen = games.get(cursor).copied();
    let state = &mut model.prism;
    let mut moving = false;
    if chosen != state.chosen {
        state.chosen = chosen;
        state.words.value = 0.0;
        state.words.target = 1.0;
        moving = true;
    }
    // Those to either side are asked for ahead, the farthest first, as what
    // is asked for last is loaded first.
    for place in [cursor + 2, cursor.wrapping_sub(1), cursor + 1] {
        if let Some(path) = games.get(place).and_then(|&index| model.games.get(index)).and_then(|game| scene(art, game)) {
            art.wide(&path);
        }
    }
    if let Some(index) = chosen
        && let Some(game) = model.games.get(index)
    {
        // The picture stays until the next one is ready, so none is missed.
        if state.shown != chosen && scene(art, game).is_none_or(|path| art.wide_settled(&path)) {
            state.before = state.shown;
            state.shown = chosen;
            state.blend.value = 0.0;
            state.blend.target = 1.0;
            moving = true;
        }
        if let Some(tint) = colour_of(art, index, game) {
            for (smooth, channel) in state.tint.iter_mut().zip(tint) {
                smooth.target = f32::from(channel);
            }
        }
    } else {
        state.shown = None;
    }
    for value in [&mut state.pos, &mut state.fade, &mut state.words, &mut state.blend] {
        moving |= value.step(dt);
    }
    for channel in &mut state.tint {
        moving |= channel.step(dt);
    }
    moving
}

/// Hue in sixths of a turn, saturation and value to a colour.
fn hsv(hue: f32, saturation: f32, value: f32) -> Color {
    let channel = |offset: f32| {
        let k = (offset + hue).rem_euclid(6.0);
        value - value * saturation * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    Color { r: channel(5.0), g: channel(3.0), b: channel(1.0), a: 1.0 }
}

/// Light, middle and dark shades of the hue of `tint`, strong enough to read
/// whatever the cover was.
fn shades(tint: [f32; 3]) -> Palette {
    let [r, g, b] = tint.map(|channel| channel / 255.0);
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let spread = high - low;
    // Grey covers would give no colour at all: theirs is a cool blue.
    let (hue, saturation) = if high <= 0.0 || spread / high < 0.14 {
        (3.7, 0.5)
    } else {
        let hue = if high == r {
            (g - b) / spread
        } else if high == g {
            2.0 + (b - r) / spread
        } else {
            4.0 + (r - g) / spread
        };
        (hue, 0.72)
    };
    Palette { light: hsv(hue, saturation * 0.62, 1.0), base: hsv(hue, saturation, 0.92), dark: hsv(hue, saturation, 0.34) }
}

/// The colours in use: the cover's, unless one has been chosen.
pub fn colours(model: &Model) -> Palette {
    if model.config.accent != 0 {
        return theme::palette(ThemeKind::Prism, model.config.accent);
    }
    shades(model.prism.tint.map(|channel| channel.value))
}

/// The dark that everything sits on, with a little of the colour in it.
fn night(palette: Palette) -> Color {
    Color::rgb(0x07080b).mix(palette.dark, 0.20)
}

/// A game's picture over the whole screen, or light in its colour where it
/// has none. `near` is how far it has settled into place.
fn scenery(canvas: &mut Canvas, art: &mut Art, model: &Model, index: usize, palette: Palette, near: f32) {
    let Some(game) = model.games.get(index) else { return };
    let everywhere = Rect::new(0.0, 0.0, WIDTH, HEIGHT);
    let picture: Option<Picture> = scene(art, game).and_then(|path| art.wide(&path));
    if let Some(picture) = picture {
        let grow = 1.0 + 0.045 * (1.0 - near);
        let at = Rect::centered(WIDTH / 2.0, HEIGHT / 2.0, WIDTH * grow, HEIGHT * grow);
        canvas.image(at, picture.texture, Color::WHITE);
        return;
    }
    let dark = night(palette);
    canvas.gradient_v(everywhere, dark.mix(palette.dark, 0.75), dark);
    canvas.glow(940.0, 250.0, 1100.0, 900.0, palette.base.alpha(0.42));
    canvas.glow(1150.0, 80.0, 560.0, 520.0, palette.light.alpha(0.20));
    canvas.glow(360.0, 640.0, 900.0, 520.0, palette.base.alpha(0.16));
}

/// The cover of a game with no picture, large, in `at`. It stands on top of
/// the darkening.
fn lone_cover(canvas: &mut Canvas, art: &mut Art, model: &Model, index: usize, at: Rect, near: f32) {
    let Some(game) = model.games.get(index) else { return };
    if scene(art, game).is_some() {
        return;
    }
    let height = at.h * (0.97 + 0.03 * near);
    let cover = Rect::centered(at.cx(), at.cy(), height * SHAPE, height);
    canvas.shadow(cover.offset(0.0, 22.0), 18.0, 52.0, 0.55);
    front(canvas, art, index, game, cover, 16.0);
}

/// The whole case that the trimmed cover in `rect` is of, for one that flies
/// from there.
fn whole_case(rect: Rect) -> Rect {
    let height = rect.w * theme::CASE_HEIGHT;
    Rect::new(rect.x, rect.bottom() - height, rect.w, height)
}

/// A picture this much narrower than its card, or more, has no banner to lose
/// and is shown whole.
const WHOLE: f32 = 0.92;

/// The part of a picture from `left` across and `banner` down to show on a card
/// of `shape`, and the share of the card's width it takes: all of the card,
/// trimmed evenly to fit, unless it is much too narrow for that.
fn framing(picture: [f32; 2], left: f32, banner: f32, shape: f32) -> ([f32; 4], f32) {
    let [width, height] = picture;
    let fit = width * (1.0 - left) / (height * (1.0 - banner)) / shape;
    if fit < WHOLE {
        return ([left, banner, 1.0, 1.0], fit);
    }
    // What is over, off each side.
    let across = (1.0 - left) * (1.0 - 1.0 / fit.max(1.0)) / 2.0;
    let down = (1.0 - banner) * (1.0 - fit.min(1.0)) / 2.0;
    ([left + across, banner + down, 1.0 - across, 1.0 - down], 1.0)
}

/// `picture`'s front, which starts `left` across it, on the card in `rect`.
fn card(canvas: &mut Canvas, picture: Picture, texture: TextureId, left: f32, rect: Rect, radius: f32) {
    let (uv, share) = framing([picture.width, picture.height], left, picture.banner, rect.w / rect.h);
    if share >= 1.0 {
        canvas.rounded_image(rect, radius, texture, uv, Color::WHITE);
        return;
    }
    // Over a dim copy of itself, stretched to fill the card.
    let soft = picture.sized(picture.width * 0.25, picture.height * 0.25);
    canvas.rounded_image(rect, radius, soft, uv, Color::rgb(0x505050));
    let art = Rect::centered(rect.cx(), rect.cy(), rect.w * share, rect.h);
    if art.x - rect.x >= radius {
        canvas.image_part(art, texture, uv, Color::WHITE, Color::WHITE);
    } else {
        canvas.rounded_image(art, radius, texture, uv, Color::WHITE);
    }
}

/// The front of a game's cover in `rect`, its corners rounded, and over it how
/// far its download has got.
fn front(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect, radius: f32) {
    picture(canvas, art, index, game, rect, radius);
    progress::on_cover(canvas, game, rect, radius);
}

fn picture(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect, radius: f32) {
    // The whole picture is taller than what is shown of it.
    let (width, height) = (rect.w * canvas.scale(), rect.h / (1.0 - BANNER) * canvas.scale());
    let across = width / (1.0 - WRAP_SPINE[1]);
    // The store's own picture of the front, where there is one: the right
    // edition and framed evenly, which a scanned wrap may not be.
    let official = game.title_id.and_then(|id| Some((id, covers::front_of(game.cover.as_deref()?, id)?)));
    if let Some((id, path)) = official
        && let Some(mut front) = art.file(&path)
    {
        // Cut at the same height on every one. Indie art has its own banner.
        if id >> 16 != 0x5855 {
            front.banner = covers::STORE_BANNER;
        }
        // A wrap's front has near twice the detail of the store's picture, so
        // where that would be stretched a wrap that looks the same is drawn.
        if height > front.height * 1.05
            && let Some(mut wrap) = art.get(index, game, across, height)
            && theme::is_wrap(wrap)
            && wrap.same_printing(&front)
        {
            wrap.banner = front.banner;
            card(canvas, wrap, wrap.sized(across, height), WRAP_SPINE[1], rect, radius);
            return;
        }
        card(canvas, front, front.sized(width, height), 0.0, rect, radius);
        return;
    }
    let picture = art.get(index, game, across, height);
    if let Some(picture) = picture {
        let wrap = theme::is_wrap(picture);
        if wrap || picture.width / picture.height < 0.95 {
            let (left, across) = if wrap { (WRAP_SPINE[1], across) } else { (0.0, width) };
            card(canvas, picture, picture.sized(across, height), left, rect, radius);
            return;
        }
    }
    // No cover: a tile in the category's colour, with what the package
    // carries or a sign for what it is.
    let colour = theme::plastic(game.category);
    canvas.smooth_round(rect, radius, colour.mix(Color::BLACK, 0.35), colour.mix(Color::BLACK, 0.80));
    // Clear of how far it has got.
    let lift = if game.is_awaited() { rect.w * 0.26 } else { 0.0 };
    let middle = rect.y + rect.h * 0.40 - lift * 0.4;
    match picture {
        Some(picture) => {
            let side = rect.w * 0.56;
            let at = Rect::centered(rect.cx(), middle, side, (side * picture.height / picture.width).min(side));
            canvas.rounded_image(at, radius * 0.6, picture.texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE);
        }
        None => canvas.icon(theme::category_icon(game.category), rect.cx(), middle, rect.w * 0.54, Color::WHITE.alpha(0.90)),
    }
    let scale = (rect.w / 142.0).min(2.0);
    canvas.sized(scale, |canvas| {
        let line = canvas.assets.line_height(Face::Label) * scale;
        let lines = theme::wrap(canvas, Face::Label, &game.name, rect.w - 16.0, 2);
        let mut y = rect.bottom() - 10.0 - lift - line * lines.len() as f32;
        for text in &lines {
            canvas.text_center(rect.cx(), y, Face::Label, Color::WHITE, text);
            y += line;
        }
    });
}

/// Darkens the picture where words go over it.
fn scrims(canvas: &mut Canvas, palette: Palette, list: bool) {
    let dark = night(palette);
    let strip = |canvas: &mut Canvas, from: f32, to: f32, a: f32, b: f32| canvas.gradient_h(Rect::new(from, 0.0, to - from, HEIGHT), dark.alpha(a), dark.alpha(b));
    if list {
        strip(canvas, 0.0, 540.0, 0.95, 0.86);
        strip(canvas, 540.0, 800.0, 0.86, 0.24);
        strip(canvas, 800.0, 1040.0, 0.24, 0.0);
        canvas.gradient_v(Rect::new(540.0, 250.0, WIDTH - 540.0, 200.0), dark.alpha(0.0), dark.alpha(0.72));
        canvas.gradient_v(Rect::new(540.0, 450.0, WIDTH - 540.0, HEIGHT - 450.0), dark.alpha(0.72), dark.alpha(0.96));
    } else {
        strip(canvas, 0.0, 380.0, 0.90, 0.72);
        strip(canvas, 380.0, 760.0, 0.72, 0.20);
        strip(canvas, 760.0, 1000.0, 0.20, 0.0);
        canvas.gradient_v(Rect::new(0.0, 300.0, WIDTH, 200.0), dark.alpha(0.0), dark.alpha(0.62));
        canvas.gradient_v(Rect::new(0.0, 500.0, WIDTH, HEIGHT - 500.0), dark.alpha(0.62), dark.alpha(0.97));
    }
    canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, 140.0), dark.alpha(0.78), dark.alpha(0.0));
}

/// The whole background: the picture up, fading in over the one before.
fn background(canvas: &mut Canvas, art: &mut Art, model: &Model, palette: Palette, list: bool) {
    let state = &model.prism;
    let dark = night(palette);
    canvas.rect(Rect::new(0.0, 0.0, WIDTH, HEIGHT), dark);
    let blend = state.blend.value;
    let before = state.before.filter(|_| blend < 1.0);
    let outer = canvas.opacity;
    if let Some(index) = before {
        scenery(canvas, art, model, index, palette, 1.0);
    }
    if let Some(index) = state.shown {
        canvas.opacity = outer * blend;
        scenery(canvas, art, model, index, palette, blend);
        canvas.opacity = outer;
    }
    scrims(canvas, palette, list);
    // Where a cover stands when there is no picture: clear of the words.
    let beside = if list { Rect::new(700.0, 72.0, 170.0, 240.0) } else { Rect::new(858.0, 150.0, 256.0, 340.0) };
    if let Some(index) = before {
        canvas.opacity = outer * (1.0 - blend);
        lone_cover(canvas, art, model, index, beside, 1.0);
    }
    if let Some(index) = state.shown {
        canvas.opacity = outer * blend;
        lone_cover(canvas, art, model, index, beside, blend);
    }
    canvas.opacity = outer;
}

/// The backdrop behind a game's page, `alpha` opaque.
pub fn behind_page(canvas: &mut Canvas, art: &mut Art, model: &Model, index: usize, alpha: f32) {
    let palette = colours(model);
    let outer = canvas.opacity;
    canvas.opacity = outer * alpha;
    scenery(canvas, art, model, index, palette, 1.0);
    let dark = night(palette);
    canvas.rect(Rect::new(0.0, 0.0, WIDTH, HEIGHT), dark.alpha(0.80));
    canvas.glow(245.0, 385.0, 620.0, 620.0, palette.base.alpha(0.30));
    canvas.opacity = outer;
}

/// A small round label, returning its width.
fn chip(canvas: &mut Canvas, x: f32, y: f32, text: &str, star: Option<Color>) -> f32 {
    let lead = if star.is_some() { 20.0 } else { 0.0 };
    let width = canvas.measure(Face::Small, text) + 24.0 + lead;
    canvas.round_rect(Rect::new(x, y, width, 28.0), 14.0, Color::WHITE.alpha(0.13));
    if let Some(colour) = star {
        canvas.icon(Icon::Star, x + 20.0, y + 14.0, 17.0, colour);
    }
    canvas.text(x + 12.0 + lead, y + 2.0, Face::Small, Color::WHITE.alpha(0.92), text);
    width
}

/// A button's letter on a disc, and what it does beside it, on a pill.
/// `bright` is for the one thing most likely wanted.
fn action(canvas: &mut Canvas, x: f32, y: f32, letter: &str, label: &str, bright: bool) -> f32 {
    let width = canvas.measure(Face::Label, label) + 64.0;
    let pill = Rect::new(x, y, width, 42.0);
    let (ink, disc, on_disc) = if bright {
        canvas.shadow(pill.offset(0.0, 6.0), 21.0, 18.0, 0.40);
        canvas.round_rect(pill, 21.0, Color::WHITE);
        let dark = Color::rgb(0x0b0d12);
        (dark, dark, Color::WHITE)
    } else {
        canvas.round_rect(pill, 21.0, Color::WHITE.alpha(0.14));
        (Color::WHITE, Color::WHITE.alpha(0.22), Color::WHITE)
    };
    canvas.circle(x + 24.0, pill.cy(), 13.0, disc);
    canvas.text_center(x + 24.0, y + 9.0, Face::Label, on_disc, letter);
    canvas.text(x + 45.0, y + 9.0, Face::Label, ink, label);
    width
}

/// What the chosen game is, in the column from `x`, `width` across, whose
/// buttons start at `foot`. Built upwards from there.
#[allow(clippy::too_many_arguments)]
fn words(canvas: &mut Canvas, art: &mut Art, model: &Model, index: usize, x: f32, width: f32, foot: f32, palette: Palette) {
    let Some(game) = model.games.get(index) else { return };
    let info = page::info(art, game);
    let about = if info.about.is_empty() {
        match game.category {
            Category::Homebrew => "A homebrew program.".to_string(),
            Category::Emulators => "An emulator.".to_string(),
            category => format!("{} on {}.", category.name(), game.volume),
        }
    } else {
        info.about.clone()
    };
    // The name large where it goes on one line, and smaller where it does not,
    // on two if it must.
    let (face, step) = if canvas.measure(Face::Hero, &game.name) <= width { (Face::Hero, 70.0) } else { (Face::Title, 52.0) };
    let lines = theme::wrap(canvas, face, &game.name, width, 2);
    // How far it has got takes the place of some of what it is about.
    let coming = game.coming.as_ref().filter(|coming| game.is_awaited() || coming.moving());
    let room = if coming.is_none() { 3 } else if lines.len() > 1 { 1 } else { 2 };
    let mut about = theme::wrap(canvas, Face::Body, &about, width.min(600.0), room);
    // Cut at the end of a word, not through one.
    if let Some(last) = about.last_mut()
        && let Some(cut) = last.strip_suffix('…')
        && let Some((words, _)) = cut.rsplit_once(' ')
    {
        *last = format!("{}…", words.trim_end_matches([',', '.', ';', ':', ' ', '-']));
    }
    let mut y = foot - 14.0 - 29.0 * about.len() as f32;
    for (n, line) in about.iter().enumerate() {
        canvas.text_shadowed(x, y + 29.0 * n as f32, Face::Body, Color::WHITE.alpha(0.82), line);
    }

    if let Some(coming) = coming {
        y -= 50.0;
        progress::caption(canvas, coming, x, y, width.min(560.0), false, Color::WHITE.alpha(0.72));
    }
    y -= 44.0;
    let mut across = x;
    let mut tags = Vec::new();
    tags.extend((info.rating > 0).then(|| (format!("{:.1}", f32::from(info.rating) / 100.0), Some(Color::rgb(0xffc83d)))));
    tags.extend((!info.genre.is_empty()).then(|| (info.genre.clone(), None)));
    tags.extend((info.released.len() >= 4).then(|| (info.released[..4].to_string(), None)));
    // Without a maker the line above the name says what it is already.
    tags.extend((!info.developer.is_empty()).then(|| (game.category.name().to_string(), None)));
    tags.extend(game.disc_count().map(|discs| (discs, None)));
    tags.push((game.volume.clone(), None));
    for (tag, star) in tags {
        if across + canvas.measure(Face::Small, &tag) + 44.0 > x + width {
            break;
        }
        across += chip(canvas, across, y, &tag, star) + 8.0;
    }

    y -= 12.0 + step * lines.len() as f32;
    for (n, line) in lines.iter().enumerate() {
        canvas.text_shadowed(x - if step > 60.0 { 3.0 } else { 1.0 }, y + step * n as f32 - 6.0, face, Color::WHITE, line);
    }
    let maker = if info.developer.is_empty() { game.category.name() } else { &info.developer };
    let maker = canvas.fit(Face::Label, &maker.to_uppercase(), width - 20.0);
    canvas.round_rect(Rect::new(x, y - 22.0, 4.0, 18.0), 2.0, palette.base);
    canvas.text_shadowed(x + 13.0, y - 24.0, Face::Label, palette.light, &maker);
}

/// The buttons under the words.
fn actions(canvas: &mut Canvas, model: &Model, index: usize, x: f32, y: f32) {
    let Some(game) = model.games.get(index) else { return };
    let mut across = x;
    // One that is not here yet can only be looked at.
    if game.is_awaited() {
        across += action(canvas, across, y, "A", "Details", true) + 12.0;
    } else {
        across += action(canvas, across, y, "A", "Play", true) + 12.0;
        across += action(canvas, across, y, "Y", "Details", false) + 12.0;
    }
    let favourite = model.config.is_favourite(&game.key());
    action(canvas, across, y, "X", if favourite { "Unfavourite" } else { "Favourite" }, false);
}

/// A button's name in a small outlined box.
fn key_cap(canvas: &mut Canvas, x: f32, cy: f32, name: &str) -> f32 {
    let width = canvas.measure(Face::Label, name) + 16.0;
    canvas.round_frame(Rect::new(x, cy - 12.0, width, 24.0), 7.0, 1.5, Color::WHITE.alpha(0.40));
    canvas.text(x + 8.0, cy - 11.5, Face::Label, Color::WHITE.alpha(0.70), name);
    width
}

fn tab_name(filter: Filter) -> &'static str {
    match filter {
        Filter::All => "All",
        Filter::Recent => "Recent",
        Filter::Category(Category::Xbox360) => "Xbox 360",
        Filter::Category(Category::Originals) => "Originals",
        other => other.name(),
    }
}

/// The libraries along the top, and who is playing and the time.
fn top_bar(canvas: &mut Canvas, model: &Model) {
    let cy = 46.0;
    let mut x = LEFT;
    x += key_cap(canvas, x, cy, "LB") + 10.0;
    for at in libraries(model) {
        let name = tab_name(Filter::ALL[at]);
        let width = canvas.measure(Face::Label, name) + 30.0;
        let open = at == model.prism.filter;
        if open {
            canvas.round_rect(Rect::new(x, cy - 17.0, width, 34.0), 17.0, Color::WHITE);
        }
        let ink = if open { Color::rgb(0x0b0d12) } else { Color::WHITE.alpha(0.70) };
        canvas.text(x + 15.0, cy - 11.5, Face::Label, ink, name);
        x += width + 2.0;
    }
    key_cap(canvas, x + 8.0, cy, "RB");

    let clock = model.clock_text();
    let width = canvas.text_right(RIGHT, cy - 21.0, Face::Light, Color::WHITE, &clock);
    let mut right = RIGHT - width - 26.0;
    if let Some(profile) = &model.profile {
        // The name only where the tabs leave room for it.
        let name = canvas.fit(Face::Label, &profile.name, 150.0);
        let room = right - (x + 60.0);
        if canvas.measure(Face::Label, &name) + 44.0 < room {
            right -= canvas.text_right(right, cy - 11.5, Face::Label, Color::WHITE.alpha(0.86), &name) + 10.0;
        }
        if room > 34.0 {
            let picture = Rect::new(right - 34.0, cy - 17.0, 34.0, 34.0);
            match model.gamerpic {
                Some(texture) => canvas.rounded_image(picture, 17.0, texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE),
                None => {
                    canvas.round_rect(picture, 17.0, Color::WHITE.alpha(0.16));
                    canvas.icon(Icon::Person, picture.cx(), picture.cy(), 22.0, Color::WHITE);
                }
            }
        }
    }
}

/// How far along, how to get to the menu, and how warm the console is.
fn footer(canvas: &mut Canvas, model: &Model, place: usize, count: usize) {
    let dim = Color::WHITE.alpha(0.55);
    let cy = 694.0;
    let mut right = RIGHT;
    right -= canvas.text_right(right, cy - 11.5, Face::Small, dim, "Menu") + 8.0;
    // Three lines, as on the button.
    for line in [-5.0, 0.0, 5.0] {
        canvas.rect(Rect::new(right - 16.0, cy + line - 1.0, 14.0, 2.0), dim);
    }
    right -= 44.0;
    if count > 0 {
        right -= canvas.text_right(right, cy - 11.5, Face::Small, Color::WHITE.alpha(0.82), &format!("{} of {count}", place + 1)) + 28.0;
    }
    if let Some(t) = model.info.temperatures {
        canvas.text_right(right, cy - 11.5, Face::Small, dim, &format!("CPU {:.0}°  GPU {:.0}°", t.cpu, t.gpu));
    }
}

/// Where the cover `d` places after the chosen one stands, and how tall.
fn place(d: f32) -> Rect {
    let chosen = (1.0 - d.abs()).clamp(0.0, 1.0);
    let height = SMALL + (BIG - SMALL) * chosen;
    let step = SMALL * SHAPE + GAP;
    let first = BIG * SHAPE + GAP;
    let x = LEFT + if d < 0.0 { d * step } else if d < 1.0 { d * first } else { first + (d - 1.0) * step };
    Rect::new(x, FOOT - height, height * SHAPE, height)
}

fn covers(canvas: &mut Canvas, art: &mut Art, model: &Model, games: &[usize], palette: Palette) {
    let pos = model.prism.pos.value;
    let fade = model.prism.fade.value;
    let first = (pos - 2.0).max(0.0) as usize;
    let outer = (canvas.opacity, canvas.shade);
    for at in first..games.len() {
        let d = at as f32 - pos;
        let rect = place(d);
        if rect.x > WIDTH {
            break;
        }
        let near = (1.0 - d.abs()).clamp(0.0, 1.0);
        // Those passed slip away to the left.
        let seen = if d < 0.0 { (1.0 + d * 0.62).max(0.0) } else { 1.0 };
        if seen <= 0.0 {
            continue;
        }
        let index = games[at];
        let game = &model.games[index];
        let rect = rect.offset((1.0 - fade) * 40.0, 0.0);
        // The one whose page is open has left its place.
        if canvas.focus == Some(index) {
            canvas.focused = Some((whole_case(rect), 0.0));
            continue;
        }
        canvas.opacity = outer.0 * fade * seen;
        if near > 0.0 {
            canvas.glow(rect.cx(), rect.cy() + 20.0, rect.w * 2.3, rect.h * 1.6, palette.base.alpha(0.55 * near));
        }
        canvas.shadow(rect.offset(0.0, 8.0), 12.0, 22.0, 0.50);
        canvas.shade = 0.22 * (1.0 - near);
        front(canvas, art, index, game, rect, 10.0);
        canvas.shade = 0.0;
        if near > 0.0 {
            canvas.round_frame(rect.inset(-5.0), 14.0, 3.0, Color::WHITE.alpha(0.95 * near));
        }
        if model.config.is_favourite(&game.key()) {
            canvas.circle(rect.right() - 17.0, rect.y + 17.0, 12.0, Color::BLACK.alpha(0.62));
            canvas.icon(Icon::Star, rect.right() - 17.0, rect.y + 17.0, 17.0, Color::rgb(0xffd23c));
        }
        if model.disc.is_some_and(|disc| disc.at == index) {
            canvas.circle(rect.x + 17.0, rect.y + 17.0, 12.0, Color::BLACK.alpha(0.62));
            canvas.icon(Icon::Disc, rect.x + 17.0, rect.y + 17.0, 17.0, Color::WHITE);
        }
    }
    (canvas.opacity, canvas.shade) = outer;
}

/// Names down the left.
fn names(canvas: &mut Canvas, art: &mut Art, model: &Model, games: &[usize], palette: Palette) {
    let pos = model.prism.pos.value;
    let fade = model.prism.fade.value;
    let top = 92.0;
    // Scrolled so that the chosen one stays near the middle.
    let scroll = (pos - (ROWS / 2) as f32).clamp(0.0, games.len().saturating_sub(ROWS) as f32);
    let area = Rect::new(LEFT - 16.0, top, 496.0, ROW * ROWS as f32);
    let outer = canvas.opacity;
    canvas.opacity = outer * fade;
    canvas.clipped(area, |canvas| {
        let lit = Rect::new(LEFT, top + (pos - scroll) * ROW + 2.0, 456.0, ROW - 4.0);
        canvas.round_rect(lit, 14.0, Color::WHITE);
        let first = scroll as usize;
        for at in first..games.len().min(first + ROWS + 1) {
            let index = games[at];
            let game = &model.games[index];
            let y = top + (at as f32 - scroll) * ROW;
            // Dark on the white of the chosen row, white elsewhere.
            let on = (1.0 - (at as f32 - pos).abs()).clamp(0.0, 1.0);
            let ink = Color::WHITE.mix(Color::rgb(0x0b0d12), on);
            let cover = Rect::new(LEFT + 10.0, y + 6.0, 46.0 * SHAPE, 46.0);
            if canvas.focus == Some(index) {
                canvas.focused = Some((whole_case(cover), 0.0));
            } else {
                front(canvas, art, index, game, cover, 5.0);
            }
            let mut room = 372.0;
            if model.config.is_favourite(&game.key()) {
                canvas.icon(Icon::Star, LEFT + 430.0, y + ROW / 2.0, 18.0, palette.base);
                room -= 30.0;
            }
            let mut lower = 14.0;
            if let Some(coming) = game.coming.as_ref().filter(|coming| game.is_awaited() || coming.moving()) {
                // How far it has got at the end of the row, and under the name.
                let state = if coming.moving() { coming.percent() } else { coming.verb().to_string() };
                let right = LEFT + 58.0 + room;
                room -= canvas.text_mid_right(right, y + ROW / 2.0, Face::Small, ink.alpha(0.72), &state) + 16.0;
                if coming.moving() {
                    lower = 8.0;
                    let track = Rect::new(LEFT + 58.0, y + 41.0, room, 4.0);
                    let inks = [Color::WHITE.alpha(0.20), palette.light].map(|colour| colour.mix(if colour.a < 0.5 { Color::BLACK.alpha(0.16) } else { palette.base.mix(Color::BLACK, 0.35) }, on));
                    canvas.round_rect(track, 2.0, inks[0]);
                    canvas.round_rect(Rect { w: (track.w * coming.bar()).max(4.0), ..track }, 2.0, inks[1]);
                }
            }
            let name = canvas.fit(Face::Body, &game.name, room);
            canvas.text(LEFT + 58.0, y + lower, Face::Body, ink.alpha(0.82 + 0.18 * on), &name);
        }
    });
    canvas.opacity = outer;
}

pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model) {
    let palette = colours(model);
    let list = model.config.game_list() == GameList::List;
    let filter = model.prism.filter;
    let games = model.games_in(Filter::ALL[filter]);
    let cursor = model.prism.cursors[filter].min(games.len().saturating_sub(1));
    let selected = games.get(cursor).copied();

    if selected.is_some() {
        background(canvas, art, model, palette, list);
    } else {
        let dark = night(palette);
        canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, HEIGHT), dark.mix(palette.dark, 0.55), dark);
        canvas.glow(WIDTH / 2.0, 320.0, 1000.0, 700.0, palette.base.alpha(0.30));
    }
    top_bar(canvas, model);
    theme::disc_badge(canvas, art, model, RIGHT, 80.0, true, palette.light);

    let Some(index) = selected else {
        let (title, hint) = if model.scanning.is_some() {
            ("Scanning…", "Looking through your drives")
        } else {
            match Filter::ALL[filter] {
                Filter::Favourites => ("No favourites", "Press X on a game to add it here"),
                Filter::Recent => ("Nothing played yet", "Games you start appear here"),
                _ => ("No games here", "Add games to your drives, then scan again from the menu"),
            }
        };
        canvas.icon(Icon::Disc, WIDTH / 2.0, 252.0, 150.0, Color::WHITE.alpha(0.30));
        canvas.text_center(WIDTH / 2.0, 360.0, Face::Hero, Color::WHITE, title);
        canvas.text_center(WIDTH / 2.0, 452.0, Face::Body, Color::WHITE.alpha(0.66), hint);
        footer(canvas, model, 0, 0);
        return;
    };

    // Where the words go: beside a list, above the covers.
    let (x, width, foot) = if list { (600.0, RIGHT - 600.0, 600.0) } else { (LEFT, 660.0, 396.0) };
    if list {
        names(canvas, art, model, &games, palette);
    } else {
        covers(canvas, art, model, &games, palette);
    }
    let arrived = model.prism.words.value;
    let outer = canvas.opacity;
    canvas.opacity = outer * arrived;
    words(canvas, art, model, index, x, width, foot, palette);
    canvas.opacity = outer;
    actions(canvas, model, index, x, foot);
    footer(canvas, model, cursor, games.len());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_front_fills_its_card_unless_it_would_lose_much() {
        // A store front with its banner off is the card's shape, about.
        let (uv, share) = framing([219.0, 300.0], 0.0, 0.127, SHAPE);
        assert_eq!(share, 1.0);
        assert!(uv[0] < 0.02 && uv[2] > 0.98 && (uv[1] - 0.127).abs() < 0.02 && uv[3] > 0.98, "{uv:?}");
        // A wrap's front is a little tall, and loses the same top and bottom.
        let (uv, share) = framing([900.0, 600.0], WRAP_SPINE[1], 0.127, SHAPE);
        assert_eq!((uv[0], uv[2], share), (WRAP_SPINE[1], 1.0, 1.0));
        assert!((uv[1] - 0.127 - (1.0 - uv[3])).abs() < 0.001, "{uv:?}");
        // Without a banner it is all there, narrower than the card.
        let (uv, share) = framing([219.0, 300.0], 0.0, 0.0, SHAPE);
        assert_eq!(uv, [0.0, 0.0, 1.0, 1.0]);
        assert!((0.85..0.92).contains(&share), "{share}");
    }
}
