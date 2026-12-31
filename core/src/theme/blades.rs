//! The Blades theme, after the console's first dashboard: a bowed strip with
//! a tab to each part of the dashboard, the chosen one opening into a coloured
//! panel and the rest stacked at its sides. Left and right slide them across.

use crate::anim::Smooth;
use crate::app::{Action, Filter, HEIGHT, MenuKind, Model, WIDTH};
use crate::art::Art;
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::config::GameList;
use crate::input::Button;
use crate::library::Category;
use crate::store::Page;
use crate::theme::{self, Key, coverflow, listing, nxe, shelf, store};

/// The blades from left to right.
const NAMES: [&str; 6] = ["marketplace", "home", "games", "apps", "files", "system"];
/// How far each colour turns the blue round the colour wheel, and how much
/// of its colour it keeps.
const TURNS: [(f32, f32); 6] = [(166.0, 1.0), (0.0, 1.0), (-102.0, 1.0), (176.0, 1.0), (63.0, 0.95), (-8.0, 0.30)];
/// Left of home, where the console's first dashboard put it.
const MARKET: usize = 0;
const HOME: usize = 1;
/// Rows a page of the list moves.
const PAGE: isize = 6;

#[derive(Debug)]
pub struct State {
    vane: usize,
    /// The library showing on the open vane instead of its entries.
    open: Option<Filter>,
    cursors: [usize; NAMES.len()],
    game_cursors: [usize; Filter::ALL.len()],
    /// The vane open, part of the way between two while they slide.
    slide: Smooth,
    /// Along the games of the open library.
    pos: Smooth,
    /// Down the entries of the open vane.
    row: Smooth,
}

impl Default for State {
    fn default() -> Self {
        Self {
            vane: HOME,
            open: None,
            cursors: [0; NAMES.len()],
            game_cursors: [0; Filter::ALL.len()],
            slide: Smooth::new(HOME as f32, 12.0),
            pos: Smooth::new(0.0, 13.0),
            row: Smooth::new(0.0, 18.0),
        }
    }
}

impl State {
    fn go_to(&mut self, vane: usize) {
        self.vane = vane;
        self.slide.target = vane as f32;
        self.row.set(self.cursors[vane] as f32);
    }

    fn open(&mut self, filter: Filter) {
        self.open = Some(filter);
        self.pos.set(self.game_cursors[filter_index(filter)] as f32);
    }
}

fn filter_index(filter: Filter) -> usize {
    Filter::ALL.iter().position(|&f| f == filter).unwrap_or(0)
}

/// The library that is showing, and the place of the game chosen in it.
pub fn showing(state: &State) -> Option<(Filter, usize)> {
    let filter = state.open?;
    Some((filter, state.game_cursors[filter_index(filter)]))
}

/// The game chosen in each library, and how far along the one showing it is.
pub fn cursors(state: &mut State) -> (&mut [usize], Option<(usize, &mut Smooth)>) {
    (&mut state.game_cursors, state.open.map(|filter| (filter_index(filter), &mut state.pos)))
}

enum Does {
    Act(Action),
    Open(Filter),
}

struct Entry {
    /// Shown as the wide button below the list, as the console's first dashboard
    /// had its Play Game.
    wide: bool,
    /// The game it is about, shown with it.
    game: Option<usize>,
    icon: Icon,
    label: String,
    value: String,
    about: &'static str,
    does: Does,
}

fn entry(icon: Icon, label: impl Into<String>, value: impl Into<String>, about: &'static str, does: Does) -> Entry {
    Entry { wide: false, game: None, icon, label: label.into(), value: value.into(), about, does }
}

fn library(model: &Model, icon: Icon, filter: Filter, about: &'static str) -> Entry {
    entry(icon, filter.name(), model.games_in(filter).len().to_string(), about, Does::Open(filter))
}

fn entries(model: &Model, vane: usize) -> Vec<Entry> {
    let act = |action| Does::Act(action);
    let category = |category| Filter::Category(category);
    match vane {
        MARKET => Page::ALL
            .into_iter()
            .map(|page| {
                let (icon, about) = match page {
                    Page::Home => (Icon::Home, "What is popular, and what to play next."),
                    Page::Games => (Icon::Disc, "Xbox 360 games from the Internet Archive."),
                    Page::Arcade => (Icon::Arcade, "Xbox LIVE Arcade games."),
                    Page::Indie => (Icon::Gamepad, "Xbox LIVE Indie Games."),
                    Page::Addons => (Icon::Star, "Add-ons and title updates for the games you play."),
                    Page::Trainers => (Icon::Cheat, "Cheats for your games, from the community's trainers."),
                    _ => (Icon::Homebrew, "Emulators, apps, games and dashboards from ConsoleMods."),
                };
                entry(icon, page.name(), "", about, act(Action::OpenStorePage(page)))
            })
            .collect(),
        HOME => {
            let tray = if model.tray_open { "Close Tray" } else { "Open Tray" };
            let mut list = vec![
                library(model, Icon::Clock, Filter::Recent, "Carry on where you left off."),
                library(model, Icon::Star, Filter::Favourites, "The games you have marked with X."),
                entry(Icon::Eject, tray, "", "Move the disc tray.", act(Action::ToggleTray)),
            ];
            if model.profile.is_none() {
                list.push(entry(Icon::Person, "Sign In", "", "Choose who is playing.", act(Action::SignIn)));
            }
            let about = if model.disc.is_some() { "In the disc drive." } else { "Start the game in the drive." };
            list.push(Entry { wide: true, game: model.disc.map(|disc| disc.at), ..entry(Icon::Play, model.play_disc_label(), "", about, act(Action::PlayDisc)) });
            list
        }
        2 => vec![
            library(model, Icon::Grid, Filter::All, "Everything found on your drives."),
            library(model, Icon::Disc, category(Category::Xbox360), "Games for this console, from discs and folders."),
            library(model, Icon::Arcade, category(Category::Arcade), "The smaller, downloaded games."),
            library(model, Icon::Classic, category(Category::Originals), "Games from the first Xbox."),
        ],
        3 => vec![
            library(model, Icon::Homebrew, category(Category::Homebrew), "Apps made by people, for fun."),
            library(model, Icon::Emulator, category(Category::Emulators), "Other machines, on this one."),
        ],
        4 => {
            let mut list = vec![entry(Icon::Folder, "File Manager", "", "Copy, move and delete on any drive.", act(Action::Files(None)))];
            list.extend(model.volumes.iter().take(6).map(|volume| {
                let icon = if volume.name.starts_with("USB") { Icon::Usb } else { Icon::Hdd };
                entry(icon, volume.name.clone(), "", "Look through this drive.", act(Action::Files(Some(volume.root.clone()))))
            }));
            list
        }
        _ => vec![
            entry(Icon::Palette, "Appearance", "", "Theme, game list, colour, boxes and sounds.", act(Action::Menu(MenuKind::Appearance))),
            entry(Icon::Gamepad, "Library", "", "Which folders hold your games, and their covers.", act(Action::Menu(MenuKind::Library))),
            entry(Icon::Clock, "General", "", "The clock, and resting when idle.", act(Action::Menu(MenuKind::Settings))),
            entry(Icon::Info, "System Info", "", "Temperatures, drives and the network.", act(Action::SystemInfo)),
            entry(Icon::Grid, "Change Theme", model.config.theme.next().name(), "Try another look.", act(Action::SwitchTheme)),
            entry(Icon::Power, "Power", "", "Restart, turn off, or leave Flux.", act(Action::Menu(MenuKind::Power))),
        ],
    }
}

/// The vane, whether a library is open on it, and what is selected.
pub fn whereabouts(model: &Model) -> (usize, bool, usize) {
    let state = &model.blades;
    let cursor = state.open.map_or(state.cursors[state.vane], |filter| state.game_cursors[filter_index(filter)]);
    (state.vane, state.open.is_some(), cursor)
}

pub fn press(model: &mut Model, button: Button) -> Option<Action> {
    match model.blades.open {
        Some(filter) => press_list(model, filter, button),
        None => press_vane(model, button),
    }
}

fn press_vane(model: &mut Model, button: Button) -> Option<Action> {
    let vane = model.blades.vane;
    let mut list = entries(model, vane);
    let count = list.len();
    let cursor = model.blades.cursors[vane].min(count.saturating_sub(1));
    let state = &mut model.blades;
    match button {
        Button::Left | Button::Lb if vane > 0 => state.go_to(vane - 1),
        Button::Right | Button::Rb if vane + 1 < NAMES.len() => state.go_to(vane + 1),
        Button::Up => state.cursors[vane] = cursor.saturating_sub(1),
        Button::Down => state.cursors[vane] = (cursor + 1).min(count.saturating_sub(1)),
        Button::B => {
            if cursor > 0 {
                state.cursors[vane] = 0;
            } else {
                state.go_to(HOME);
            }
        }
        Button::A if cursor < count => match list.swap_remove(cursor).does {
            Does::Act(action) => return Some(action),
            Does::Open(filter) => state.open(filter),
        },
        Button::Y if list.get(cursor).is_some_and(|entry| entry.game.is_some()) => return Some(Action::Eject),
        Button::Back => return Some(Action::ToggleTray),
        _ => {}
    }
    None
}

fn press_list(model: &mut Model, filter: Filter, button: Button) -> Option<Action> {
    let games = model.games_in(filter);
    let at = filter_index(filter);
    let cursor = model.blades.game_cursors[at].min(games.len().saturating_sub(1));
    let selected = games.get(cursor).copied();
    let style = model.config.game_list();
    // A list runs down the screen, the other layouts across it.
    let (back, on) = if style == GameList::List { (Button::Up, Button::Down) } else { (Button::Left, Button::Right) };
    let page = |button| matches!(button, Button::Lb | Button::Left) && style == GameList::List || button == Button::Lb;
    let ahead = |button| matches!(button, Button::Rb | Button::Right) && style == GameList::List || button == Button::Rb;
    let by = if button == back {
        -1
    } else if button == on {
        1
    } else if page(button) {
        -PAGE
    } else if ahead(button) {
        PAGE
    } else {
        0
    };
    let state = &mut model.blades;
    if by != 0 {
        let (to, turns) = style.travel(cursor, by, games.len());
        state.game_cursors[at] = to;
        state.pos.value -= (turns * games.len() as isize) as f32;
        return None;
    }
    match button {
        Button::Lt => state.game_cursors[at] = 0,
        Button::Rt => state.game_cursors[at] = games.len().saturating_sub(1),
        Button::B => state.open = None,
        Button::A => return selected.map(Action::Launch).or_else(|| Some(Action::Rescan)),
        Button::Y => return selected.map(|i| Action::Details(i)),
        Button::X => return selected.map(Action::ToggleFavourite),
        _ => {}
    }
    None
}

/// Slides to the Marketplace's blade.
pub fn show_market(model: &mut Model) {
    model.blades.open = None;
    model.blades.go_to(MARKET);
}

pub fn on_market(model: &Model) -> bool {
    model.blades.vane == MARKET
}

pub fn step(model: &mut Model, dt: f32) -> bool {
    let count = entries(model, model.blades.vane).len();
    let games = model.blades.open.map(|filter| (filter_index(filter), model.games_in(filter).len()));
    let state = &mut model.blades;
    let cursor = state.cursors[state.vane].min(count.saturating_sub(1));
    state.cursors[state.vane] = cursor;
    state.row.target = cursor as f32;
    if let Some((at, games)) = games {
        state.game_cursors[at] = state.game_cursors[at].min(games.saturating_sub(1));
        state.pos.target = state.game_cursors[at] as f32;
    }
    state.slide.step(dt) | state.row.step(dt) | state.pos.step(dt)
}

// The layout is measured from the console's own dashboard at 1280x720.

/// Where the open blade's panel starts and ends, at the middle of the screen
/// and with the blade at `at` open.
fn panel_edges(at: f32) -> (f32, f32) {
    let shut = (NAMES.len() - 2) as f32 - at;
    (LEFT + 56.0 + 47.0 * at, WIDTH - (RIGHT + 52.0 * shut) - 53.0)
}

/// How far in the stacks of shut blades start, from each side.
const LEFT: f32 = 52.0;
const RIGHT: f32 = 83.0;

/// How far the edges of everything bow in towards the middle of the screen,
/// at height `y`: the strips and the panel are all pinched at the top and
/// foot.
fn bow(y: f32) -> f32 {
    let t = (y - HEIGHT / 2.0) / (HEIGHT / 2.0);
    28.0 * t * t
}


/// A colour taken from `stops`, each a height and a colour, in order.
fn along(stops: &[(f32, u32)], y: f32) -> Color {
    let after = stops.iter().position(|&(at, _)| at >= y).unwrap_or(stops.len() - 1);
    let (a, b) = (stops[after.saturating_sub(1)], stops[after]);
    Color::rgb(a.1).mix(Color::rgb(b.1), ((y - a.0) / (b.0 - a.0).max(0.001)).clamp(0.0, 1.0))
}

fn darker(color: Color, by: f32) -> Color {
    Color { r: color.r * by, g: color.g * by, b: color.b * by, a: color.a }
}

/// `color` turned round the colour wheel by `degrees`, and drained of colour
/// towards `keep` of what it had.
fn turned(color: Color, degrees: f32, keep: f32) -> Color {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let (r, g, b) = (color.r, color.g, color.b);
    let matrix = [
        [0.213 + cos * 0.787 - sin * 0.213, 0.715 - cos * 0.715 - sin * 0.715, 0.072 - cos * 0.072 + sin * 0.928],
        [0.213 - cos * 0.213 + sin * 0.143, 0.715 + cos * 0.285 + sin * 0.140, 0.072 - cos * 0.072 - sin * 0.283],
        [0.213 - cos * 0.213 - sin * 0.787, 0.715 - cos * 0.715 + sin * 0.715, 0.072 + cos * 0.928 + sin * 0.072],
    ];
    let mix = |row: [f32; 3]| (row[0] * r + row[1] * g + row[2] * b).clamp(0.0, 1.0);
    let (r, g, b) = (mix(matrix[0]), mix(matrix[1]), mix(matrix[2]));
    let level = 0.3 * r + 0.59 * g + 0.11 * b;
    let drain = |v: f32| level + (v - level) * keep;
    Color { r: drain(r), g: drain(g), b: drain(b), a: color.a }
}

/// The colours of a blade, found from the blue the console's first dashboard
/// had for its media blade.
#[derive(Clone, Copy)]
pub(super) struct Scheme {
    pub(super) header: [Color; 4],
    pub(super) panel: [Color; 8],
    pub(super) footer: [Color; 3],
    pub(super) dark_edge: Color,
    pub(super) tab: Color,
    pub(super) tab_light: Color,
    pub(super) ink: Color,
}

const HEADER_STOPS: [(f32, u32); 4] = [(0.0, 0x556695), (40.0, 0x3e6094), (62.0, 0x335e94), (84.0, 0x255185)];
const PANEL_STOPS: [(f32, u32); 8] =
    [(88.0, 0x4b749f), (150.0, 0x4c759e), (200.0, 0x3c6ea4), (250.0, 0x3272b5), (320.0, 0x3677c1), (460.0, 0x3379c1), (540.0, 0x4582bf), (596.0, 0x4b8ac6)];
const FOOTER_STOPS: [(f32, u32); 3] = [(600.0, 0x215f9c), (622.0, 0x2978cf), (720.0, 0x3b6ec6)];

pub(super) fn scheme(blade: usize) -> Scheme {
    let (degrees, keep) = TURNS[blade.min(TURNS.len() - 1)];
    toned(degrees, keep)
}

fn toned(degrees: f32, keep: f32) -> Scheme {
    let tone = |hex: u32| turned(Color::rgb(hex), degrees, keep);
    Scheme {
        header: HEADER_STOPS.map(|(_, hex)| tone(hex)),
        panel: PANEL_STOPS.map(|(_, hex)| tone(hex)),
        footer: FOOTER_STOPS.map(|(_, hex)| tone(hex)),
        dark_edge: tone(0x254d77),
        tab: tone(0x3268a3),
        tab_light: tone(0x84a7cb),
        ink: tone(0x0b1d36),
    }
}

fn blend(a: &Scheme, b: &Scheme, t: f32) -> Scheme {
    let mix = |x: Color, y: Color| x.mix(y, t);
    Scheme {
        header: std::array::from_fn(|i| mix(a.header[i], b.header[i])),
        panel: std::array::from_fn(|i| mix(a.panel[i], b.panel[i])),
        footer: std::array::from_fn(|i| mix(a.footer[i], b.footer[i])),
        dark_edge: mix(a.dark_edge, b.dark_edge),
        tab: mix(a.tab, b.tab),
        tab_light: mix(a.tab_light, b.tab_light),
        ink: mix(a.ink, b.ink),
    }
}

/// The scheme with the blade `at` open, part way between two while they slide.
fn scheme_at(at: f32, model: &Model) -> Scheme {
    let pick = |blade: usize| {
        let base = scheme(blade);
        // A colour chosen under Appearance paints every blade.
        if model.config.accent == 0 {
            return base;
        }
        let chosen = theme::palette(model.config.theme, model.config.accent).base;
        let blue = Color::rgb(0x3378be);
        let shift = |c: Color| Color { r: c.r + (chosen.r - blue.r) * 0.9, g: c.g + (chosen.g - blue.g) * 0.9, b: c.b + (chosen.b - blue.b) * 0.9, a: c.a };
        Scheme {
            header: base.header.map(shift),
            panel: base.panel.map(shift),
            footer: base.footer.map(shift),
            dark_edge: shift(base.dark_edge),
            tab: shift(base.tab),
            tab_light: shift(base.tab_light),
            ink: base.ink,
        }
    };
    let at = at.clamp(0.0, (NAMES.len() - 1) as f32);
    let low = at.floor() as usize;
    blend(&pick(low), &pick((low + 1).min(NAMES.len() - 1)), at - low as f32)
}

// The surface of a strip, by how far across it: the dark edge at its outer side,
// a quick rise, a flat top, and the long shadow of the strip in front.
const PROFILE: [(f32, f32); 11] =
    [(0.0, 0.26), (2.0, 0.44), (5.0, 0.80), (8.0, 0.95), (12.0, 1.0), (22.0, 1.0), (28.0, 0.92), (34.0, 0.78), (40.0, 0.50), (44.0, 0.32), (47.0, 0.25)];
const SPAN: f32 = 47.0;

fn profile(d: f32) -> f32 {
    let d = d.clamp(0.0, SPAN);
    let after = PROFILE.iter().position(|&(at, _)| at >= d).unwrap_or(PROFILE.len() - 1);
    let (a, b) = (PROFILE[after.saturating_sub(1)], PROFILE[after]);
    a.1 + (b.1 - a.1) * ((d - a.0) / (b.0 - a.0).max(0.001)).clamp(0.0, 1.0)
}

/// A line `width` wide along `points`.
fn polyline(canvas: &mut Canvas, points: &[[f32; 2]], width: f32, color: Color) {
    let mut steps = Vec::new();
    for (i, &p) in points.iter().enumerate() {
        let (a, b) = (points[i.saturating_sub(1)], points[(i + 1).min(points.len() - 1)]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx.hypot(dy).max(0.001);
        let (nx, ny) = (-dy / length * width / 2.0, dx / length * width / 2.0);
        steps.push(([p[0] + nx, p[1] + ny], [p[0] - nx, p[1] - ny], color, color));
    }
    canvas.band(&steps);
}

/// The colour of the top of a strip above its tab and below it.
const BODY: [(f32, u32); 9] =
    [(0.0, 0xdddddd), (120.0, 0xe7e7e7), (490.0, 0xdde1e4), (510.0, 0xd8e0e7), (540.0, 0xd3dde5), (570.0, 0xcbdae2), (600.0, 0xc4d4e1), (630.0, 0xc0d2de), (720.0, 0xccd6de)];
/// The colour of a tab, by how far down it: from its top.
const TAB: [(f32, u32); 13] = [
    (0.0, 0xc4c4c4),
    (30.0, 0xb4b6b8),
    (60.0, 0xbec0c1),
    (90.0, 0xcccccc),
    (120.0, 0xd5d5d5),
    (150.0, 0xd1d4d3),
    (180.0, 0xced0cf),
    (210.0, 0xc9cdce),
    (240.0, 0xc6c8c9),
    (270.0, 0xc0c4c8),
    (300.0, 0xbcc0c3),
    (330.0, 0xb6bcbc),
    (360.0, 0xd0d8dc),
];
/// How far down from its top a tab ends: where it starts to narrow, and where
/// it comes to a point.
const TAB_NARROWS: f32 = 292.0;
const TAB_ENDS: f32 = 357.0;
/// How far the tab's top edge reaches up at its inner end.
const TAB_LIFT: f32 = 22.0;

/// One strip: the tab and the body round it, drawn from `edge` (where its dark
/// side is, at each height) going `dir` (1 or -1) for `span`. `lit` is how much
/// of the strip is the open blade's.
pub(super) struct Strip {
    /// Where its edge is at the middle of the screen, and which way it bows
    /// from there: 1 outwards at the right, -1 at the left.
    pub(super) base: f32,
    pub(super) pull: f32,
    pub(super) dir: f32,
    pub(super) span: f32,
    pub(super) tab_top: f32,
    pub(super) lit: f32,
    pub(super) scheme: Scheme,
}

fn rows_between(from: f32, to: f32, step: f32) -> impl Iterator<Item = f32> {
    let count = ((to - from) / step).ceil().max(1.0) as usize;
    (0..=count).map(move |i| from + (to - from) * i as f32 / count as f32)
}

impl Strip {
    fn edge(&self, y: f32) -> f32 {
        self.base + self.pull * bow(y)
    }

    fn point(&self, d: f32, y: f32) -> [f32; 2] {
        [self.edge(y) + self.dir * d * self.span / SPAN, y]
    }

    /// A mesh of rows `(height, from, to)`, each between two distances across,
    /// shaded by `peak` for the colour at the top of the strip there.
    fn mesh(&self, canvas: &mut Canvas, rows: &[(f32, f32, f32)], peak: impl Fn(f32) -> Color, tab: bool) {
        const COLUMNS: [f32; 11] = [0.0, 0.04, 0.10, 0.17, 0.26, 0.47, 0.60, 0.72, 0.85, 0.94, 1.0];
        let mesh: Vec<Vec<([f32; 2], Color)>> = rows
            .iter()
            .map(|&(y, from, to)| {
                COLUMNS
                    .iter()
                    .map(|&u| {
                        let d = from + (to - from) * u;
                        let base = peak(y);
                        let shade = profile(d);
                        let color = if tab && self.lit > 0.0 { self.lit_tab(base, d, y, shade) } else { darker(base, shade) };
                        (self.point(d, y), color)
                    })
                    .collect()
            })
            .collect();
        canvas.mesh(&mesh);
    }

    /// The open blade's tab: a deep blue with a white rim at its dark side, in
    /// place of grey.
    fn lit_tab(&self, grey: Color, d: f32, y: f32, shade: f32) -> Color {
        let down = (y - self.tab_top).max(0.0);
        let deep = self.scheme.tab;
        let sheen = self.scheme.tab_light.mix(deep, (down / 34.0).clamp(0.0, 1.0));
        let blue = darker(sheen.mix(self.scheme.tab_light, 0.12 * (1.0 - (d / SPAN).min(1.0))), 0.5 + 0.5 * shade.min(1.0).powf(0.35));
        let rim = Color::rgb(0xd1d2cd);
        let blue = if d < 8.0 { rim.mix(blue, ((d - 3.0) / 5.0).clamp(0.0, 1.0)) } else { blue };
        let plain = darker(grey, shade);
        plain.mix(blue, self.lit)
    }

    pub(super) fn draw(&self, canvas: &mut Canvas) {
        let (top, shut) = (self.tab_top, self.tab_top + TAB_ENDS);
        // The body, all the way down, then the tab over it.
        let rows: Vec<(f32, f32, f32)> = rows_between(0.0, HEIGHT, 24.0).map(|y| (y, 0.0, SPAN)).collect();
        self.mesh(canvas, &rows, |y| along(&BODY, y), false);

        let mut rows = Vec::new();
        for j in 0..=6 {
            let s = j as f32 / 6.0;
            rows.push((top - TAB_LIFT + TAB_LIFT * s, 30.0 + 17.0 * (1.0 - s * s), SPAN));
        }
        // Its rounded corner at the outer side.
        for (rise, from) in [(0.0, 7.0), (1.2, 4.2), (2.6, 3.0), (5.0, 1.5)] {
            rows.push((top + rise, from, SPAN));
        }
        let narrows = top + TAB_NARROWS;
        for y in rows_between(top + 20.0, narrows, 24.0) {
            rows.push((y, 0.0, SPAN));
        }
        for y in rows_between(narrows, shut, 8.0).skip(1) {
            let s = (y - narrows) / (shut - narrows);
            rows.push((y, 0.0, SPAN - (SPAN - 5.0) * s * s));
        }
        let peak = |y: f32| along(&TAB, y - top);
        self.mesh(canvas, &rows, peak, true);

        // Its edge: a dark line, with a light one just inside it.
        let mut edge: Vec<[f32; 2]> = Vec::new();
        for j in 0..=8 {
            let k = j as f32 / 8.0;
            edge.push(self.point(46.0 - 16.0 * k * k, top - TAB_LIFT + TAB_LIFT * k));
        }
        for (d, rise) in [(24.0, 0.0), (14.0, 0.0), (8.0, 0.4), (5.0, 1.2), (3.0, 2.6), (2.0, 5.0), (1.5, 9.0)] {
            edge.push(self.point(d, top + rise));
        }
        polyline(canvas, &edge, 2.2, Color::BLACK.alpha(0.38 + 0.12 * self.lit));
        let inside: Vec<[f32; 2]> = edge.iter().map(|p| [p[0] + self.dir * 0.0, p[1] + 1.8]).collect();
        polyline(canvas, &inside, 1.2, Color::WHITE.alpha(0.55));
    }

    /// The name of the blade up its tab, reading downwards.
    pub(super) fn name(&self, canvas: &mut Canvas, name: &str, color: Color) {
        let y = self.tab_top + 14.0;
        let x = self.edge(y + 50.0) + self.dir * 28.0 * self.span / SPAN;
        let rect = Rect::new(x - 17.0, y, 34.0, 240.0);
        canvas.sideways(rect, 1.0, |canvas, across| {
            canvas.sized(1.22, |canvas| {
                canvas.text(across.x + 1.0, across.y + 1.0, Face::Body, Color::WHITE.alpha(0.40), name);
                canvas.text(across.x, across.y, Face::Body, color, name);
            });
        });
    }
}

pub(super) fn background(canvas: &mut Canvas) {
    let stops = [(0.0, 0xa7a7a7), (330.0, 0x9c9c9c), (510.0, 0x8e8e8e), (650.0, 0x9aa3a8), (720.0, 0xaab5bd)];
    let rows: Vec<Vec<([f32; 2], Color)>> = stops.iter().map(|&(y, hex)| vec![([0.0, y], Color::rgb(hex)), ([WIDTH, y], Color::rgb(hex))]).collect();
    canvas.mesh(&rows);
}

/// Where the outer edge of blade `i` is, at the middle of the screen, when it
/// is stacked at the left or the right.
fn left_slot(i: usize) -> f32 {
    LEFT + 47.0 * i as f32
}

fn right_slot(i: usize) -> f32 {
    WIDTH - (RIGHT + 52.0 * (NAMES.len() - 1 - i) as f32)
}

/// The panel between the stacks, with its header and footer.
pub(super) fn panel(canvas: &mut Canvas, at: f32, scheme: &Scheme) {
    let (left, right) = panel_edges(at);
    let edge = |y: f32, side: f32| if side < 0.0 { left - bow(y) } else { right + bow(y) };
    let mut stops: Vec<(f32, Color)> = HEADER_STOPS.iter().zip(scheme.header).map(|(&(y, _), c)| (y, c)).collect();
    stops.extend(PANEL_STOPS.iter().zip(scheme.panel).map(|(&(y, _), c)| (y, c)));
    stops.extend(FOOTER_STOPS.iter().zip(scheme.footer).map(|(&(y, _), c)| (y, c)));
    // Two rows share the height at which the header and footer begin.
    let mut heights: Vec<f32> = stops.iter().map(|&(y, _)| y).collect();
    heights.extend((0..=30).map(|i| i as f32 * 24.0));
    heights.sort_by(f32::total_cmp);
    heights.dedup();
    let at_y = |y: f32| {
        let after = stops.iter().position(|&(s, _)| s >= y).unwrap_or(stops.len() - 1);
        let (a, b) = (stops[after.saturating_sub(1)], stops[after]);
        a.1.mix(b.1, ((y - a.0) / (b.0 - a.0).max(0.001)).clamp(0.0, 1.0))
    };
    let rows: Vec<Vec<([f32; 2], Color)>> = heights
        .iter()
        .map(|&y| {
            let color = at_y(y);
            let (l, r) = (edge(y, -1.0), edge(y, 1.0));
            vec![([l, y], scheme.dark_edge), ([l + 4.0, y], color), ([r - 4.0, y], color), ([r, y], scheme.dark_edge)]
        })
        .collect();
    canvas.mesh(&rows);
    // The light of the room on the glass.
    for (cx, cy, w, h, alpha) in [(0.5, 0.46, 0.95, 0.34, 0.10), (0.30, 0.75, 0.55, 0.14, 0.07), (0.85, 0.32, 0.30, 0.2, 0.06)] {
        canvas.glow(left + (right - left) * cx, cy * HEIGHT, (right - left) * w, h * HEIGHT, Color::WHITE.alpha(alpha));
    }
    // The footer is lit from above.
    canvas.gradient_v(Rect::new(left - 2.0, 602.0, right - left + 4.0, 56.0), Color::WHITE.alpha(0.16), Color::WHITE.alpha(0.0));
    // The header's lower edge and the footer's upper one catch the light.
    for (y, strength) in [(84.5, 0.22), (601.0, 0.30)] {
        canvas.rect(Rect::new(edge(y, -1.0) + 4.0, y, edge(y, 1.0) - edge(y, -1.0) - 8.0, 1.5), Color::WHITE.alpha(strength));
    }
}

fn title_case(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// A button of the pad, round, with its letter.
fn pad_button(canvas: &mut Canvas, cx: f32, cy: f32, letter: &str, color: u32, lit: bool) {
    let fill = if lit { Color::rgb(color) } else { Color::rgb(0x1d4a80).alpha(0.75) };
    canvas.circle(cx, cy + 1.0, 12.0, Color::BLACK.alpha(0.25));
    canvas.round_gradient(Rect::centered(cx, cy, 24.0, 24.0), 12.0, fill.mix(Color::WHITE, if lit { 0.30 } else { 0.0 }), fill);
    let ink = if lit { Color::rgb(0x0d2b0a) } else { Color::rgb(0x0b1d36).alpha(0.85) };
    canvas.sized(0.85, |canvas| canvas.text_center(cx, cy - 11.0, Face::Label, if letter == "A" || letter == "Y" { ink } else { ink }, letter));
}

/// A hint to a button, its button at `x` and its words after.
pub(super) fn hint(canvas: &mut Canvas, x: f32, y: f32, letter: &str, color: u32, words: &str, lit: bool) {
    pad_button(canvas, x, y, letter, color, lit);
    let ink = Color::WHITE.alpha(if lit { 1.0 } else { 0.55 });
    canvas.sized(1.05, |canvas| { canvas.text_shadowed(x + 20.0, y - 13.0, Face::Body, ink, words); });
}

/// A hint with its button after its words, ending at `right`.
pub(super) fn hint_right(canvas: &mut Canvas, right: f32, y: f32, letter: &str, color: u32, words: &str, lit: bool) {
    let width = canvas.measure(Face::Body, words) * 1.05;
    pad_button(canvas, right - 12.0, y, letter, color, lit);
    let ink = Color::WHITE.alpha(if lit { 1.0 } else { 0.55 });
    canvas.sized(1.05, |canvas| { canvas.text_shadowed(right - 30.0 - width, y - 13.0, Face::Body, ink, words); });
}

fn footer(canvas: &mut Canvas, model: &Model, left: f32, right: f32) {
    let state = &model.blades;
    let games = state.open.is_some();
    let on_game = games && model.config.game_list() == GameList::List
        || games && state.open.is_some_and(|f| !model.games_in(f).is_empty());
    // On the disc in the drive, Y puts it out.
    let on_disc = !games && entries(model, state.vane).get(state.cursors[state.vane]).is_some_and(|entry| entry.game.is_some());
    // One that is not here yet can only be looked at.
    let awaited = theme::chosen(model).is_some_and(|at| model.games[at].is_awaited());
    hint(canvas, left + 28.0, 622.0, "Y", 0xe0a40c, if on_disc { "Eject" } else { "Details" }, on_game && !awaited || on_disc);
    hint(canvas, left + 28.0, 654.0, "X", 0x1464c8, "Favourite", on_game);
    let back = games || state.cursors[state.vane] > 0 || state.vane != HOME;
    hint_right(canvas, right - 30.0, 622.0, "B", 0xc8321e, "Back", back);
    hint_right(canvas, right - 30.0, 654.0, "A", 0x5ba313, if awaited { "Details" } else if games { "Play" } else { "Select" }, true);
}

/// What the open blade says: its name over the panel's header, and what is on it.
fn content(canvas: &mut Canvas, art: &mut Art, model: &Model, vane: usize, at: f32, scheme: &Scheme) {
    let state = &model.blades;
    let weight = (1.0 - (at - vane as f32).abs()).clamp(0.0, 1.0);
    if weight <= 0.0 {
        return;
    }
    let (left, right) = panel_edges(at);
    let before = canvas.opacity;
    canvas.opacity = before * weight;
    let lx = left + 18.0;
    let ink = scheme.ink;
    let open = (vane == state.vane).then_some(state.open).flatten();
    if let Some(filter) = open {
        let games = model.games_in(filter);
        let card = Rect::new(lx + 6.0, 36.0, right - left - 48.0, 88.0);
        canvas.shadow(card.offset(0.0, 3.0), 28.0, 10.0, 0.25);
        canvas.round_gradient(card, 28.0, Color::WHITE.alpha(0.30), Color::WHITE.alpha(0.10));
        canvas.round_frame(card, 28.0, 1.5, Color::WHITE.alpha(0.40));
        canvas.sized(1.4, |canvas| { canvas.text_shadowed(card.x + 32.0, card.y + 22.0, Face::Body, Color::WHITE, "Select a Game"); });
        canvas.text_right(card.right() - 28.0, card.y + 14.0, Face::Body, Color::WHITE.alpha(0.92), filter.name());
        canvas.text_right(card.right() - 28.0, card.y + 46.0, Face::Small, Color::WHITE.alpha(0.78), &model.clock_text());
        if games.is_empty() {
            let word = if model.scanning.is_some() { "Scanning…" } else { "Nothing here yet. Press A to look again." };
            canvas.sized(1.1, |canvas| { canvas.text_shadowed(lx + 34.0, 160.0, Face::Body, Color::WHITE, word); });
        } else if model.config.game_list() == GameList::List {
            let area = Rect::new(lx + 6.0, 138.0, right - left - 48.0, 462.0);
            listing::draw(canvas, art, model, &games, state.pos.value, area, 0.0, 1.0);
        }
        canvas.opacity = before;
        return;
    }
    canvas.sized(1.5, |canvas| { canvas.text_shadowed(lx + 8.0, 33.0, Face::Body, Color::WHITE, &title_case(NAMES[vane])); });
    let list = entries(model, vane);
    let cursor = state.cursors[vane].min(list.len().saturating_sub(1));
    let at_row = if vane == state.vane { state.row.value } else { cursor as f32 };
    let mut top = 112.0;
    if vane == MARKET {
        top = 248.0;
        store::market_card_blade(canvas, model, Rect::new(lx + 4.0, 93.0, 392.0, 140.0), ink);
    }
    if vane == HOME {
        top = 244.0;
        let card = Rect::new(lx + 4.0, 93.0, 392.0, 140.0);
        canvas.round_gradient(card, 14.0, Color::rgb(0x9eb4ce).alpha(0.72), Color::rgb(0x6f95c4).alpha(0.50));
        canvas.round_frame(card, 14.0, 2.0, Color::WHITE.alpha(0.50));
        let strip = Rect::new(card.x + 2.0, card.y + 2.0, card.w - 4.0, 36.0);
        canvas.smooth_corners(strip, [12.0, 12.0, 0.0, 0.0], Color::rgb(0x7f8fa6).alpha(0.80), Color::rgb(0x93a3b9).alpha(0.80));
        let name = model.profile.as_ref().map_or("Not signed in", |p| p.name.as_str());
        canvas.sized(1.15, |canvas| { canvas.text(card.x + 12.0, card.y + 4.0, Face::Body, ink, name); });
        let picture = Rect::new(card.x + 15.0, card.y + 50.0, 78.0, 78.0);
        canvas.rect(picture.inset(-3.0), Color::rgb(0x4b6a8c).alpha(0.8));
        canvas.rect(picture, Color::BLACK);
        match model.gamerpic {
            Some(texture) => canvas.image(picture, texture, Color::WHITE),
            None => canvas.icon(Icon::Person, picture.cx(), picture.cy() + 3.0, 70.0, Color::WHITE.alpha(0.75)),
        }
        let free = model.volumes.first().map_or(String::new(), |v| format!("{} GB", v.free >> 30));
        let score = model.profile.as_ref().map_or(String::new(), |p| p.gamerscore.to_string());
        for (row, (label, value)) in [("Games", model.games.iter().filter(|game| !game.is_awaited()).count().to_string()), ("Gamerscore", score), ("Free space", free)].into_iter().enumerate() {
            let y = card.y + 34.0 + row as f32 * 31.0;
            canvas.sized(1.1, |canvas| {
                canvas.text(card.x + 105.0, y, Face::Body, ink, label);
                canvas.text_right(card.right() - 18.0, y, Face::Body, ink, &value);
            });
        }
    }
    let bar = |place: f32| Rect::new(lx + 8.0, top + place * 49.5, 380.0, 49.5);
    let rows = list.iter().filter(|item| !item.wide).count();
    let pill = Rect::new(lx - 6.0, 528.0, right - left - 36.0, 46.0);
    let on_pill = list.get(cursor).is_some_and(|item| item.wide);
    // The highlight slides between rows, and out to the pill past the last.
    let lit = if on_pill { pill.inset(-1.0) } else { bar(at_row.min(rows.saturating_sub(1) as f32)).inset(1.0) };
    canvas.round_gradient(lit, 6.0, Color::WHITE.alpha(0.34), Color::WHITE.alpha(0.12));
    canvas.round_frame(lit, 6.0, 1.5, Color::WHITE.alpha(0.55));
    if let Some(item) = list.iter().find(|item| item.wide) {
        canvas.round_gradient(pill, 23.0, Color::BLACK.alpha(0.10), Color::WHITE.alpha(0.10));
        canvas.round_frame(pill, 23.0, 1.5, Color::BLACK.alpha(0.22));
        canvas.circle(pill.x + 30.0, pill.cy(), 27.0, Color::BLACK.alpha(0.10));
        canvas.round_frame(Rect::centered(pill.x + 30.0, pill.cy(), 54.0, 54.0), 27.0, 1.5, Color::BLACK.alpha(0.25));
        canvas.round_frame(Rect::centered(pill.x + 30.0, pill.cy(), 44.0, 44.0), 22.0, 1.5, Color::WHITE.alpha(0.30));
        match item.game {
            Some(index) => theme::tile(canvas, art, index, &model.games[index], Rect::centered(pill.x + 30.0, pill.cy(), 36.0, 36.0)),
            None => canvas.icon(item.icon, pill.x + 30.0, pill.cy(), 22.0, Color::BLACK.alpha(0.40)),
        }
        let label = canvas.fit(Face::Body, &item.label, (pill.w - 100.0) / 1.2);
        canvas.sized(1.2, |canvas| {
            canvas.text(pill.x + 74.0, pill.y + 9.0, Face::Body, ink, &label);
        });
    }
    for (place, item) in list.iter().filter(|item| !item.wide).enumerate() {
        let row = bar(place as f32);
        listing::rule(canvas, row.x, row.bottom() - 2.0, row.w, 0.9);
        canvas.icon(item.icon, row.x + 34.0, row.cy() - 1.0, 34.0, Color::WHITE.alpha(0.95));
        canvas.sized(1.1, |canvas| { canvas.text(row.x + 66.0, row.y + 11.0, Face::Body, ink, &item.label); });
        canvas.text_right(row.right() - 14.0, row.y + 15.0, Face::Body, ink.alpha(0.75), &item.value);
    }
    if let Some(item) = list.get(cursor) {
        let side = lx + 428.0;
        let width = (right - 36.0 - side).max(100.0);
        match item.game {
            Some(index) => {
                let case = Rect::centered(side + width / 2.0, 164.0, 160.0 / theme::CASE_HEIGHT, 160.0);
                theme::cover(canvas, art, index, &model.games[index], case);
            }
            None => canvas.icon(item.icon, side + width / 2.0, 158.0, 124.0, Color::WHITE.alpha(0.88)),
        }
        let steps = [(Rect::new(side, 258.0, width, 2.0), 0.30), (Rect::new(side, 260.0, width, 1.0), 0.18)];
        for (rect, alpha) in steps {
            canvas.rect(rect, if alpha > 0.2 { Color::BLACK.alpha(alpha) } else { Color::WHITE.alpha(alpha) });
        }
        let heading = canvas.fit(Face::Heading, &item.label, width / 1.12);
        canvas.sized(1.12, |canvas| { canvas.text(side, 270.0, Face::Heading, ink, &heading); });
        let mut y = 306.0;
        for line in theme::wrap(canvas, Face::Body, item.about, width / 1.1, 4) {
            canvas.sized(1.1, |canvas| { canvas.text(side, y, Face::Body, ink, &line); });
            y += 33.0;
        }
        if vane == MARKET {
            let count = store::market_count(&model.store, Page::ALL[cursor.min(Page::ALL.len() - 1)]);
            canvas.text(side, y + 6.0, Face::Small, ink.alpha(0.75), &count);
        }
    }
    canvas.opacity = before;
}

/// A library laid out in one of the ways that fill the screen.
fn showcase(canvas: &mut Canvas, art: &mut Art, model: &Model, filter: Filter, games: &[usize]) {
    let style = model.config.game_list();
    let pos = model.blades.pos.value;
    canvas.rect(Rect::new(0.0, 0.0, WIDTH, HEIGHT), Color::rgb(0x05070b).alpha(0.84));
    match style {
        GameList::Coverflow => coverflow::covers(canvas, art, model, games, pos, 1.0, coverflow::Line { height: 340.0, cx: WIDTH / 2.0, cy: 330.0, shine: 0.34 }),
        GameList::Nxe => nxe::game_row(canvas, art, model, games, pos, [0.0, -40.0], 1.0),
        _ => shelf::draw(canvas, art, model, games, pos, 1.0, shelf::Stage { k: 0.92, dx: 0.0, dy: 10.0 }),
    }
    canvas.text_center(WIDTH / 2.0, 30.0, Face::Heading, Color::WHITE, filter.name());
    let cursor = model.blades.game_cursors[filter_index(filter)].min(games.len() - 1);
    let name = canvas.fit(Face::Title, &model.games[games[cursor]].name, 1100.0);
    canvas.text_center(WIDTH / 2.0, 578.0, Face::Title, Color::WHITE, &name);
    let game = &model.games[games[cursor]];
    let awaited = game.is_awaited();
    let play = if awaited { "Details" } else { "Play" };
    let mut keys = vec![(Key::A, play), (Key::B, "Back"), (Key::X, "Favourite")];
    if !awaited {
        keys.insert(2, (Key::Y, "Details"));
    }
    theme::legend(canvas, 90.0, 690.0, Color::WHITE.alpha(0.66), &keys);
    if let Some(coming) = game.coming.as_ref().filter(|coming| awaited || coming.moving()) {
        theme::progress::caption(canvas, coming, WIDTH / 2.0 - 230.0, 640.0, 460.0, true, Color::WHITE.alpha(0.66));
        return;
    }
    canvas.text_center(WIDTH / 2.0, 634.0, Face::Small, Color::WHITE.alpha(0.66), &format!("{} of {}", cursor + 1, games.len()));
}

/// Where the top of each blade's tab is, when it is not the open one.
const TAB_TOPS: [f32; 6] = [150.0, 160.0, 152.0, 144.0, 138.0, 150.0];
const OPEN_TAB_TOP: f32 = 118.0;

pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model) {
    let state = &model.blades;
    let at = state.slide.value.clamp(0.0, (NAMES.len() - 1) as f32);
    background(canvas);
    let scheme = scheme_at(at, model);

    // The strips, the open blade's too: each a little way to the left of the
    // panel, or the right of it.
    let mut strips: Vec<(Strip, usize, Color)> = Vec::new();
    for i in 0..NAMES.len() {
        let moved = (at - i as f32 + 1.0).clamp(0.0, 1.0);
        let lit = (1.0 - (at - i as f32).abs()).clamp(0.0, 1.0);
        let tab_top = TAB_TOPS[i] + (OPEN_TAB_TOP - TAB_TOPS[i]) * lit;
        let own = scheme_at(i as f32, model);
        let ink = Color::rgb(0x383838).mix(own.ink, lit);
        let strip = if moved >= 1.0 {
            Strip { base: left_slot(i), pull: -1.0, dir: 1.0, span: 47.0 + 10.0 * lit, tab_top, lit, scheme: own }
        } else if moved <= 0.0 {
            Strip { base: right_slot(i), pull: 1.0, dir: -1.0, span: 52.0, tab_top, lit, scheme: own }
        } else {
            let base = right_slot(i) - 52.0 + (left_slot(i) - (right_slot(i) - 52.0)) * moved;
            Strip { base, pull: -1.0, dir: 1.0, span: 52.0 - 5.0 * moved + 10.0 * lit, tab_top, lit, scheme: own }
        };
        strip.draw(canvas);
        strips.push((strip, i, ink));
    }
    panel(canvas, at, &scheme);
    for (strip, i, ink) in &strips {
        strip.name(canvas, NAMES[*i], *ink);
    }

    if let Some(filter) = state.open {
        let games = model.games_in(filter);
        if !games.is_empty() && model.config.game_list() != GameList::List {
            showcase(canvas, art, model, filter, &games);
            return;
        }
    }
    for vane in 0..NAMES.len() {
        content(canvas, art, model, vane, at, &scheme);
    }
    let (left, right) = panel_edges(at);
    footer(canvas, model, left, right);
}
