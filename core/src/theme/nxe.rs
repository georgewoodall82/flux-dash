//! The theme after the Xbox 360's "New Xbox Experience": sections stacked
//! top to bottom, each a row of cards receding to the right on a curved
//! floor. Game libraries are cards in My Xbox that open rows of their own.

use xbox360_draw::draw::TextureId;

use crate::anim::Smooth;
use crate::app::{Avatar, Action, Filter, HEIGHT, MenuKind, Model, WIDTH};
use crate::art::{Art, Picture};
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::config::{BoxStyle, GameList, ThemeKind};
use crate::input::Button;
use crate::library::Category;
use crate::store::Page;
use crate::theme::{self, Key, Palette, coverflow, listing, shelf, store};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Settings,
    Files,
    Marketplace,
    MyXbox,
}

/// From the top of the list down; My Xbox is at the bottom, as on the
/// console.
const SECTIONS: [Section; 4] = [Section::Settings, Section::Files, Section::Marketplace, Section::MyXbox];
const SETTINGS: usize = 0;
const MARKET: usize = 2;
const HOME: usize = 3;

impl Section {
    fn name(self) -> &'static str {
        match self {
            Self::Settings => "System Settings",
            Self::Files => "Files",
            Self::Marketplace => "Marketplace",
            Self::MyXbox => "My Xbox",
        }
    }
}

enum Card {
    Game(usize),
    /// The game in the disc drive.
    Disc(usize),
    Action { label: String, caption: String, icon: Icon, action: Action },
    /// Opens the row of one library.
    Library(Filter),
    Profile,
    /// One of the Marketplace's pages.
    Store(Page),
    /// Goes to another section.
    Section { label: &'static str, icon: Icon, section: usize },
}

fn action(icon: Icon, label: impl Into<String>, caption: impl Into<String>, action: Action) -> Card {
    Card::Action { label: label.into(), caption: caption.into(), icon, action }
}

fn cards(model: &Model, section: Section) -> Vec<Card> {
    match section {
        Section::MyXbox => {
            let tray = if model.tray_open { "Close Tray" } else { "Open Tray" };
            let tray = action(Icon::TrayDisc, tray, "", Action::ToggleTray);
            // With a game in, it takes the tray's place and the tray moves to
            // where Play Disc is.
            let (first, last) = match model.disc {
                Some(disc) => (Card::Disc(disc.at), tray),
                None => (tray, action(Icon::Play, "Play Disc", "", Action::PlayDisc)),
            };
            let library = |category| Card::Library(Filter::Category(category));
            vec![
                first,
                Card::Profile,
                library(Category::Xbox360),
                library(Category::Arcade),
                library(Category::Originals),
                library(Category::Homebrew),
                library(Category::Emulators),
                Card::Library(Filter::Favourites),
                Card::Library(Filter::Recent),
                last,
                action(Icon::Folder, "File Manager", "", Action::Files(None)),
                action(Icon::Grid, "Coverflow", "", Action::SwitchTheme),
                Card::Section { label: "System Settings", icon: Icon::Gear, section: SETTINGS },
            ]
        }
        Section::Marketplace => Page::ALL.into_iter().map(Card::Store).collect(),
        Section::Files => {
            let mut cards = vec![action(Icon::Folder, "File Manager", "All drives", Action::Files(None))];
            cards.extend(model.volumes.iter().map(|v| {
                let icon = if v.name.starts_with("USB") { Icon::Usb } else { Icon::Hdd };
                action(icon, v.name.clone(), "", Action::Files(Some(v.root.clone())))
            }));
            cards
        }
        Section::Settings => vec![
            action(Icon::Palette, "Appearance", "", Action::Menu(MenuKind::Appearance)),
            action(Icon::Gamepad, "Library", "", Action::Menu(MenuKind::Library)),
            action(Icon::Clock, "General", "", Action::Menu(MenuKind::Settings)),
            action(Icon::Info, "System Info", "", Action::SystemInfo),
            action(Icon::Power, "Power", "", Action::Menu(MenuKind::Power)),
        ],
    }
}

fn library_cards(model: &Model, filter: Filter) -> Vec<Card> {
    let games: Vec<Card> = model.games_in(filter).into_iter().map(Card::Game).collect();
    if !games.is_empty() {
        return games;
    }
    let (label, caption) = match filter {
        _ if model.scanning.is_some() => ("Scanning…", "Looking through your drives"),
        Filter::Favourites => ("No favourites", "Press X on a game to add it"),
        Filter::Recent => ("Nothing yet", "Games you play appear here"),
        Filter::Category(Category::Arcade) => ("No games", "Put them in an Arcade folder"),
        Filter::Category(Category::Originals) => ("No games", "Put them in an Originals folder"),
        Filter::Category(Category::Homebrew) => ("No homebrew", "Put it in a Homebrew folder"),
        Filter::Category(Category::Emulators) => ("No emulators", "Put them in an Emulators folder"),
        _ => ("No games", "Put them in a Games folder"),
    };
    vec![action(Icon::Refresh, label, caption, Action::Rescan)]
}

fn library_icon(filter: Filter) -> Icon {
    match filter {
        Filter::Category(Category::Xbox360) => Icon::Gamepad,
        Filter::Category(category) => theme::category_icon(category),
        Filter::Favourites => Icon::Star,
        Filter::Recent => Icon::Clock,
        Filter::All => Icon::Grid,
    }
}

fn filter_index(filter: Filter) -> usize {
    Filter::ALL.iter().position(|&f| f == filter).unwrap_or(0)
}

#[derive(Debug)]
pub struct State {
    section: usize,
    /// The library whose row is showing instead of the section's.
    open: Option<Filter>,
    /// The last one opened, still drawn while it goes away.
    shown: Filter,
    cursors: [usize; SECTIONS.len()],
    game_cursors: [usize; Filter::ALL.len()],
    /// Position along the current row, in cards.
    pos: Smooth,
    /// Position down the list of sections.
    vpos: Smooth,
    /// 1 when a library is open.
    depth: Smooth,
}

impl Default for State {
    fn default() -> Self {
        Self {
            section: HOME,
            open: None,
            shown: Filter::All,
            cursors: [0; SECTIONS.len()],
            game_cursors: [0; Filter::ALL.len()],
            pos: Smooth::new(0.0, 13.0),
            vpos: Smooth::new(HOME as f32, 11.0),
            depth: Smooth::new(0.0, 12.0),
        }
    }
}

impl State {
    fn go_to(&mut self, section: usize) {
        self.section = section;
        self.vpos.target = section as f32;
        self.pos.set(self.cursors[section] as f32);
    }

    fn open(&mut self, filter: Filter) {
        self.open = Some(filter);
        self.shown = filter;
        self.depth.target = 1.0;
        self.pos.set(self.game_cursors[filter_index(filter)] as f32);
    }

    fn close(&mut self) {
        self.open = None;
        self.depth.target = 0.0;
        self.pos.set(self.cursors[self.section] as f32);
    }

    fn cursor(&self) -> usize {
        match self.open {
            Some(filter) => self.game_cursors[filter_index(filter)],
            None => self.cursors[self.section],
        }
    }

    fn set_cursor(&mut self, to: usize) {
        match self.open {
            Some(filter) => self.game_cursors[filter_index(filter)] = to,
            None => self.cursors[self.section] = to,
        }
    }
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

fn current_cards(model: &Model) -> Vec<Card> {
    match model.nxe.open {
        Some(filter) => library_cards(model, filter),
        None => cards(model, SECTIONS[model.nxe.section]),
    }
}

/// The section, whether a library is open, and the card selected.
pub fn whereabouts(model: &Model) -> (usize, bool, usize) {
    (model.nxe.section, model.nxe.open.is_some(), model.nxe.cursor())
}

pub fn press(model: &mut Model, button: Button) -> Option<Action> {
    let cards = current_cards(model);
    let last = cards.len().saturating_sub(1);
    let cursor = model.nxe.cursor().min(last);
    let section = model.nxe.section;
    let browsing = model.nxe.open.is_none();
    // A library of games may be laid out in a way that goes round.
    let list = match cards.get(cursor) {
        Some(Card::Game(_)) => model.config.game_list(),
        _ => GameList::Nxe,
    };
    let count = cards.len();
    let state = &mut model.nxe;
    let travel = |state: &mut State, by: isize| {
        let (to, turns) = list.travel(cursor, by, count);
        state.set_cursor(to);
        // The row goes on the way it was going.
        state.pos.value -= (turns * count as isize) as f32;
    };
    match button {
        Button::Left => travel(state, -1),
        Button::Right => travel(state, 1),
        Button::Lb => travel(state, -5),
        Button::Rb => travel(state, 5),
        Button::Lt => state.set_cursor(0),
        Button::Rt => state.set_cursor(last),
        // A list runs down the screen.
        Button::Up if !browsing && list == GameList::List => travel(state, -1),
        Button::Down if !browsing && list == GameList::List => travel(state, 1),
        Button::Up if browsing && section > 0 => state.go_to(section - 1),
        Button::Down if browsing && section + 1 < SECTIONS.len() => state.go_to(section + 1),
        Button::B => {
            if !browsing {
                state.close();
            } else if cursor > 0 {
                state.set_cursor(0);
            } else {
                state.go_to(HOME);
            }
        }
        Button::A => {
            return match cards.into_iter().nth(cursor)? {
                Card::Game(index) => Some(Action::Launch(index)),
                Card::Disc(_) => Some(Action::PlayDisc),
                Card::Action { action, .. } => Some(action),
                Card::Store(page) => Some(Action::OpenStorePage(page)),
                Card::Library(filter) => {
                    state.open(filter);
                    None
                }
                Card::Section { section, .. } => {
                    state.go_to(section);
                    None
                }
                Card::Profile => model.profile.is_none().then_some(Action::SignIn),
            };
        }
        Button::Y => {
            if let Some(Card::Disc(_)) = cards.get(cursor) {
                return Some(Action::Eject);
            }
            if let Some(Card::Game(index)) = cards.get(cursor) {
                return Some(Action::Details(*index));
            }
        }
        Button::X => {
            if let Some(Card::Game(index)) = cards.get(cursor) {
                return Some(Action::ToggleFavourite(*index));
            }
        }
        _ => {}
    }
    None
}

pub fn step(model: &mut Model, dt: f32) -> bool {
    // The row can have shrunk since the cursor was set.
    let last = current_cards(model).len().saturating_sub(1);
    let cursor = model.nxe.cursor().min(last);
    let state = &mut model.nxe;
    state.set_cursor(cursor);
    state.pos.target = cursor as f32;
    state.pos.step(dt) | state.vpos.step(dt) | state.depth.step(dt)
}

/// Goes to the Marketplace's channel.
pub fn show_market(model: &mut Model) {
    if model.nxe.open.is_some() {
        model.nxe.close();
    }
    model.nxe.go_to(MARKET);
}

pub fn on_market(model: &Model) -> bool {
    model.nxe.section == MARKET && model.nxe.open.is_none()
}

/// Whether the profile card, and so the avatar, is on the screen.
pub fn shows_avatar(model: &Model) -> bool {
    let state = &model.nxe;
    model.config.theme == ThemeKind::Nxe
        && model.config.avatar
        && state.section == HOME
        && state.open.is_none()
        && model.overlays.is_empty()
        // Cards left of the chosen one soon go off the screen.
        && state.cursors[HOME] <= 1
}

// The layout is measured from the console's own dashboard at 1280x720.

/// The height of the chosen cover in a line of them, and where its middle is:
/// under the library's name and clear of the hints.
const LINE_H: f32 = 300.0;
/// Where the other layouts stand: under the names, over the chosen one's.
const STAGE: shelf::Stage = shelf::Stage { k: 0.80, dx: 0.0, dy: 42.0 };
const LINE_CY: f32 = 392.0;
/// Its reflection is faint, for the name is written over it.
const LINE_SHINE: f32 = 0.16;
/// Left edge of the selected card.
pub(super) const ROW_X: f32 = 96.0;
/// The height on screen that the row recedes towards.
pub(super) const VANISH_Y: f32 = 379.0;
pub(super) const CARD_W: f32 = 420.0;
const COVER_W: f32 = (CARD_ABOVE + CARD_BELOW) / theme::CASE_HEIGHT;
pub(super) const CARD_ABOVE: f32 = 130.0;
pub(super) const CARD_BELOW: f32 = 188.0;
/// Width of a card picture on a selected card.
const ART_W: f32 = 262.0;
/// How far below the vanishing line the avatar's feet are, on a selected card.
const AVATAR_DROP: f32 = 238.0;
/// How fast cards shrink along the row.
const RECEDE: f32 = 0.342;
/// How far the row reaches, in selected card widths; covers are narrow and
/// need more to fill the screen.
const CARD_SPREAD: f32 = 2.905;
const COVER_SPREAD: f32 = 3.6;
const INK: Color = Color::rgb(0x45494d);

/// Where the card `k` places after the selected one stands, for cards
/// `width` wide when selected: its rectangle, size and opacity.
pub(super) fn place(k: f32, width: f32) -> (Rect, f32, f32) {
    let (s, x, alpha) = if k < 0.0 {
        (1.0, ROW_X + k * (width + 40.0), (1.0 + k * 1.2).max(0.0))
    } else {
        let s = 1.0 / (1.0 + RECEDE * k);
        let spread = if width < CARD_W { COVER_SPREAD } else { CARD_SPREAD };
        let right = ROW_X + width + width * spread * (1.0 - s);
        (s, right - width * s, (8.0 - k).clamp(0.0, 1.0))
    };
    let top = VANISH_Y - CARD_ABOVE * s;
    (Rect::new(x, top, width * s, (CARD_ABOVE + CARD_BELOW) * s), s, alpha)
}

/// `color`, a shade of the green theme, in the accent's hue.
fn tint(color: u32, accent: Option<Palette>) -> Color {
    let color = Color::rgb(color);
    let Some(palette) = accent else {
        return color;
    };
    let value = color.r.max(color.g).max(color.b);
    let low = color.r.min(color.g).min(color.b);
    let base = palette.base;
    let (base_max, base_min) = (base.r.max(base.g).max(base.b), base.r.min(base.g).min(base.b));
    // Keep this shade's brightness and how strongly it is colored.
    let strength = if value <= 0.0 { 0.0 } else { (value - low) / value };
    let strength = strength * ((base_max - base_min) / base_max.max(0.001)).min(1.0).powf(0.35);
    let channel = |c: f32| {
        let full = (c - base_min) / (base_max - base_min).max(0.001);
        value * (1.0 - strength * (1.0 - full))
    };
    Color { r: channel(base.r), g: channel(base.g), b: channel(base.b), a: color.a }
}

/// True when another accent replaces the theme's own green.
pub fn recoloured(model: &Model) -> bool {
    model.config.accent > 1
}

/// The accent to recolor with.
fn accent(model: &Model) -> Option<Palette> {
    recoloured(model).then(|| theme::palette(ThemeKind::Nxe, model.config.accent))
}

/// Where the floor starts, curving down to the left.
fn floor_edge(x: f32) -> f32 {
    let t = 1.0 - x / WIDTH;
    372.0 + 45.0 * t * t
}

const COLUMNS: usize = 16;
/// The floor's colors where it meets the wall.
const FLOOR_COLORS: [u32; 5] = [0x66696e, 0x74777c, 0x6e7275, 0x64676a, 0x505254];

/// Five colors spread evenly across the screen.
fn across(colors: &[u32; 5], x: f32, accent: Option<Palette>) -> Color {
    let at = (x / WIDTH * 4.0).clamp(0.0, 3.999);
    let i = at as usize;
    tint(colors[i], accent).mix(tint(colors[i + 1], accent), at - i as f32)
}

fn surface(canvas: &mut Canvas, rows: &[(fn(f32) -> f32, [u32; 5])], accent: Option<Palette>) {
    let rows: Vec<Vec<([f32; 2], Color)>> = rows
        .iter()
        .map(|(height, colors)| {
            (0..=COLUMNS)
                .map(|i| {
                    let x = WIDTH * i as f32 / COLUMNS as f32;
                    ([x, height(x)], across(colors, x, accent))
                })
                .collect()
        })
        .collect();
    canvas.mesh(&rows);
}

/// Fades the floor into the wall over a pixel and a half, so that the slope
/// where they meet does not show as steps.
fn soften_horizon(canvas: &mut Canvas) {
    let rows: Vec<Vec<([f32; 2], Color)>> = [(1.5, 0.0), (0.0, 1.0)]
        .iter()
        .map(|&(above, alpha)| {
            (0..=COLUMNS)
                .map(|i| {
                    let x = WIDTH * i as f32 / COLUMNS as f32;
                    ([x, floor_edge(x) - above], across(&FLOOR_COLORS, x, None).alpha(alpha))
                })
                .collect()
        })
        .collect();
    canvas.mesh(&rows);
}

/// The wall's colours from top to bottom, each row spread across the screen.
pub(super) type Wall = [[u32; 5]; 7];

pub(super) const GREEN_WALL: Wall = [
    [0x223514, 0x40681c, 0x567824, 0x475b32, 0x2f352e],
    [0x3b5a17, 0x6a9426, 0x70943c, 0x62775a, 0x434d43],
    [0x5f8325, 0x7ca752, 0x88a572, 0x7f957e, 0x67795f],
    [0x6f9542, 0x93b86c, 0xa4bc9a, 0x93a893, 0x8c9f6b],
    [0x86a86c, 0xb0cb90, 0xc4d8bc, 0xb4c4b0, 0xa6bb74],
    [0xc8e6dc, 0xd8eadc, 0xe4f2dc, 0xd4e2c8, 0xb8d07c],
    [0xe4f7f8, 0xd8e8dc, 0xc8d8c4, 0xa8b89c, 0x8aa050],
];

fn background(canvas: &mut Canvas, accent: Option<Palette>) {
    room(canvas, &GREEN_WALL, accent);
}

/// The wall and floor the row stands on.
pub(super) fn room(canvas: &mut Canvas, wall: &Wall, accent: Option<Palette>) {
    // The wall, lightening to a band of light where it meets the floor.
    surface(
        canvas,
        &[
            (|_| 0.0, wall[0]),
            (|_| 90.0, wall[1]),
            (|_| 180.0, wall[2]),
            (|_| 250.0, wall[3]),
            (|x| floor_edge(x) - 80.0, wall[4]),
            (|x| floor_edge(x) - 22.0, wall[5]),
            (floor_edge, wall[6]),
        ],
        accent,
    );
    surface(
        canvas,
        &[
            (floor_edge, FLOOR_COLORS),
            (|x| floor_edge(x) + 40.0, [0x54575d, 0x74787c, 0x767a7c, 0x686b6e, 0x494b4c]),
            (|_| 530.0, [0x747a81, 0x90969c, 0x868c90, 0x74787c, 0x4f5358]),
            (|_| 610.0, [0x959fa4, 0xb6c4c8, 0x9199a1, 0x70747a, 0x505256]),
            (|_| HEIGHT, [0x666a6d, 0x72767a, 0x5c5e60, 0x505050, 0x474747]),
        ],
        None,
    );
    soften_horizon(canvas);
    const BOKEH: [(f32, f32, f32, f32); 9] = [
        (540.0, 236.0, 26.0, 0.16),
        (602.0, 214.0, 14.0, 0.14),
        (965.0, 240.0, 24.0, 0.18),
        (986.0, 276.0, 30.0, 0.12),
        (720.0, 44.0, 70.0, 0.05),
        (1236.0, 250.0, 150.0, 0.07),
        (330.0, 40.0, 110.0, 0.05),
        (880.0, 130.0, 18.0, 0.10),
        (460.0, 250.0, 12.0, 0.16),
    ];
    for (x, y, size, alpha) in BOKEH {
        canvas.icon(Icon::Bokeh, x, y, size, Color::WHITE.alpha(alpha));
    }
}

/// The circles scattered over a card: position as a share of the card,
/// diameter at full size, shape and opacity.
const CIRCLES: [(f32, f32, f32, Icon, f32); 34] = [
    (0.11, 0.36, 46.0, Icon::Target, 0.13),
    (0.04, 0.72, 58.0, Icon::Target, 0.13),
    (0.10, 0.59, 17.0, Icon::Ring, 0.16),
    (0.05, 0.54, 13.0, Icon::Dot, 0.14),
    (0.14, 0.62, 26.0, Icon::Target, 0.11),
    (0.17, 0.74, 34.0, Icon::Ring, 0.10),
    (0.09, 0.63, 10.0, Icon::Dot, 0.17),
    (0.03, 0.48, 9.0, Icon::Ring, 0.20),
    (0.23, 0.67, 15.0, Icon::Dot, 0.10),
    (0.25, 0.47, 23.0, Icon::Ring, 0.12),
    (0.20, 0.81, 19.0, Icon::Ring, 0.08),
    (0.89, 0.47, 40.0, Icon::Ring, 0.15),
    (0.90, 0.47, 20.0, Icon::Dot, 0.07),
    (0.84, 0.36, 27.0, Icon::Target, 0.14),
    (0.93, 0.31, 17.0, Icon::Ring, 0.18),
    (0.88, 0.23, 22.0, Icon::Target, 0.12),
    (0.80, 0.27, 11.0, Icon::Dot, 0.16),
    (0.96, 0.40, 13.0, Icon::Dot, 0.14),
    (0.82, 0.46, 14.0, Icon::Ring, 0.17),
    (0.81, 0.57, 21.0, Icon::Target, 0.11),
    (0.91, 0.58, 30.0, Icon::Ring, 0.10),
    (0.86, 0.67, 16.0, Icon::Dot, 0.09),
    (0.96, 0.55, 24.0, Icon::Target, 0.12),
    (0.77, 0.40, 8.0, Icon::Dot, 0.20),
    (0.94, 0.19, 9.0, Icon::Ring, 0.22),
    (0.85, 0.16, 12.0, Icon::Dot, 0.10),
    (0.76, 0.54, 10.0, Icon::Ring, 0.14),
    (0.98, 0.68, 44.0, Icon::Ring, 0.09),
    (0.75, 0.71, 7.0, Icon::Dot, 0.14),
    (0.88, 0.76, 12.0, Icon::Ring, 0.10),
    (0.34, 0.80, 9.0, Icon::Dot, 0.09),
    (0.62, 0.93, 16.0, Icon::Ring, 0.07),
    (0.70, 0.30, 6.0, Icon::Dot, 0.14),
    (0.30, 0.22, 7.0, Icon::Dot, 0.08),
];

/// Shades of a card from top to bottom.
const SHADES: [(f32, u32); 8] = [
    (0.0, 0xdcfb28),
    (0.16, 0xd3f42a),
    (0.46, 0xa9e31e),
    (0.62, 0x93d210),
    (0.73, 0x70a41c),
    (0.84, 0x517b1a),
    (0.93, 0x354e19),
    (1.0, 0x293a1b),
];

fn card_face(canvas: &mut Canvas, rect: Rect, s: f32, accent: Option<Palette>) {
    let stops = SHADES.map(|(at, color)| (at, tint(color, accent)));
    canvas.bands(rect, 7.0 * s, &stops);
    let narrow = (rect.w / (CARD_W * s)).min(1.0);
    canvas.clipped(rect.inset(1.0), |canvas| {
        canvas.glow(rect.cx() - rect.w * 0.08, rect.y, rect.w * 1.25, rect.h * 0.85, tint(0xfdffc8, accent).alpha(0.80));
        for (u, v, size, icon, alpha) in CIRCLES {
            let size = size * s * (0.45 + 0.55 * narrow);
            canvas.icon(icon, rect.x + rect.w * u, rect.y + rect.h * v, size, tint(0xf4ffb4, accent).alpha(alpha));
        }
    });
    canvas.round_frame(rect, 7.0 * s, 1.0, Color::WHITE.alpha(0.16));
}

/// The large glassy picture of a card, with its reflection in the card.
fn emblem(canvas: &mut Canvas, rect: Rect, s: f32, icon: Icon, accent: Option<Palette>) {
    // The disc fills four fifths of its cell; the others are drawn alike.
    let side = 204.0 * s;
    let (cx, cy) = (rect.cx(), rect.y + rect.h * 0.425);
    let at = Rect::centered(cx, cy, side, side);
    canvas.glow(cx, cy + 6.0 * s, side * 1.15, side * 1.15, Color::BLACK.alpha(0.20));
    // A rim of shadow lifts it off the card.
    let rim = Rect::centered(cx, cy + 3.0 * s, side + 7.0 * s, side + 7.0 * s);
    canvas.icon_in(icon, rim, Color::BLACK.alpha(0.14), Color::BLACK.alpha(0.30), false);
    canvas.icon_in(icon, at, Color::WHITE, tint(0xdcff5a, accent), false);
    // A sheen across the upper half.
    canvas.clipped(Rect::new(at.x, at.y, at.w, at.h * 0.52), |canvas| {
        canvas.icon_in(icon, at, Color::WHITE.alpha(0.55), Color::WHITE.alpha(0.25), false);
    });
    let below = Rect::new(at.x, at.y + side * 0.88, side, side);
    canvas.clipped(Rect::new(rect.x, rect.y, rect.w, rect.h - 2.0), |canvas| {
        canvas.icon_in(icon, below, Color::WHITE.alpha(0.20), Color::WHITE.alpha(0.0), true);
    });
}

/// Which of the card pictures goes on `card`.
fn art_name(card: &Card) -> Option<&'static str> {
    Some(match card {
        Card::Library(Filter::Category(category)) => match category {
            Category::Xbox360 => "Xbox360",
            Category::Arcade => "XBLA",
            Category::Originals => "Xbox1",
            Category::Homebrew => "Homebrew",
            Category::Emulators => "Emulators",
        },
        Card::Library(Filter::Favourites) => "Favs",
        Card::Library(Filter::Recent) => "RecentlyPlayed",
        Card::Library(Filter::All) => "Xbox360",
        Card::Section { .. } => "Settings",
        Card::Profile => "KaiBuddy",
        Card::Action { action, .. } => match action {
            Action::ToggleTray | Action::PlayDisc => "Dvd",
            Action::Files(None) => "FileManager",
            Action::Files(Some(_)) => "Nand",
            Action::SwitchTheme | Action::Menu(MenuKind::Appearance) => "Skins",
            Action::Menu(MenuKind::Library) => "Xbox360",
            Action::Menu(MenuKind::Settings) => "System",
            Action::Menu(MenuKind::Power) => "FSDPlugIn",
            Action::SystemInfo => "About",
            Action::Rescan => "XlinkKai",
            _ => return None,
        },
        Card::Game(_) | Card::Disc(_) | Card::Store(_) => return None,
    })
}

/// The picture on a card: the one from the `icons` folder, or else `icon`.
fn picture(canvas: &mut Canvas, model: &Model, card: &Card, rect: Rect, s: f32, icon: Icon) {
    let Some(art) = art_name(card).and_then(|name| model.card_art.get(name)) else {
        emblem(canvas, rect, s, icon, accent(model));
        return;
    };
    // Its reflection is part of it.
    let w = ART_W * s;
    let h = w * art.height / art.width;
    canvas.image(Rect::new(rect.cx() - w / 2.0, rect.y + 12.0 * s, w, h), art.texture, Color::WHITE);
}

fn label(canvas: &mut Canvas, rect: Rect, s: f32, text: &str, caption: &str) {
    let x = rect.x + 18.0 * s;
    let lift = if caption.is_empty() { 0.0 } else { 16.0 };
    canvas.sized(1.22 * s, |canvas| {
        canvas.text_shadowed(x, rect.bottom() - (68.0 + lift) * s, Face::Body, Color::WHITE, text);
    });
    if !caption.is_empty() {
        canvas.sized(s, |canvas| {
            canvas.text_shadowed(x, rect.bottom() - 44.0 * s, Face::Small, Color::WHITE.alpha(0.8), caption);
        });
    }
}

/// The gamerscore mark: a G in a disc.
fn score(canvas: &mut Canvas, x: f32, y: f32, scale: f32, value: u32) -> f32 {
    let mut width = 0.0;
    canvas.sized(scale, |canvas| {
        let text = value.to_string();
        width = canvas.measure(Face::Body, &text);
        canvas.text_shadowed(x, y, Face::Body, Color::WHITE, &text);
    });
    let center = x + width + 17.0 * scale;
    canvas.circle(center, y + 16.0 * scale, 10.5 * scale, Color::WHITE);
    canvas.sized(scale * 0.95, |canvas| canvas.text_center(center, y + 4.5 * scale, Face::Label, Color::rgb(0x6c9c14), "G"));
    width + 28.0 * scale
}

fn profile_card(canvas: &mut Canvas, art: &mut Art, model: &Model, rect: Rect, s: f32) {
    let Some(profile) = &model.profile else {
        picture(canvas, model, &Card::Profile, rect, s, Icon::Person);
        label(canvas, rect, s, "Sign In", "");
        return;
    };
    let x = rect.x + 18.0 * s;
    canvas.sized(1.32 * s, |canvas| {
        canvas.text_shadowed(x, rect.y + 24.0 * s, Face::Body, Color::WHITE, &profile.name);
    });
    score(canvas, x, rect.y + 60.0 * s, 1.1 * s, profile.gamerscore);
    canvas.sized(1.18 * s, |canvas| {
        canvas.text_shadowed(x, rect.y + 136.0 * s, Face::Small, Color::WHITE, "Latest Games");
    });
    let recent = model.games_in(Filter::Recent);
    for (n, &index) in recent.iter().take(4).enumerate() {
        let at = Rect::new(x + n as f32 * 76.0 * s, rect.y + 168.0 * s, 66.0 * s, 92.0 * s);
        canvas.shadow(at.offset(0.0, 3.0 * s), 2.0, 9.0 * s, 0.30);
        theme::tile(canvas, art, index, &model.games[index], at);
    }
}

/// One card that is not a game.
fn action_card(canvas: &mut Canvas, art: &mut Art, model: &Model, card: &Card, rect: Rect, s: f32) {
    let accent = accent(model);
    card_face(canvas, rect, s, accent);
    match card {
        Card::Action { label: text, caption, icon, .. } => {
            picture(canvas, model, card, rect, s, *icon);
            label(canvas, rect, s, text, caption);
        }
        Card::Library(filter) => {
            picture(canvas, model, card, rect, s, library_icon(*filter));
            label(canvas, rect, s, filter.name(), "");
        }
        Card::Section { label: text, icon, .. } => {
            picture(canvas, model, card, rect, s, *icon);
            label(canvas, rect, s, text, "");
        }
        Card::Profile => profile_card(canvas, art, model, rect, s),
        Card::Disc(index) => {
            let game = &model.games[*index];
            let height = rect.h - 124.0 * s;
            let case = Rect::centered(rect.cx(), rect.y + 18.0 * s + height / 2.0, height / theme::CASE_HEIGHT, height);
            theme::cover(canvas, art, *index, game, case);
            let name = canvas.fit(Face::Body, &game.name, (rect.w - 36.0 * s) / (1.22 * s));
            label(canvas, rect, s, &name, "In the disc drive");
        }
        Card::Game(_) | Card::Store(_) => {}
    }
}

/// The text a card shows on the floor's reflection of it.
fn card_name<'a>(model: &'a Model, card: &'a Card) -> &'a str {
    match card {
        Card::Action { label, .. } => label,
        Card::Library(filter) => filter.name(),
        Card::Section { label, .. } => label,
        Card::Profile => model.profile.as_ref().map_or("Sign In", |_| ""),
        Card::Disc(index) => &model.games[*index].name,
        Card::Game(_) | Card::Store(_) => "",
    }
}

/// The profile's avatar, or the blank figure when there is none. It stands in
/// front of the profile card, whose rectangle and size these are, and keeps
/// its place on it.
fn avatar(canvas: &mut Canvas, avatar: Avatar, blank: Option<Picture>, card: Rect, s: f32) {
    let x = card.x + card.w * 0.90;
    let feet = card.y + (CARD_ABOVE + AVATAR_DROP) * s;
    let shadow = |canvas: &mut Canvas, w: f32| {
        canvas.glow(x, feet - 8.0 * s, w, 40.0 * s, Color::BLACK.alpha(0.50));
    };
    let picture = match avatar {
        Avatar::Loading => return,
        Avatar::Blank => None,
        Avatar::Ready(picture) => Some(picture),
    };
    match picture {
        Some(picture) => {
            let (w, h) = (picture.width * s, picture.height * s);
            shadow(canvas, h * 0.44);
            // A faint reflection in the floor, then the figure.
            let mirror = Rect::new(x - w / 2.0, feet - 5.0 * s, w, h * 0.22);
            let uv = [0.0, 1.0, 1.0, 0.78];
            canvas.image_part(mirror, picture.texture, uv, Color::WHITE.alpha(0.22), Color::WHITE.alpha(0.0));
            canvas.image(Rect::new(x - w / 2.0, feet - h, w, h), picture.texture, Color::WHITE);
        }
        None if blank.is_some() => {
            // The dashboard's own figure, filled in with one dark colour.
            let Some(blank) = blank else { return };
            let (w, h) = (blank.width * s, blank.height * s);
            shadow(canvas, w * 1.5);
            canvas.image(Rect::new(x - w / 2.0, feet - h, w, h), blank.texture, Color::rgb(0x1e2b34));
        }
        None => {
            let size = 400.0 * s;
            shadow(canvas, size * 0.57);
            let at = Rect::new(x - size / 2.0, feet - 12.0 * s - size * 0.95, size, size);
            canvas.icon_in(Icon::Silhouette, at, Color::rgb(0x14263a), Color::rgb(0x1b2f46), false);
        }
    }
}

/// The turn of a game's box in the row, which shows its spine, and how much
/// more the others are turned than the chosen one.
const BOX_YAW: f32 = 0.34;
const BOX_YAW_MORE: f32 = 0.42;

/// A row of cards, `offset` from its place.
fn row(canvas: &mut Canvas, art: &mut Art, model: &Model, cards: &[Card], pos: f32, offset: [f32; 2], alpha: f32) {
    let game_row = matches!(cards.first(), Some(Card::Game(_)));
    let width = if game_row { COVER_W } else { CARD_W };
    let first = (pos.floor() as isize - 1).max(0) as usize;
    let end = (pos.ceil() as usize + 9).min(cards.len());
    // Farthest first, so nearer cards cover it.
    for i in (first..end).rev() {
        let (rect, s, visible) = place(i as f32 - pos, width);
        if visible <= 0.0 {
            continue;
        }
        let rect = rect.offset(offset[0], offset[1]);
        canvas.opacity = alpha * visible;
        // A game's reflection starts where it stands; a card floats a little.
        let gap = if matches!(cards[i], Card::Game(_)) { 0.5 } else { 3.0 };
        let axis = rect.bottom() + gap;
        let boxed = matches!(cards[i], Card::Game(_)) && model.config.boxes == BoxStyle::Solid;
        if boxed {
            // A rectangle's shadow would show past a turned box.
            canvas.glow(rect.cx(), rect.bottom() + 2.0, rect.w * 1.3, 30.0 * s, Color::BLACK.alpha(0.45));
        } else {
            canvas.shadow(rect.offset(5.0 * s, 6.0 * s), 8.0, 20.0 * s, 0.28);
        }
        match &cards[i] {
            Card::Game(index) => {
                let game = &model.games[*index];
                // The chosen one is turned a little less, and its reflection,
                // with the name over it, is fainter.
                let away = (i as f32 - pos).abs().min(1.0);
                let shine = 0.17 + 0.15 * away;
                let front = if boxed {
                    let yaw = BOX_YAW + BOX_YAW_MORE * away * away * (3.0 - 2.0 * away);
                    canvas.mirrored(axis, rect.h * 0.6, shine, |canvas| {
                        theme::case(canvas, art, *index, game, rect, yaw, 0.0);
                    });
                    Some(theme::case(canvas, art, *index, game, rect, yaw, 0.0))
                } else {
                    canvas.mirrored(axis, rect.h * 0.6, shine, |canvas| theme::cover(canvas, art, *index, game, rect));
                    theme::cover(canvas, art, *index, game, rect);
                    None
                };
                canvas.card = front;
                if model.config.is_favourite(&game.key()) {
                    canvas.icon(Icon::Star, rect.right() - 20.0 * s, rect.y + 20.0 * s, 34.0 * s, Color::rgb(0xffd23c));
                }
                canvas.card = None;
            }
            Card::Store(page) => store::market_card(canvas, &model.store, rect, s, axis, *page),
            card => {
                let accent = accent(model);
                canvas.mirrored(axis, 76.0 * s, 0.24, |canvas| {
                    let stops = SHADES.map(|(at, color)| (at, tint(color, accent)));
                    canvas.bands(rect, 7.0 * s, &stops);
                    label(canvas, rect, s, card_name(model, card), "");
                });
                action_card(canvas, art, model, card, rect, s);
                // Drawn here, so that nearer cards pass in front of it.
                if matches!(card, Card::Profile) && model.config.avatar {
                    avatar(canvas, model.avatar, model.card_art.get("AvatarSilhouette"), rect, s);
                }
            }
        }
    }
    canvas.opacity = 1.0;
}

/// The height the row recedes towards, `lift` above its place.
pub fn row_horizon(lift: f32) -> f32 {
    VANISH_Y - lift
}

/// A row of `games` alone, for another theme.
pub fn game_row(canvas: &mut Canvas, art: &mut Art, model: &Model, games: &[usize], pos: f32, offset: [f32; 2], alpha: f32) {
    let cards: Vec<Card> = games.iter().map(|&index| Card::Game(index)).collect();
    row(canvas, art, model, &cards, pos, offset, alpha);
}

/// An open library as a line of covers, `depth` of the way in, with the
/// chosen game's name under it.
fn cover_line(canvas: &mut Canvas, art: &mut Art, model: &Model, games: &[usize], pos: f32, depth: f32) {
    let cx = WIDTH / 2.0 + (1.0 - depth) * 360.0;
    coverflow::covers(canvas, art, model, games, pos, depth, coverflow::Line { height: LINE_H, cx, cy: LINE_CY, shine: LINE_SHINE });
}

fn line_caption(canvas: &mut Canvas, model: &Model, games: &[usize], depth: f32) {
    let cursor = model.nxe.cursor().min(games.len().saturating_sub(1));
    let Some(game) = games.get(cursor).map(|&i| &model.games[i]) else {
        return;
    };
    let cx = WIDTH / 2.0 + (1.0 - depth) * 360.0;
    let y = LINE_CY + LINE_H / 2.0 + 14.0;
    canvas.opacity = depth;
    // The reflections darken behind the words.
    canvas.glow(cx, y + 26.0, 560.0, 100.0, Color::BLACK.alpha(0.42));
    let name = canvas.fit(Face::Heading, &game.name, 760.0);
    let width = canvas.measure(Face::Heading, &name);
    canvas.text_shadowed(cx - width / 2.0, y, Face::Heading, Color::WHITE, &name);
    if let Some(coming) = game.coming.as_ref().filter(|coming| game.is_awaited() || coming.moving()) {
        theme::progress::caption(canvas, coming, cx - 210.0, y + 38.0, 420.0, true, Color::WHITE.alpha(0.80));
        canvas.opacity = 1.0;
        return;
    }
    let count = format!("{} of {}", cursor + 1, games.len());
    canvas.sized(1.12, |canvas| canvas.text_center(cx, y + 36.0, Face::Small, Color::WHITE.alpha(0.80), &count));
    canvas.opacity = 1.0;
}

/// The position in the row and, for a game, its name, under the selected
/// card.
fn row_caption(canvas: &mut Canvas, model: &Model, cards: &[Card], offset: [f32; 2], alpha: f32) {
    let cursor = model.nxe.cursor().min(cards.len().saturating_sub(1));
    let (x, bottom) = (ROW_X + offset[0], VANISH_Y + CARD_BELOW + offset[1]);
    let count = format!("{} of {}", cursor + 1, cards.len());
    canvas.opacity = alpha;
    let mut y = bottom + 9.0;
    if let Some(Card::Game(index)) = cards.get(cursor) {
        let game = &model.games[*index];
        let name = canvas.fit(Face::Heading, &game.name, 620.0);
        canvas.text_shadowed(x, y, Face::Heading, Color::WHITE, &name);
        y += 34.0;
        if let Some(coming) = game.coming.as_ref().filter(|coming| game.is_awaited() || coming.moving()) {
            // The buttons are just below: there is one line for it.
            theme::progress::line(canvas, coming, x, y + 6.0, 300.0, 860.0);
            canvas.opacity = 1.0;
            return;
        }
    }
    // How much of it there is, on the Marketplace.
    let count = match cards.get(cursor) {
        Some(Card::Store(page)) => format!("{count}  ·  {}", store::market_count(&model.store, *page)),
        _ => count,
    };
    canvas.sized(1.12, |canvas| {
        canvas.text(x, y, Face::Small, INK, &count);
    });
    canvas.opacity = 1.0;
}

/// The names of the sections up to the current one, which is large.
fn section_names(canvas: &mut Canvas, model: &Model, at: f32) {
    // Middle height, text size and opacity at each distance above.
    const STOPS: [(f32, f32, f32); 6] =
        [(203.0, 38.0, 1.0), (159.0, 28.0, 0.56), (126.0, 21.0, 0.44), (99.0, 17.0, 0.32), (74.0, 15.0, 0.18), (52.0, 13.0, 0.0)];
    let names = SECTIONS.iter().map(|s| s.name()).chain([model.nxe.shown.name()]);
    for (i, name) in names.enumerate() {
        let above = at - i as f32;
        // Sections below the current one have left the list.
        let (y, size, alpha) = if above < 0.0 {
            (STOPS[0].0 - above * 50.0, STOPS[0].1, 1.0 + above * 2.0)
        } else {
            let from = (above as usize).min(STOPS.len() - 2);
            let t = (above - from as f32).min(1.0);
            let (a, b) = (STOPS[from], STOPS[from + 1]);
            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
        };
        if alpha <= 0.0 {
            continue;
        }
        let face = if size > 30.0 { Face::Title } else { Face::Heading };
        let scale = size / if size > 30.0 { 44.0 } else { 26.0 };
        let current = (1.0 - above.abs()).max(0.0);
        canvas.sized(scale, |canvas| {
            let top = y - canvas.assets.line_height(face) * scale / 2.0;
            canvas.text_shadowed(ROW_X, top, face, Color::WHITE.alpha(alpha), name);
        });
        if current > 0.0 {
            canvas.round_rect(Rect::new(ROW_X - 14.0, y - 6.0, 9.0, 9.0), 1.0, Color::WHITE.alpha(current));
        }
    }
}

/// Gamertag, score and picture in the top corner, over the clock.
pub(super) fn gamer_card(canvas: &mut Canvas, model: &Model, gamerpic: Option<TextureId>) {
    let picture = Rect::new(1119.0, 66.0, 62.0, 62.0);
    canvas.shadow(picture.offset(0.0, 2.0), 3.0, 10.0, 0.35);
    canvas.round_gradient(picture, 3.0, Color::rgb(0xb9c2c8), Color::rgb(0x586066));
    match gamerpic {
        Some(texture) => canvas.image(picture.inset(2.0), texture, Color::WHITE),
        None => canvas.icon(Icon::Person, picture.cx(), picture.cy() + 3.0, 56.0, Color::WHITE.alpha(0.85)),
    }
    let right = picture.x - 8.0;
    canvas.sized(1.22, |canvas| {
        let name = model.profile.as_ref().map_or("Sign In", |p| p.name.as_str());
        let width = canvas.measure(Face::Body, name);
        canvas.text_shadowed(right - width, 64.0, Face::Body, Color::WHITE, name);
    });
    if let Some(profile) = &model.profile {
        let width = canvas.measure(Face::Body, &profile.gamerscore.to_string()) + 28.0;
        score(canvas, right - width, 98.0, 1.0, profile.gamerscore);
    }
    let mut line = model.clock_text();
    if let Some(t) = model.info.temperatures {
        line = format!("CPU {:.0}°   GPU {:.0}°   {line}", t.cpu, t.gpu);
    }
    canvas.text_right(picture.right(), 140.0, Face::Small, Color::WHITE.alpha(0.70), &line);
}

pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model) {
    let state = &model.nxe;
    let accent = accent(model);
    background(canvas, accent);
    // The Marketplace's channel has walls of its own, which come up as it
    // does.
    let near = (1.0 - (state.vpos.value - MARKET as f32).abs()) * (1.0 - state.depth.value);
    if near > 0.0 {
        canvas.opacity = near.min(1.0);
        store::market_room(canvas, model);
        canvas.opacity = 1.0;
    }

    let depth = state.depth.value;
    let pos = state.pos.value;
    // The row of each section near the current one.
    for (i, &section) in SECTIONS.iter().enumerate() {
        let rel = i as f32 - state.vpos.value;
        let alpha = (1.0 - rel.abs()) * (1.0 - depth);
        if alpha <= 0.0 {
            continue;
        }
        let cards = cards(model, section);
        let current = i == state.section && state.open.is_none();
        let pos = if current { pos } else { state.cursors[i] as f32 };
        let offset = [-depth * 240.0, rel * 420.0];
        row(canvas, art, model, &cards, pos, offset, alpha);
        if current {
            row_caption(canvas, model, &cards, offset, alpha);
        }
    }
    if depth > 0.0 {
        let cards = library_cards(model, state.shown);
        let open = state.open.is_some();
        let pos = if open { pos } else { state.game_cursors[filter_index(state.shown)] as f32 };
        let offset = [(1.0 - depth) * 360.0, 0.0];
        let games = model.games_in(state.shown);
        // An empty library has a card saying so, which the row shows.
        let list = model.config.game_list();
        if list != GameList::Nxe && !games.is_empty() {
            if list == GameList::List {
                // The picture may stand beside the names of the sections;
                // the list starts under them.
                let area = Rect::new(116.0, 186.0 + (1.0 - depth) * 60.0, 1060.0, 450.0);
                listing::draw(canvas, art, model, &games, pos, area, 56.0, depth);
            } else if list == GameList::Coverflow {
                cover_line(canvas, art, model, &games, pos, depth);
            } else {
                let mut stage = shelf::Stage { dx: (1.0 - depth) * 360.0, ..STAGE };
                // The aisle's far end is high up: keep it under the names.
                if list == GameList::Aisle {
                    stage.dy += 45.0;
                    stage.k = 0.76;
                }
                shelf::draw(canvas, art, model, &games, pos, depth, stage);
            }
            if open && list != GameList::List {
                line_caption(canvas, model, &games, depth);
            }
        } else {
            row(canvas, art, model, &cards, pos, offset, depth);
            if open {
                row_caption(canvas, model, &cards, offset, depth);
            }
        }
    }

    section_names(canvas, model, state.vpos.value + depth);
    gamer_card(canvas, model, model.gamerpic);

    let on_game = state.open.is_some_and(|filter| !model.games_in(filter).is_empty());
    let mut hints = vec![(Key::A, "Select")];
    if state.open.is_some() || state.section != HOME || state.cursor() > 0 {
        hints.push((Key::B, "Back"));
    }
    if on_game {
        // One that is not here yet can only be looked at.
        if theme::chosen(model).is_some_and(|at| model.games[at].is_awaited()) {
            hints[0] = (Key::A, "Details");
        } else {
            hints.push((Key::Y, "Details"));
        }
        hints.push((Key::X, "Favourite"));
    }
    let cards = current_cards(model);
    if matches!(cards.get(model.nxe.cursor().min(cards.len().saturating_sub(1))), Some(Card::Disc(_))) {
        hints.push((Key::Y, "Eject"));
    }
    theme::legend(canvas, ROW_X + 2.0, 650.0, Color::WHITE, &hints);
}
