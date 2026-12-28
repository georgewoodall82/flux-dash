//! The Marketplace: its hub and pages, what it asks before a download, and the
//! card that shows one while something else is on the screen.
//!
//! It fills the screen and is dark under every theme, in the theme's colour.

use super::{Key, Palette, bar, card_place, colours, legend, size_text, wrap};
use crate::app::{HEIGHT, Model, Overlay, WIDTH};
use crate::archive::{Kind, Title};
use crate::homebrew::Package;
use crate::assets::{Face, Icon};
use crate::discsets;
use crate::pick::{self, Line, Pick, State};
use crate::canvas::{Canvas, Color, Rect};
use crate::store::{self, Active, Form, Listing, Page, Phase, Room};

const INK: Color = Color::rgb(0xf3f5f8);
const DIM: Color = Color::rgb(0x8f98a8);
const PANEL: u32 = 0x1a1f29;
const RAISED: u32 = 0x252b37;
const GREEN: u32 = 0x5ba313;
const GOOD: u32 = 0x8fd93f;
const AMBER: u32 = 0xf2b33d;
const RED: u32 = 0xff6b5a;

/// The edges everything keeps to, inside what a television may cut off.
const LEFT: f32 = 64.0;
const RIGHT: f32 = 1216.0;
const LIST_TOP: f32 = 162.0;
const LIST_WIDTH: f32 = 750.0;
const ROW: f32 = 62.0;

fn icon_of(kind: Kind) -> Icon {
    match kind {
        Kind::Arcade => Icon::Arcade,
        Kind::Disc | Kind::Image => Icon::Disc,
        Kind::App => Icon::Grid,
        Kind::AddOn => Icon::File,
        Kind::Update => Icon::Refresh,
        Kind::Indie | Kind::Other => Icon::Gamepad,
        Kind::Homebrew => Icon::Homebrew,
        Kind::Emulator => Icon::Emulator,
        Kind::Dashboard => Icon::Home,
        Kind::Live => Icon::Person,
        Kind::Extra => Icon::Gear,
    }
}

/// The colour a kind of title is told apart by.
fn tint(kind: Kind) -> Color {
    Color::rgb(match kind {
        Kind::Arcade => 0xf28c1b,
        Kind::Indie => 0x8a63d2,
        Kind::Disc | Kind::Image => 0x67ab1c,
        Kind::App => 0x1a9e96,
        Kind::AddOn | Kind::Update => 0x3b82c4,
        Kind::Other => 0x6c7686,
        Kind::Homebrew => 0xc2496b,
        Kind::Emulator => 0x8a63d2,
        Kind::Dashboard => 0x2f6fd0,
        Kind::Live => 0x67ab1c,
        Kind::Extra => 0x6c7686,
    })
}

/// A name, and what the brackets at its end said of it.
fn split_name(name: &str) -> (&str, Option<&str>) {
    match name.strip_suffix(')').and_then(|rest| rest.rsplit_once(" (")) {
        Some((base, tags)) if !base.is_empty() => (base, Some(tags)),
        _ => (name, None),
    }
}

/// "1:05", "1:02:03".
fn clock(seconds: u32) -> String {
    if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

/// "about 35 minutes", "about 2 hours 10 minutes".
fn roughly(seconds: u64) -> String {
    let minutes = seconds.div_ceil(60);
    let plural = |count: u64, thing: &str| super::counted(count as usize, thing);
    match (minutes / 60, minutes % 60) {
        (0, 0 | 1) => "about a minute".to_string(),
        (0, minutes) => format!("about {minutes} minutes"),
        (hours, 0) => format!("about {}", plural(hours, "hour")),
        (hours, minutes) => format!("about {} {}", plural(hours, "hour"), plural(minutes, "minute")),
    }
}

/// A small label on a rounded background, ending at `right`, and how far left
/// it reaches.
fn pill(canvas: &mut Canvas, right: f32, middle: f32, colour: Color, text: &str) -> f32 {
    let width = canvas.measure(Face::Label, text) + 20.0;
    let at = Rect::new(right - width, middle - 12.0, width, 24.0);
    canvas.round_rect(at, 12.0, colour);
    canvas.text_center(at.cx(), at.y + 1.0, Face::Label, Color::WHITE, text);
    at.x
}

/// A controller's button: its letter in the middle of a disc.
fn button_badge(canvas: &mut Canvas, cx: f32, cy: f32, radius: f32, letter: char, disc: Color, ink: Color) {
    canvas.circle(cx, cy, radius, disc);
    canvas.letter(cx, cy, Face::Label, ink, letter);
}

/// A rounded square in the kind's colour with its sign.
fn badge(canvas: &mut Canvas, at: Rect, kind: Kind) {
    let colour = tint(kind);
    canvas.round_gradient(at, at.w * 0.24, colour.mix(Color::WHITE, 0.18), colour.mix(Color::BLACK, 0.22));
    canvas.icon(icon_of(kind), at.cx(), at.cy(), at.w * 0.62, Color::WHITE);
}

/// A case standing for a title, which has no picture before it is here.
fn case(canvas: &mut Canvas, at: Rect, kind: Kind) {
    let colour = tint(kind);
    canvas.shadow(at.offset(0.0, at.h * 0.05), 8.0, at.h * 0.12, 0.55);
    canvas.round_gradient(at, 7.0, colour.mix(Color::BLACK, 0.45), colour.mix(Color::BLACK, 0.80));
    canvas.glow(at.cx(), at.y + at.h * 0.58, at.w * 1.1, at.h * 0.8, colour.alpha(0.40));
    let band = Rect::new(at.x, at.y, at.w, at.h * 0.14);
    canvas.smooth_corners(band, [7.0, 7.0, 0.0, 0.0], colour.mix(Color::WHITE, 0.20), colour.mix(Color::BLACK, 0.08));
    let words = match kind {
        Kind::Arcade => "ARCADE",
        Kind::Indie => "INDIE",
        Kind::App => "APP",
        Kind::AddOn => "ADD-ON",
        Kind::Update => "UPDATE",
        Kind::Disc | Kind::Image | Kind::Other => "XBOX 360",
        Kind::Homebrew => "HOMEBREW",
        Kind::Emulator => "EMULATOR",
        Kind::Dashboard => "DASH",
        Kind::Live => "LIVE",
        Kind::Extra => "OTHER",
    };
    canvas.text_center(band.cx(), band.cy() - 11.0, Face::Label, Color::WHITE, words);
    canvas.icon(icon_of(kind), at.cx(), at.y + at.h * 0.57, at.w * 0.52, Color::WHITE.alpha(0.92));
    canvas.gradient_h(Rect::new(at.x + 2.0, band.bottom(), at.w * 0.07, at.h - band.h - 4.0), Color::WHITE.alpha(0.16), Color::WHITE.alpha(0.0));
    canvas.round_frame(at, 7.0, 1.2, Color::WHITE.alpha(0.16));
}

/// The top and foot of what is filled with the theme's colour, under white
/// words.
fn filled(palette: Palette) -> [Color; 2] {
    [palette.base.mix(palette.dark, 0.10), palette.base.mix(palette.dark, 0.55)]
}

fn background(canvas: &mut Canvas, palette: Palette) {
    canvas.gradient_v(Rect::new(0.0, 0.0, WIDTH, HEIGHT), Color::rgb(0x141925), Color::rgb(0x090b10));
    canvas.glow(160.0, 0.0, 1100.0, 520.0, palette.base.alpha(0.22));
    canvas.glow(1180.0, 720.0, 900.0, 500.0, palette.dark.alpha(0.30));
}

/// The title of the screen, and on the right whose account and which drive.
fn header(canvas: &mut Canvas, model: &Model, palette: Palette) {
    let tile = Rect::new(LEFT, 36.0, 52.0, 52.0);
    canvas.round_gradient(tile, 14.0, palette.light.mix(palette.base, 0.45), palette.dark);
    let store = &model.store;
    let (icon, from) = match store.page {
        Page::Hub => (Icon::Network, "Games, add-ons and homebrew"),
        Page::Games => (Icon::Disc, "Internet Archive"),
        Page::Dlc => (Icon::Star, "Internet Archive"),
        Page::Homebrew => (Icon::Homebrew, "ConsoleMods.org"),
    };
    canvas.icon(icon, tile.cx(), tile.cy(), 32.0, Color::WHITE);
    canvas.text(LEFT + 68.0, 31.0, Face::Heading, INK, store.page.name());
    canvas.text(LEFT + 68.0, 66.0, Face::Small, DIM, from);

    // On the right, the account the Archive's want, or how the homebrew
    // store was left.
    let account = Rect::new(RIGHT - 232.0, 36.0, 232.0, 52.0);
    canvas.round_rect(account, 14.0, Color::WHITE.alpha(0.06));
    let (icon, lit, name, below) = if store.page == Page::Homebrew {
        let (name, below) = if store.checking() {
            ("Checking…".to_string(), "For what is new")
        } else if store.brew_trouble.is_some() {
            ("Not refreshed".to_string(), if store.brew.is_empty() { "Could not be reached" } else { "Showing the last list" })
        } else {
            (super::counted(store.brew.len(), "package"), "Up to date")
        };
        (Icon::Refresh, !store.checking() && store.brew_trouble.is_none(), name, below)
    } else {
        let signed = store.account.as_ref();
        (Icon::Person, signed.is_some(), signed.map_or_else(|| "Not signed in".to_string(), |a| a.name.clone()), if signed.is_some() { "Signed in" } else { "Start to sign in" })
    };
    let circle = if lit { palette.base } else { Color::rgb(RAISED) };
    canvas.circle(account.x + 28.0, account.cy(), 17.0, circle);
    canvas.icon(icon, account.x + 28.0, account.cy(), 21.0, Color::WHITE);
    let name = canvas.fit(Face::Label, &name, account.w - 66.0);
    canvas.text(account.x + 54.0, account.y + 5.0, Face::Label, INK, &name);
    canvas.text(account.x + 54.0, account.y + 27.0, Face::Small, DIM, below);

    let drive = Rect::new(account.x - 312.0, 36.0, 300.0, 52.0);
    canvas.round_rect(drive, 14.0, Color::WHITE.alpha(0.06));
    let volume = model.store_volume();
    let icon = if volume.is_some_and(|v| v.name.starts_with("USB")) { Icon::Usb } else { Icon::Hdd };
    canvas.icon(icon, drive.x + 28.0, drive.cy(), 26.0, INK);
    let (name, free) = match volume {
        Some(v) if v.total > 0 => (v.name.clone(), format!("{} free", size_text(v.free))),
        Some(v) => (v.name.clone(), String::new()),
        None => ("No drive".to_string(), String::new()),
    };
    canvas.text(drive.x + 54.0, drive.y + 7.0, Face::Label, INK, &name);
    canvas.text_right(drive.right() - 14.0, drive.y + 7.0, Face::Small, DIM, &free);
    if let Some(v) = volume.filter(|v| v.total > 0) {
        let used = 1.0 - v.free as f32 / v.total as f32;
        bar(canvas, Rect::new(drive.x + 54.0, drive.y + 35.0, drive.w - 68.0, 6.0), used, Color::WHITE.alpha(0.14), palette.base);
    }
}

/// The parts of the list, and what is searched for.
fn tabs(canvas: &mut Canvas, model: &Model, palette: Palette) {
    let store = &model.store;
    let mut x = LEFT;
    let tabs = store.tabs();
    // The store's many lists sit closer.
    let padding = if tabs.len() > 6 { 24.0 } else { 34.0 };
    for (i, tab) in tabs.iter().enumerate() {
        let name = tab.name();
        let width = canvas.measure(Face::Body, &name) + padding;
        let tab = Rect::new(x, 108.0, width, 40.0);
        if i == store.tab {
            let [top, foot] = filled(palette);
            canvas.round_gradient(tab, 20.0, top, foot);
            canvas.text_center(tab.cx(), tab.y + 5.0, Face::Body, Color::WHITE, &name);
        } else {
            canvas.text_center(tab.cx(), tab.y + 5.0, Face::Body, DIM, &name);
        }
        x += width + 4.0;
    }

    let from = (x + 12.0).clamp(RIGHT - 368.0, RIGHT - 220.0);
    let field = Rect::new(from, 108.0, RIGHT - from, 40.0);
    canvas.round_rect(field, 20.0, Color::WHITE.alpha(0.08));
    let at = field.x + 24.0;
    button_badge(canvas, at, field.cy(), 13.0, 'Y', Color::rgb(0xe0a40c), Color::WHITE);
    let count = match (store.shown.len(), store.list().len()) {
        (_, 0) => String::new(),
        // There is only room for the number beside many tabs.
        (shown, _) if field.w < 300.0 => shown.to_string(),
        (shown, _) => super::counted(shown, "title"),
    };
    let taken = canvas.measure(Face::Small, &count);
    canvas.text_right(field.right() - 18.0, field.y + 8.0, Face::Small, DIM, &count);
    let (words, ink) = if store.query.is_empty() { ("Search", DIM) } else { (store.query.as_str(), INK) };
    let words = canvas.fit(Face::Body, words, field.w - 80.0 - taken);
    canvas.text(field.x + 46.0, field.y + 5.0, Face::Body, ink, &words);
}

/// What the list says in place of titles.
fn nothing(store: &store::Store) -> Option<(&'static str, String)> {
    let brew = store.page == Page::Homebrew;
    match store.listed_as() {
        Listing::Idle | Listing::Loading if brew => Some(("Asking ConsoleMods…", "The homebrew lists are fetched afresh".to_string())),
        Listing::Idle | Listing::Loading => Some(("Opening the list…", "Seventeen thousand titles take a moment".to_string())),
        Listing::Failed if brew => Some(("The store could not be fetched", store.brew_trouble.clone().unwrap_or_else(|| "Go back and come in to try again".to_string()))),
        Listing::Failed => Some(("The list could not be opened", "Leave and come back to try again".to_string())),
        _ if store.shown.is_empty() && store.query.is_empty() => Some(("Nothing here", "This part of the list is empty".to_string())),
        _ if store.shown.is_empty() => Some(("No matches", format!("Nothing here is called \"{}\"", store.query))),
        _ => None,
    }
}

/// How the title stands: installed, on its way, or waiting.
fn state(store: &store::Store, title: &Title) -> Option<(Color, String)> {
    let active = store.active.as_ref().filter(|a| a.title.file == title.file);
    if let Some(active) = active {
        let text = match active.phase {
            Phase::Starting | Phase::Downloading => format!("{}%", (active.fraction() * 100.0) as u32),
            _ => doing(active).to_uppercase(),
        };
        Some((Color::rgb(0x2f6fd0), text))
    } else if store.is_queued(title) {
        Some((Color::rgb(0x6c737b), "WAITING".to_string()))
    } else if store.has_update(title) {
        Some((Color::rgb(0xc98511), "UPDATE".to_string()))
    } else {
        store.is_installed(title).then(|| (Color::rgb(GREEN), "INSTALLED".to_string()))
    }
}

fn list(canvas: &mut Canvas, model: &Model, palette: Palette) {
    let store = &model.store;
    for (place, &index) in store.shown.iter().enumerate().skip(store.first).take(store::ROWS) {
        let Some(title) = store.list().get(index) else { continue };
        let line = Rect::new(LEFT, LIST_TOP + (place - store.first) as f32 * ROW, LIST_WIDTH, ROW - 5.0);
        let chosen = place == store.at;
        let (ink, quiet) = if chosen {
            canvas.shadow(line.offset(0.0, 5.0), 12.0, 16.0, 0.45);
            let [top, foot] = filled(palette);
            canvas.round_gradient(line, 12.0, top, foot);
            canvas.round_frame(line, 12.0, 1.5, Color::WHITE.alpha(0.30));
            (Color::WHITE, Color::WHITE.alpha(0.80))
        } else {
            canvas.round_rect(line, 12.0, Color::WHITE.alpha(0.045));
            (INK, DIM)
        };
        badge(canvas, Rect::new(line.x + 10.0, line.y + 8.0, 41.0, 41.0), title.kind);
        let set = store.set_of(index);
        // Few of the store's say how big they are.
        let size = match set {
            Some(set) => size_text(set_size(store, set)),
            None if title.size > 0 => size_text(title.size),
            None => String::new(),
        };
        canvas.text_right(line.right() - 16.0, line.y + 17.0, Face::Small, quiet, &size);
        let mut edge = line.right() - 112.0;
        let stands = match set {
            Some(set) => set_state(store, set),
            None => state(store, title),
        };
        if let Some((colour, words)) = stands {
            edge = pill(canvas, edge, line.cy(), colour, &words) - 12.0;
        }
        let (name, tags) = match (set, &title.brew) {
            (Some(_), _) => (store.row_name(index), None),
            // Its brackets are part of its name, not tags.
            (None, Some(_)) => (title.name.as_ref(), None),
            (None, None) => split_name(&title.name),
        };
        let room = edge - (line.x + 64.0);
        let name = canvas.fit(Face::Body, name, room);
        canvas.text(line.x + 64.0, line.y + 4.0, Face::Body, ink, &name);
        let below = match (set, &title.brew) {
            (Some(set), _) => set_line(store, set),
            (None, Some(package)) => by_line(package),
            (None, None) => tags.map_or_else(|| title.kind.name().to_string(), |tags| format!("{}  ·  {tags}", title.kind.name())),
        };
        let below = canvas.fit(Face::Small, &below, room);
        canvas.text(line.x + 64.0, line.y + 31.0, Face::Small, quiet, &below);
    }
    if store.shown.len() > store::ROWS {
        let track = Rect::new(LEFT + LIST_WIDTH + 8.0, LIST_TOP, 5.0, store::ROWS as f32 * ROW - 5.0);
        canvas.round_rect(track, 2.5, Color::WHITE.alpha(0.08));
        let total = store.shown.len() as f32;
        let height = (track.h * store::ROWS as f32 / total).max(18.0);
        let down = store.first as f32 / (store.shown.len() - store::ROWS) as f32;
        canvas.round_rect(Rect::new(track.x, track.y + (track.h - height) * down, track.w, height), 2.5, palette.base);
    }
}

/// The release offered of a game from discs.
fn first_release(store: &store::Store, set: usize) -> Option<&discsets::Version> {
    store.sets.versions(store.sets.get(set)?).first()
}

/// The bytes that the discs offered of a game come to.
fn set_size(store: &store::Store, set: usize) -> u64 {
    let Some(version) = first_release(store, set) else { return 0 };
    store.sets.discs(version).iter().filter(|disc| disc.chosen()).filter_map(|disc| store.titles.get(disc.title as usize)).map(|title| title.size).sum()
}

/// What the list says under a game from discs.
fn set_line(store: &store::Store, set: usize) -> String {
    let (versions, discs) = store.shape(set);
    let mut parts = vec![if discs > 1 { format!("{discs} discs") } else { "Disc".to_string() }];
    match first_release(store, set) {
        Some(_) if versions > 1 => parts.push(super::counted(versions, "release")),
        Some(version) => {
            let named = discsets::read(&store.titles[version.title as usize].file);
            parts.push(pick::version_name(version.edition, &named));
        }
        None => {}
    }
    parts.join("  ·  ")
}

/// How a game from discs stands.
fn set_state(store: &store::Store, set: usize) -> Option<(Color, String)> {
    if store.set_queued(set) {
        let active = store.active.as_ref().filter(|active| store.titles.iter().position(|t| t.file == active.title.file).and_then(|at| store.sets.of(at)).is_some_and(|(of, _)| of == set));
        return match active {
            Some(active) => state(store, &active.title),
            None => Some((Color::rgb(0x6c737b), "WAITING".to_string())),
        };
    }
    let (here, wanted) = store.had(set)?;
    Some((Color::rgb(GREEN), if here >= wanted { "INSTALLED".to_string() } else { format!("{here} OF {wanted} DISCS") }))
}

/// A line of figures: what it is on the left, how much on the right.
fn figure(canvas: &mut Canvas, x: f32, right: f32, y: f32, label: &str, value: &str) {
    canvas.text(x, y, Face::Small, DIM, label);
    canvas.text_right(right, y, Face::Label, INK, value);
}

/// What a title comes to once installed, as words.
fn installed_size(title: &Title, extract: bool) -> String {
    let size = size_text(title.space(extract).installed);
    if title.kind == Kind::Image { format!("up to {size}") } else { format!("about {size}") }
}

/// Beside the list: more of the title chosen.
fn details(canvas: &mut Canvas, model: &Model, palette: Palette) {
    let store = &model.store;
    let Some(title) = store.chosen() else { return };
    let panel = Rect::new(848.0, LIST_TOP, RIGHT - 848.0, store::ROWS as f32 * ROW - 5.0);
    canvas.round_rect(panel, 16.0, Color::rgb(PANEL).alpha(0.92));
    canvas.round_frame(panel, 16.0, 1.2, Color::WHITE.alpha(0.08));
    let button = Rect::new(panel.x + 20.0, panel.bottom() - 44.0, panel.w - 40.0, 34.0);
    if let Some(package) = &title.brew {
        about_package(canvas, panel, title, package);
        act(canvas, store, title, button, palette);
        return;
    }
    case(canvas, Rect::centered(panel.cx(), panel.y + 108.0, 128.0, 180.0), title.kind);
    if let Some(&index) = store.shown.get(store.at)
        && let Some(set) = store.set_of(index)
    {
        about_set(canvas, store, panel, set, store.row_name(index), button, palette);
        return;
    }

    let (name, tags) = split_name(&title.name);
    let lines = wrap(canvas, Face::Body, name, panel.w - 36.0, 2);
    let mut y = panel.y + 210.0;
    for line in &lines {
        canvas.text_center(panel.cx(), y, Face::Body, INK, line);
        y += 28.0;
    }
    let below = canvas.fit(Face::Small, tags.unwrap_or_else(|| title.kind.name()), panel.w - 36.0);
    canvas.text_center(panel.cx(), y + 1.0, Face::Small, DIM, &below);

    let (x, right) = (panel.x + 20.0, panel.right() - 20.0);
    canvas.rect(Rect::new(x, panel.y + 298.0, right - x, 1.0), Color::WHITE.alpha(0.10));
    figure(canvas, x, right, panel.y + 307.0, "Download", &size_text(title.size));
    figure(canvas, x, right, panel.y + 332.0, "On the drive", &installed_size(title, false));
    figure(canvas, x, right, panel.y + 357.0, "Free needed", &size_text(title.space(false).peak));

    act(canvas, store, title, button, palette);
}

/// The details panel's words for a game from discs.
fn about_set(canvas: &mut Canvas, store: &store::Store, panel: Rect, set: usize, name: &str, button: Rect, palette: Palette) {
    let mut y = panel.y + 210.0;
    for line in wrap(canvas, Face::Body, name, panel.w - 36.0, 2) {
        canvas.text_center(panel.cx(), y, Face::Body, INK, &line);
        y += 28.0;
    }
    let below = canvas.fit(Face::Small, &set_line(store, set), panel.w - 36.0);
    canvas.text_center(panel.cx(), y + 1.0, Face::Small, DIM, &below);

    let (x, right) = (panel.x + 20.0, panel.right() - 20.0);
    canvas.rect(Rect::new(x, panel.y + 298.0, right - x, 1.0), Color::WHITE.alpha(0.10));
    let Some(version) = first_release(store, set) else { return };
    let named = discsets::read(&store.titles[version.title as usize].file);
    let speaks = canvas.fit(Face::Small, &pick::languages(&named), right - x);
    canvas.text_center(panel.cx(), panel.y + 304.0, Face::Small, DIM, &speaks);
    figure(canvas, x, right, panel.y + 330.0, "Download", &size_text(set_size(store, set)));
    let discs = store.sets.discs(version);
    let count = discs.iter().filter(|disc| disc.chosen()).count();
    figure(canvas, x, right, panel.y + 354.0, "Discs", &count.to_string());

    let [top, foot] = filled(palette);
    canvas.round_gradient(button, 17.0, top, foot);
    let words = if store.had(set).is_some() { "Get more" } else { "Get it" };
    let wide = canvas.measure(Face::Label, words);
    let left = button.cx() - (wide + 32.0) / 2.0;
    button_badge(canvas, left + 11.0, button.cy(), 12.0, 'A', Color::WHITE, Color::rgb(GREEN));
    canvas.text(left + 32.0, button.y + 6.0, Face::Label, Color::WHITE, words);
}

/// What the store's lists say of who made a package and which it is.
fn by_line(package: &Package) -> String {
    let version = match package.version.as_str() {
        "" => None,
        // Some are dates or names, which "v" would sit oddly before.
        version if version.starts_with(|c: char| c.is_ascii_digit()) => Some(format!("v{version}")),
        version => Some(version.to_string()),
    };
    let author = Some(package.author.clone()).filter(|author| !author.is_empty());
    version.into_iter().chain(author).collect::<Vec<_>>().join("  ·  ")
}

/// Where a package goes, as the console writes a folder.
fn where_to(package: &Package) -> String {
    let folder = package.parts.first().map(|(_, folder)| folder.components().map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("\\"));
    folder.filter(|folder| !folder.is_empty()).unwrap_or_else(|| "the top of the drive".to_string())
}

/// The details panel's words for a package.
fn about_package(canvas: &mut Canvas, panel: Rect, title: &Title, package: &Package) {
    badge(canvas, Rect::centered(panel.cx(), panel.y + 58.0, 76.0, 76.0), title.kind);
    let room = panel.w - 36.0;
    let mut y = panel.y + 108.0;
    for line in wrap(canvas, Face::Body, &title.name, room, 2) {
        canvas.text_center(panel.cx(), y, Face::Body, INK, &line);
        y += 28.0;
    }
    let by = canvas.fit(Face::Small, &by_line(package), room);
    canvas.text_center(panel.cx(), y + 1.0, Face::Small, DIM, &by);
    y += 34.0;
    let (x, right) = (panel.x + 20.0, panel.right() - 20.0);
    canvas.rect(Rect::new(x, y, right - x, 1.0), Color::WHITE.alpha(0.10));
    y += 10.0;
    // As much of what it is as there is room for.
    let lines = ((panel.bottom() - 82.0 - y) / 22.0).max(0.0) as usize;
    if lines > 0 {
        for line in wrap(canvas, Face::Small, &package.about, right - x, lines) {
            canvas.text(x, y, Face::Small, INK.alpha(0.86), &line);
            y += 22.0;
        }
    }
    let to = canvas.fit(Face::Small, &format!("To {}", where_to(package)), right - x);
    canvas.text_center(panel.cx(), panel.bottom() - 72.0, Face::Small, DIM, &to);
}

/// The panel's button, or how the title stands in place of it.
fn act(canvas: &mut Canvas, store: &store::Store, title: &Title, button: Rect, palette: Palette) {
    // What the store holds may be had again, to update or mend it.
    let again = title.brew.is_some() && !store.is_queued(title);
    let words = match () {
        () if store.has_update(title) && again => "Update",
        () if store.is_installed(title) && again => "Install again",
        () if title.brew.is_some() => "Install",
        () => "Download",
    };
    match state(store, title).filter(|_| !again) {
        Some((colour, words)) => {
            canvas.round_rect(button, 17.0, colour.alpha(0.30));
            canvas.text_center(button.cx(), button.y + 6.0, Face::Label, INK, &words);
        }
        None => {
            let [top, foot] = filled(palette);
            canvas.round_gradient(button, 17.0, top, foot);
            let wide = canvas.measure(Face::Label, words);
            let left = button.cx() - (wide + 32.0) / 2.0;
            button_badge(canvas, left + 11.0, button.cy(), 12.0, 'A', Color::WHITE, Color::rgb(GREEN));
            canvas.text(left + 32.0, button.y + 6.0, Face::Label, Color::WHITE, words);
        }
    }
}

/// What the line about a download says: how much, how fast, how long.
fn progress_line(active: &Active, waiting: usize) -> String {
    let mut parts = vec![format!("{} of {}", size_text(active.done), size_text(active.total))];
    if active.phase == Phase::Downloading && active.speed > 1.0 {
        parts.push(format!("{}/s", size_text(active.speed as u64)));
    }
    if let Some(left) = active.left() {
        parts.push(format!("{} left", clock(left)));
    }
    if waiting > 0 {
        parts.push(format!("{waiting} waiting"));
    }
    parts.push(format!("to {}", active.drive));
    parts.join("  ·  ")
}

fn doing(active: &Active) -> &'static str {
    match active.phase {
        Phase::Starting => "Starting",
        Phase::Downloading => "Downloading",
        Phase::Unpacking => "Unpacking",
        Phase::Converting => "Converting",
        Phase::Extracting => "Extracting",
    }
}

/// Under the list: the download under way, or what went wrong with the last.
fn dock(canvas: &mut Canvas, model: &Model, palette: Palette) {
    let store = &model.store;
    let area = Rect::new(LEFT, 600.0, RIGHT - LEFT, 54.0);
    if let Some(active) = &store.active {
        canvas.round_rect(area, 14.0, Color::rgb(RAISED).alpha(0.95));
        badge(canvas, Rect::new(area.x + 9.0, area.y + 8.0, 38.0, 38.0), active.title.kind);
        let percent = format!("{}%", (active.fraction() * 100.0) as u32);
        let percent_at = area.right() - 18.0;
        canvas.text_right(percent_at, area.y + 6.0, Face::Heading, INK, &percent);
        let line = progress_line(active, store.waiting());
        let line_at = percent_at - 90.0;
        canvas.text_right(line_at, area.y + 11.0, Face::Small, DIM, &line);
        let room = line_at - canvas.measure(Face::Small, &line) - 24.0 - (area.x + 60.0);
        let name = canvas.fit(Face::Body, &format!("{} {}", doing(active), active.name()), room);
        canvas.text(area.x + 60.0, area.y + 7.0, Face::Body, INK, &name);
        let track = Rect::new(area.x + 60.0, area.y + 40.0, area.w - 78.0, 6.0);
        bar(canvas, track, active.fraction(), Color::WHITE.alpha(0.14), palette.base);
        return;
    }
    if let Some((name, why)) = &store.trouble {
        canvas.round_rect(area, 14.0, Color::rgb(RED).alpha(0.16));
        canvas.icon(Icon::Info, area.x + 28.0, area.cy(), 26.0, Color::rgb(RED));
        let name = canvas.fit(Face::Body, &format!("{name} was not installed"), area.w - 80.0);
        canvas.text(area.x + 56.0, area.y + 3.0, Face::Body, INK, &name);
        let why = canvas.fit(Face::Small, why, area.w - 80.0);
        canvas.text(area.x + 56.0, area.y + 30.0, Face::Small, DIM, &why);
    }
}

/// The button that says yes or no in what is asked before a download.
fn choice(canvas: &mut Canvas, at: Rect, key: (char, u32), words: &str, fill: [Color; 2]) {
    canvas.round_gradient(at, at.h / 2.0, fill[0], fill[1]);
    let wide = canvas.measure(Face::Body, words);
    let left = at.cx() - (wide + 36.0) / 2.0;
    button_badge(canvas, left + 13.0, at.cy(), 13.0, key.0, Color::WHITE, Color::rgb(key.1));
    canvas.text(left + 36.0, at.cy() - 15.0, Face::Body, Color::WHITE, words);
}

/// The drive as a bar: what is on it, what this download adds, what is left.
fn drive_bar(canvas: &mut Canvas, at: Rect, room: &Room, palette: Palette) {
    let used = room.total.saturating_sub(room.free);
    let extra = room.needed().saturating_sub(room.space.installed);
    let installed = room.needed().min(room.space.installed);
    let ahead = room.reserved;
    let mut parts = vec![(used, Color::rgb(0x6b7385), "In use")];
    if ahead > 0 {
        parts.push((ahead, Color::rgb(0x454c5c), "Queued"));
    }
    let short = room.short() > 0;
    let mine = if short { Color::rgb(RED) } else { palette.light.mix(palette.base, 0.5) };
    parts.push((installed, mine, "This download"));
    parts.push((extra, mine.alpha(0.40), "While installing"));
    let left = room.total.saturating_sub(used + ahead + room.needed());
    canvas.round_rect(at, at.h / 2.0, Color::WHITE.alpha(0.10));
    let scale = at.w / room.total.max(1) as f32;
    let mut x = at.x;
    let shown: Vec<f32> = parts.iter().map(|&(bytes, ..)| bytes as f32 * scale).collect();
    let full: f32 = shown.iter().sum();
    for (i, (&width, &(bytes, colour, _))) in shown.iter().zip(&parts).enumerate() {
        let width = width.min(at.right() - x);
        if bytes == 0 || width < 0.5 {
            continue;
        }
        let first = if i == 0 { at.h / 2.0 } else { 0.0 };
        let last = if x + width >= at.right() - 1.0 || (i + 1 == shown.len() && full >= at.w - 1.0) { at.h / 2.0 } else { 0.0 };
        canvas.smooth_corners(Rect::new(x, at.y, width, at.h), [first, last, last, first], colour, colour);
        x += width;
    }
    // What each colour is, and how much of it.
    let mut x = at.x;
    let y = at.bottom() + 10.0;
    let mut key = |canvas: &mut Canvas, colour: Color, words: String| {
        canvas.circle(x + 5.0, y + 12.0, 5.0, colour);
        x += 15.0;
        x += canvas.text(x, y, Face::Small, DIM, &words) + 18.0;
    };
    for (bytes, colour, words) in parts {
        if bytes > 0 {
            key(canvas, colour, format!("{words} {}", size_text(bytes)));
        }
    }
    key(canvas, Color::WHITE.alpha(0.25), format!("Left {}", size_text(left)));
}

/// The drive picked, what is free on it, and which button picks another.
fn drive_line(canvas: &mut Canvas, model: &Model, x: f32, right: f32, y: f32, missing: &str) {
    let Some(volume) = model.store_volume() else {
        canvas.text(x, y, Face::Body, Color::rgb(RED), missing);
        return;
    };
    canvas.icon(if volume.name.starts_with("USB") { Icon::Usb } else { Icon::Hdd }, x + 11.0, y + 14.0, 22.0, INK);
    canvas.text(x + 30.0, y, Face::Body, INK, &volume.name);
    if volume.total > 0 {
        let after = canvas.measure(Face::Body, &volume.name);
        canvas.text(x + 42.0 + after, y + 4.0, Face::Small, DIM, &format!("{} free of {}", size_text(volume.free), size_text(volume.total)));
    }
    if model.store_drives().len() > 1 {
        let wide = canvas.measure(Face::Small, "Change drive");
        button_badge(canvas, right - wide - 20.0, y + 14.0, 12.0, 'X', Color::rgb(0x1464c8), Color::WHITE);
        canvas.text_right(right, y + 3.0, Face::Small, DIM, "Change drive");
    }
}

/// The card everything asked is asked on.
fn sheet(canvas: &mut Canvas, height: f32, kind: Kind) -> Rect {
    canvas.rect(Rect::new(0.0, 0.0, WIDTH, HEIGHT), Color::rgb(0x05060a).alpha(0.74));
    let card = Rect::centered(WIDTH / 2.0, HEIGHT / 2.0, 800.0, height);
    canvas.shadow(card.offset(0.0, 16.0), 24.0, 48.0, 0.65);
    canvas.round_gradient(card, 24.0, Color::rgb(0x1d2330), Color::rgb(0x12151d));
    canvas.round_frame(card, 24.0, 1.5, Color::WHITE.alpha(0.12));
    canvas.glow(card.x + 120.0, card.y + 40.0, 420.0, 260.0, tint(kind).alpha(0.20));
    card
}

/// Yes and no, at the foot of a card.
fn answers(canvas: &mut Canvas, card: Rect, words: &str, fill: [Color; 2]) {
    let (x, right) = (card.x + 36.0, card.right() - 36.0);
    let width = (right - x - 14.0) / 2.0;
    let at = |i: f32| Rect::new(x + i * (width + 14.0), card.bottom() - 78.0, width, 50.0);
    choice(canvas, at(0.0), ('A', GREEN), words, fill);
    choice(canvas, at(1.0), ('B', 0xc8321e), "Cancel", [Color::WHITE.alpha(0.12), Color::WHITE.alpha(0.08)]);
}

const UNAVAILABLE: [Color; 2] = [Color::rgb(0x3a404c), Color::rgb(0x30353f)];

/// Asks before installing from the store: what it is, and where it goes.
fn package_offer(canvas: &mut Canvas, model: &Model, offer: &store::Offer, package: &Package, palette: Palette) {
    let store = &model.store;
    let title = &offer.title;
    let card = sheet(canvas, 520.0, title.kind);
    let (x, right) = (card.x + 36.0, card.right() - 36.0);

    badge(canvas, Rect::new(x, card.y + 34.0, 96.0, 96.0), title.kind);
    let words = x + 124.0;
    let mut y = card.y + 34.0;
    canvas.text(words, y, Face::Label, tint(title.kind).mix(Color::WHITE, 0.35), &package.category.to_uppercase());
    y += 28.0;
    for line in wrap(canvas, Face::Heading, &title.name, right - words, 2) {
        canvas.text(words, y, Face::Heading, INK, &line);
        y += 36.0;
    }
    let by = canvas.fit(Face::Small, &by_line(package), right - words);
    canvas.text(words, y + 2.0, Face::Small, DIM, &by);

    let about = Rect::new(x, card.y + 176.0, right - x, 140.0);
    canvas.round_rect(about, 14.0, Color::WHITE.alpha(0.05));
    for (i, line) in wrap(canvas, Face::Small, &package.about, about.w - 36.0, 5).iter().enumerate() {
        canvas.text(about.x + 18.0, about.y + 14.0 + i as f32 * 23.0, Face::Small, INK.alpha(0.9), line);
    }

    let mut y = about.bottom() + 20.0;
    drive_line(canvas, model, x, right, y, "It only works from a USB drive: plug one in");
    y += 36.0;
    let to = format!("Installs to {}", where_to(package));
    let to = canvas.fit(Face::Small, &to, right - x);
    canvas.text(x, y, Face::Small, DIM, &to);
    y += 38.0;

    let volume = model.store_volume();
    let room = volume.and_then(|volume| store.room(volume));
    let installed = store.version_installed(title);
    let (colour, note) = match room {
        None => (DIM, String::new()),
        Some(room) if !room.allows() => (Color::rgb(RED), format!("Not enough room: {} more must be free", size_text(room.short()))),
        _ if store.active.is_some() => (DIM, format!("Waits its turn behind {}", super::counted(1 + store.waiting(), "download"))),
        _ if store.has_update(title) => (Color::rgb(AMBER), format!("Updates {} to {}; your other files there are kept", installed.unwrap_or_default(), package.version)),
        _ if offer.there => (Color::rgb(AMBER), "That folder is there already: files of the same name are replaced".to_string()),
        _ => (DIM, "Downloaded from consolemods.org and unpacked for you".to_string()),
    };
    let note = canvas.fit(Face::Small, &note, right - x);
    canvas.text_center(card.cx(), y, Face::Small, colour, &note);

    let words = if store.active.is_some() {
        "Add to the list"
    } else if store.has_update(title) {
        "Update"
    } else {
        "Install"
    };
    let fill = if room.is_some_and(|room| room.allows()) { filled(palette) } else { UNAVAILABLE };
    answers(canvas, card, words, fill);
}

/// Asks before a download: what it takes, where it goes, and how.
fn offer(canvas: &mut Canvas, model: &Model, palette: Palette) {
    let store = &model.store;
    let Some(offer) = &store.offer else { return };
    let title = &offer.title;
    if let Some(package) = &title.brew {
        package_offer(canvas, model, offer, package, palette);
        return;
    }
    let card = sheet(canvas, 528.0, title.kind);
    let (x, right) = (card.x + 36.0, card.right() - 36.0);

    case(canvas, Rect::new(x, card.y + 30.0, 96.0, 135.0), title.kind);
    let (name, tags) = split_name(&title.name);
    let words = x + 124.0;
    let lines = wrap(canvas, Face::Heading, name, right - words, 2);
    let mut y = card.y + 34.0;
    canvas.text(words, y, Face::Label, tint(title.kind).mix(Color::WHITE, 0.35), &title.kind.name().to_uppercase());
    y += 28.0;
    for line in &lines {
        canvas.text(words, y, Face::Heading, INK, line);
        y += 36.0;
    }
    if let Some(tags) = tags {
        let tags = canvas.fit(Face::Small, tags, right - words);
        canvas.text(words, y + 2.0, Face::Small, DIM, &tags);
    }

    let mut y = card.y + 186.0;

    let volume = model.store_volume();
    let room = volume.and_then(|volume| store.room(volume));
    let needed = title.space(false).peak;
    let tiles = [("DOWNLOAD", size_text(title.size)), ("STAYS ON THE DRIVE", installed_size(title, false)), ("FREE NEEDED TO INSTALL", size_text(needed))];
    let width = (right - x - 24.0) / 3.0;
    for (i, (label, value)) in tiles.iter().enumerate() {
        let at = Rect::new(x + i as f32 * (width + 12.0), y, width, 78.0);
        canvas.round_rect(at, 14.0, Color::WHITE.alpha(0.06));
        canvas.text(at.x + 16.0, at.y + 10.0, Face::Label, DIM, label);
        canvas.text(at.x + 16.0, at.y + 34.0, Face::Heading, INK, value);
    }
    y += 100.0;

    drive_line(canvas, model, x, right, y, "There is no drive to put it on");
    y += 40.0;
    if let Some(room) = room.filter(|room| room.total > 0) {
        drive_bar(canvas, Rect::new(x, y, right - x, 16.0), &room, palette);
    }
    y += 62.0;

    // What there is to know before saying yes.
    let (colour, note) = match room {
        // Said already, above.
        None => (DIM, String::new()),
        Some(room) if !room.allows() => (Color::rgb(RED), format!("Not enough room: {} more must be free", size_text(room.short()))),
        Some(room) if room.short() > 0 => (Color::rgb(AMBER), "Room is tight, but what was downloaded before is still here".to_string()),
        Some(room) if room.have > 0 => (Color::rgb(GOOD), format!("Carries on from before: {} is here already", size_text(room.have.min(title.size)))),
        _ if store.active.is_some() => (DIM, format!("Waits its turn behind {}", super::counted(1 + store.waiting(), "download"))),
        _ => match store.pace() {
            Some(pace) => (DIM, format!("Downloading takes {} at {}/s, as the last one went", roughly((title.size as f32 / pace) as u64), size_text(pace as u64))),
            None => (DIM, "You can leave this screen while it downloads".to_string()),
        },
    };
    let note = canvas.fit(Face::Small, &note, right - x);
    canvas.text_center(card.cx(), y, Face::Small, colour, &note);

    let signed = store.account.is_some();
    let words = if !signed { "Sign in to download" } else if store.active.is_some() { "Add to the list" } else { "Download" };
    let fill = if room.is_some_and(|room| !signed || room.allows()) { filled(palette) } else { UNAVAILABLE };
    answers(canvas, card, words, fill);
}

/// Discs in view at once in the game dialog, and releases in its list.
const DISCS: usize = 4;
const RELEASES: usize = 7;

/// A line of the game dialog that the cursor can be on.
fn panel_line(canvas: &mut Canvas, at: Rect, chosen: bool, palette: Palette) {
    canvas.round_rect(at, 12.0, if chosen { palette.base.alpha(0.30) } else { Color::WHITE.alpha(0.05) });
    if chosen {
        canvas.round_frame(at, 12.0, 2.5, palette.light.mix(palette.base, 0.4));
    }
}

/// A straight stroke from `a` to `b`.
fn stroke(canvas: &mut Canvas, a: [f32; 2], b: [f32; 2], width: f32, colour: Color) {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let by = width / 2.0 / (dx * dx + dy * dy).sqrt().max(0.001);
    let (ox, oy) = (-dy * by, dx * by);
    canvas.quad([[a[0] + ox, a[1] + oy], [b[0] + ox, b[1] + oy], [b[0] - ox, b[1] - oy], [a[0] - ox, a[1] - oy]], [colour; 4]);
}

/// A small arrowhead pointing left or right, its middle at `x`, `y`.
fn arrowhead(canvas: &mut Canvas, x: f32, y: f32, right: bool, colour: Color) {
    let tip = if right { x + 4.0 } else { x - 4.0 };
    let back = if right { x - 4.0 } else { x + 4.0 };
    stroke(canvas, [back, y - 6.0], [tip, y + 0.5], 2.4, colour);
    stroke(canvas, [tip, y - 0.5], [back, y + 6.0], 2.4, colour);
}

/// A value that left and right change, between two arrows.
fn chooser(canvas: &mut Canvas, at: Rect, chosen: bool, label: &str, value: &str, note: &str) {
    canvas.text(at.x + 18.0, at.y + 11.0, Face::Label, if chosen { INK } else { DIM }, label);
    let from = at.x + 140.0;
    let arrow = if chosen { INK } else { DIM.alpha(0.5) };
    arrowhead(canvas, from - 16.0, at.cy(), false, arrow);
    let noted = canvas.measure(Face::Small, note);
    let value = canvas.fit(Face::Body, value, at.right() - 46.0 - noted - from);
    let after = canvas.text(from, at.y + 7.0, Face::Body, INK, &value);
    arrowhead(canvas, from + after + 16.0, at.cy(), true, arrow);
    canvas.text_right(at.right() - 18.0, at.y + 11.0, Face::Small, DIM, note);
}

/// The releases of a game, to choose from.
fn release_list(canvas: &mut Canvas, model: &Model, picking: &Pick, at: usize, palette: Palette) {
    let store = &model.store;
    let Some(set) = store.sets.get(picking.set) else { return };
    let versions = store.sets.versions(set);
    let shown = versions.len().min(RELEASES);
    let first = at.saturating_sub(RELEASES - 1).min(versions.len() - shown);
    let card = sheet(canvas, 150.0 + shown as f32 * 66.0, Kind::Image);
    let (x, right) = (card.x + 36.0, card.right() - 36.0);
    let name = canvas.fit(Face::Heading, &set.name, right - x - 90.0);
    canvas.text(x, card.y + 28.0, Face::Heading, INK, &name);
    canvas.text_right(right, card.y + 34.0, Face::Small, DIM, &format!("{} of {}", at + 1, versions.len()));
    let mut y = card.y + 84.0;
    for (i, version) in versions.iter().enumerate().skip(first).take(shown) {
        let line = Rect::new(x, y, right - x, 60.0);
        panel_line(canvas, line, i == at, palette);
        let named = discsets::read(&store.titles[version.title as usize].file);
        let discs: Vec<_> = store.sets.discs(version).iter().filter(|disc| disc.chosen()).collect();
        let size: u64 = discs.iter().filter_map(|disc| store.titles.get(disc.title as usize)).map(|title| title.size).sum();
        let here = discs.iter().any(|disc| store.titles.get(disc.title as usize).is_some_and(|title| store.is_installed(title)));
        let summary = format!("{}  ·  {}", super::counted(discs.len(), "disc"), size_text(size));
        canvas.text_right(line.right() - 18.0, line.y + 19.0, Face::Small, DIM, &summary);
        let mut edge = line.right() - 34.0 - canvas.measure(Face::Small, &summary);
        if here {
            edge = pill(canvas, edge, line.cy(), Color::rgb(GREEN), "INSTALLED") - 12.0;
        }
        let title = canvas.fit(Face::Body, &pick::version_name(version.edition, &named), edge - line.x - 18.0);
        canvas.text(line.x + 18.0, line.y + 4.0, Face::Body, INK, &title);
        let speaks = canvas.fit(Face::Small, &pick::languages(&named), edge - line.x - 18.0);
        canvas.text(line.x + 18.0, line.y + 33.0, Face::Small, DIM, &speaks);
        y += 66.0;
    }
    canvas.text_center(card.cx(), y + 14.0, Face::Small, DIM, "A to choose  ·  B to go back");
}

/// Asks what of a game from discs to get.
fn game_sheet(canvas: &mut Canvas, model: &Model, picking: &Pick, palette: Palette) {
    let store = &model.store;
    if let Some(at) = picking.choosing {
        release_list(canvas, model, picking, at, palette);
        return;
    }
    let Some(set) = store.sets.get(picking.set) else { return };
    let Some(version) = store.sets.versions(set).get(picking.version) else { return };
    let named = discsets::read(&store.titles[version.title as usize].file);
    let several = picking.versions > 1;
    let listed = if picking.items.len() > 1 { picking.items.len().min(DISCS) } else { 0 };
    let height = 410.0 + if several { 52.0 } else { 0.0 } + if listed > 0 { listed as f32 * 46.0 + 6.0 } else { 0.0 };
    let card = sheet(canvas, height, Kind::Image);
    let (x, right) = (card.x + 36.0, card.right() - 36.0);
    let cursor = picking.line();

    // The game.
    badge(canvas, Rect::new(x, card.y + 30.0, 68.0, 68.0), Kind::Image);
    let words = x + 84.0;
    let name = canvas.fit(Face::Heading, &set.name, right - words);
    canvas.text(words, card.y + 30.0, Face::Heading, INK, &name);
    let under = if several { super::counted(picking.versions, "release") } else { pick::version_name(version.edition, &named) };
    let speaks = pick::languages(&named);
    let under = if several || speaks.is_empty() { under } else { format!("{under}  ·  {speaks}") };
    let under = canvas.fit(Face::Small, &under, right - words);
    canvas.text(words, card.y + 74.0, Face::Small, DIM, &under);

    let mut y = card.y + 126.0;
    if several {
        let at = Rect::new(x, y, right - x, 44.0);
        panel_line(canvas, at, cursor == Line::Version, palette);
        let value = pick::version_name(version.edition, &named);
        chooser(canvas, at, cursor == Line::Version, "Release", &value, &speaks);
        y += 52.0;
    }

    // Its discs.
    if listed > 0 {
        let at = match cursor {
            Line::Disc(disc) => disc,
            Line::Version => 0,
            Line::Format | Line::Download => picking.items.len() - 1,
        };
        let first = at.saturating_sub(DISCS - 1);
        for (i, item) in picking.items.iter().enumerate().skip(first).take(listed) {
            let Some(title) = store.titles.get(item.disc.title as usize) else { continue };
            let line = Rect::new(x, y, right - x, 42.0);
            let on = cursor == Line::Disc(i);
            panel_line(canvas, line, on, palette);
            let tick = Rect::new(line.x + 14.0, line.y + 9.0, 24.0, 24.0);
            let taken = matches!(item.state, State::Chosen | State::Installed);
            if taken {
                let fill = if item.state == State::Installed || item.disc.needed { Color::rgb(0x55606f) } else { Color::rgb(GREEN) };
                canvas.round_rect(tick, 7.0, fill);
                stroke(canvas, [tick.x + 5.5, tick.y + 12.0], [tick.x + 10.5, tick.y + 17.0], 3.2, Color::WHITE);
                stroke(canvas, [tick.x + 9.5, tick.y + 17.0], [tick.x + 18.5, tick.y + 7.5], 3.2, Color::WHITE);
            } else {
                canvas.round_frame(tick, 7.0, 2.0, Color::WHITE.alpha(0.35));
            }
            canvas.text_right(line.right() - 16.0, line.y + 10.0, Face::Small, DIM, &size_text(title.size));
            let edge = line.right() - 108.0;
            let note = match item.state {
                State::Installed => "Installed",
                State::Queued => "On its way",
                _ => pick::disc_note(&item.disc),
            };
            let note_width = canvas.measure(Face::Small, note);
            let note_colour = if item.state == State::Installed { Color::rgb(GOOD) } else { DIM };
            canvas.text_right(edge, line.y + 10.0, Face::Small, note_colour, note);
            let mut what = pick::disc_name(&item.disc, &discsets::read(&title.file));
            // Beside an install disc, the other is the one played from.
            let played = item.disc.role == discsets::Role::Game && picking.items.iter().any(|other| other.disc.role == discsets::Role::Install);
            if played && item.disc.number > 0 {
                what = format!("Disc {}  ·  Play disc", item.disc.number);
            }
            let what = canvas.fit(Face::Body, &what, edge - note_width - 16.0 - (line.x + 52.0));
            canvas.text(line.x + 52.0, line.y + 6.0, Face::Body, if taken { INK } else { DIM }, &what);
            y += 46.0;
        }
        if picking.items.len() > DISCS {
            let more = picking.items.len() - DISCS;
            canvas.text_right(right, card.y + 30.0, Face::Small, DIM, &format!("{more} more below"));
        }
        y += 6.0;
    }

    let at = Rect::new(x, y, right - x, 44.0);
    panel_line(canvas, at, cursor == Line::Format, palette);
    let (value, note) = if picking.extract { ("Folder", "The disc's own files, for mods") } else { ("Games on Demand", "Starts like a bought game") };
    chooser(canvas, at, cursor == Line::Format, "Install as", value, note);
    y += 58.0;

    // Where to, and whether it fits.
    drive_line(canvas, model, x, right, y, "There is no drive to put it on");
    y += 36.0;
    let room = model.store_volume().and_then(|volume| store.room(volume));
    if let Some(room) = room.filter(|room| room.total > 0) {
        drive_bar(canvas, Rect::new(x, y, right - x, 14.0), &room, palette);
    }
    y += 52.0;
    let count = picking.chosen().count();
    let download: u64 = picking.chosen().filter_map(|item| store.titles.get(item.disc.title as usize)).map(|title| title.size).sum();
    let (colour, note) = match room {
        _ if count == 0 => (DIM, String::new()),
        Some(room) if !room.allows() => (Color::rgb(RED), format!("Not enough room: {} more must be free", size_text(room.short()))),
        Some(room) if room.have > 0 => (Color::rgb(GOOD), format!("Carries on from before: {} is here already", size_text(room.have.min(download)))),
        _ => match store.pace() {
            Some(pace) => (DIM, format!("{} to download, {} at {}/s", size_text(download), roughly((download as f32 / pace) as u64), size_text(pace as u64))),
            None => (DIM, format!("{} to download: it can be stopped and carried on", size_text(download))),
        },
    };
    let note = canvas.fit(Face::Small, &note, right - x);
    canvas.text_center(card.cx(), y, Face::Small, colour, &note);

    let button = Rect::new(x, card.bottom() - 74.0, right - x, 50.0);
    let words = match picking.nothing() {
        Some(why) => why.to_string(),
        None if store.account.is_none() => "Sign in to download".to_string(),
        None if count > 1 => format!("Download {count} discs"),
        None => "Download".to_string(),
    };
    let ready = picking.nothing().is_none() && room.is_some_and(|room| store.account.is_none() || room.allows());
    let fill = if ready { filled(palette) } else { UNAVAILABLE };
    canvas.round_gradient(button, 25.0, fill[0], fill[1]);
    if cursor == Line::Download {
        canvas.round_frame(button, 25.0, 3.0, Color::WHITE.alpha(0.85));
    }
    let wide = canvas.measure(Face::Body, &words);
    let left = button.cx() - (wide + 36.0) / 2.0;
    if cursor == Line::Download {
        button_badge(canvas, left + 13.0, button.cy(), 13.0, 'A', Color::WHITE, Color::rgb(GREEN));
        canvas.text(left + 36.0, button.cy() - 15.0, Face::Body, Color::WHITE, &words);
    } else {
        canvas.text_center(button.cx(), button.cy() - 15.0, Face::Body, Color::WHITE, &words);
    }
    legend(canvas, LEFT, 694.0, DIM, &[(Key::A, "Select"), (Key::Start, "Download now"), (Key::X, "Drive"), (Key::B, "Cancel")]);
}

fn field_line(canvas: &mut Canvas, at: Rect, chosen: bool, label: &str, value: &str, placeholder: &str, palette: Palette) {
    canvas.text(at.x + 4.0, at.y - 26.0, Face::Label, if chosen { INK } else { DIM }, label);
    canvas.round_rect(at, 12.0, Color::rgb(RAISED));
    if chosen {
        canvas.round_frame(at, 12.0, 2.5, palette.light.mix(palette.base, 0.4));
    }
    let (words, ink) = if value.is_empty() { (placeholder.to_string(), DIM) } else { (value.to_string(), INK) };
    // The end of what is long shows.
    let mut shown = words.as_str();
    while canvas.measure(Face::Body, shown) > at.w - 36.0 && !value.is_empty() {
        let mut rest = shown.chars();
        rest.next();
        shown = rest.as_str();
    }
    canvas.text(at.x + 18.0, at.y + 9.0, Face::Body, ink, shown);
}

fn form_view(canvas: &mut Canvas, model: &Model, form: &Form, palette: Palette) {
    let card = Rect::new(WIDTH / 2.0 - 360.0, 108.0, 720.0, 530.0);
    canvas.shadow(card.offset(0.0, 14.0), 24.0, 40.0, 0.55);
    canvas.round_rect(card, 24.0, Color::rgb(PANEL));
    canvas.round_frame(card, 24.0, 1.5, Color::WHITE.alpha(0.10));
    let middle = card.cx();
    canvas.circle(middle, card.y + 58.0, 30.0, palette.base);
    canvas.icon(Icon::Person, middle, card.y + 58.0, 36.0, Color::WHITE);
    canvas.text_center(middle, card.y + 98.0, Face::Heading, INK, "Sign in to the Internet Archive");
    canvas.text_center(middle, card.y + 138.0, Face::Small, DIM, "Its games need an account. Your password is sent once, safely, and is never saved.");
    let width = 560.0;
    let left = middle - width / 2.0;
    field_line(canvas, Rect::new(left, card.y + 206.0, width, 48.0), form.at == 0, "Email", &form.email, "Press A to type your email", palette);
    let dots = "\u{2022}".repeat(form.password.chars().count());
    field_line(canvas, Rect::new(left, card.y + 298.0, width, 48.0), form.at == 1, "Password", &dots, "Press A to type your password", palette);
    let button = Rect::new(left, card.y + 376.0, width, 50.0);
    let fill = if form.at == 2 { filled(palette) } else { [Color::WHITE.alpha(0.11), Color::WHITE.alpha(0.08)] };
    canvas.round_gradient(button, 25.0, fill[0], fill[1]);
    canvas.text_center(middle, button.y + 10.0, Face::Body, if form.busy { DIM } else { INK }, if form.busy { "Signing in…" } else { "Sign in" });
    if let Some(error) = &form.error {
        let error = canvas.fit(Face::Body, error, card.w - 40.0);
        canvas.text_center(middle, card.y + 444.0, Face::Body, Color::rgb(RED), &error);
    } else if form.busy {
        canvas.text_center(middle, card.y + 446.0, Face::Small, DIM, "This takes a few seconds on the console");
    }
    let asked = model.store.pick.as_ref().and_then(|pick| model.store.sets.get(pick.set)).map(|set| &*set.name).or_else(|| model.store.offer.as_ref().map(|offer| &*offer.title.name));
    if let Some(asked) = asked {
        let name = canvas.fit(Face::Small, &format!("Then you can download {asked}"), card.w - 60.0);
        canvas.text_center(middle, card.y + 488.0, Face::Small, DIM, &name);
    }
}

/// How many of the Archive's list each of its two pages holds.
fn counts(store: &store::Store) -> (usize, usize) {
    let added = store.titles.iter().filter(|t| matches!(t.kind, Kind::AddOn | Kind::Update)).count();
    (store.titles.len() - added, added)
}

/// The three pages to choose from.
fn hub(canvas: &mut Canvas, model: &Model, palette: Palette) {
    let store = &model.store;
    let (games, added) = counts(store);
    let counted = |count: usize, thing: &str| if count == 0 { "Opening the list…".to_string() } else { super::counted(count, thing) };
    let cards = [
        (Page::Games, Icon::Disc, Kind::Disc, ["Discs, Arcade and Indie games", "from the Internet Archive"], counted(games, "title")),
        (Page::Dlc, Icon::Star, Kind::AddOn, ["Add-ons and title updates", "for the games you play"], counted(added, "item")),
        (Page::Homebrew, Icon::Homebrew, Kind::Homebrew, ["Emulators, apps, games and", "dashboards from ConsoleMods"], "Checked for updates".to_string()),
    ];
    let width = (RIGHT - LEFT - 2.0 * 36.0) / 3.0;
    for (i, (page, icon, kind, about, foot)) in cards.into_iter().enumerate() {
        let chosen = store.hub == i;
        let mut at = Rect::new(LEFT + i as f32 * (width + 36.0), 140.0, width, 420.0);
        if chosen {
            at = at.offset(0.0, -8.0);
            canvas.shadow(at.offset(0.0, 16.0), 24.0, 40.0, 0.60);
        }
        let colour = tint(kind);
        canvas.round_gradient(at, 24.0, Color::rgb(PANEL).mix(colour, if chosen { 0.34 } else { 0.12 }), Color::rgb(PANEL).mix(Color::BLACK, 0.25));
        canvas.glow(at.cx(), at.y + 120.0, 300.0, 240.0, colour.alpha(if chosen { 0.42 } else { 0.16 }));
        let edge = if chosen { palette.light.mix(palette.base, 0.35) } else { Color::WHITE.alpha(0.09) };
        canvas.round_frame(at, 24.0, if chosen { 3.0 } else { 1.2 }, edge);
        canvas.circle(at.cx(), at.y + 122.0, 66.0, colour.mix(Color::BLACK, if chosen { 0.05 } else { 0.35 }));
        canvas.icon(icon, at.cx(), at.y + 122.0, 78.0, Color::WHITE.alpha(if chosen { 1.0 } else { 0.8 }));
        canvas.text_center(at.cx(), at.y + 222.0, Face::Heading, INK, page.name());
        for (line, words) in about.iter().enumerate() {
            canvas.text_center(at.cx(), at.y + 270.0 + line as f32 * 26.0, Face::Small, DIM, words);
        }
        let foot = canvas.fit(Face::Small, &foot, at.w - 40.0);
        canvas.rect(Rect::new(at.x + 40.0, at.bottom() - 62.0, at.w - 80.0, 1.0), Color::WHITE.alpha(0.10));
        canvas.text_center(at.cx(), at.bottom() - 46.0, Face::Small, if chosen { INK } else { DIM }, &foot);
    }
}

pub fn draw(canvas: &mut Canvas, model: &Model) {
    let palette = colours(model);
    let store = &model.store;
    background(canvas, palette);
    header(canvas, model, palette);
    if let Some(form) = &store.form {
        form_view(canvas, model, form, palette);
        let hints: &[(Key, &str)] = if form.busy { &[] } else { &[(Key::A, "Type"), (Key::Start, "Sign in"), (Key::B, "Cancel")] };
        legend(canvas, LEFT, 678.0, DIM, hints);
        return;
    }
    let stoppable = store.stoppable();
    let account = if store.account.is_some() { "Account" } else { "Sign in" };
    if store.page == Page::Hub {
        hub(canvas, model, palette);
        dock(canvas, model, palette);
        let mut hints = vec![(Key::A, "Open"), (Key::Start, account)];
        if stoppable {
            hints.push((Key::Back, "Stop"));
        }
        hints.push((Key::B, "Close"));
        legend(canvas, LEFT, 678.0, DIM, &hints);
        return;
    }
    tabs(canvas, model, palette);
    if let Some((what, more)) = nothing(store) {
        let middle = WIDTH / 2.0;
        canvas.icon(Icon::Gamepad, middle, 290.0, 72.0, Color::WHITE.alpha(0.18));
        canvas.text_center(middle, 340.0, Face::Heading, INK, what);
        let more = canvas.fit(Face::Body, &more, 800.0);
        canvas.text_center(middle, 384.0, Face::Body, DIM, &more);
    } else {
        list(canvas, model, palette);
        details(canvas, model, palette);
    }
    dock(canvas, model, palette);
    let brew = store.page == Page::Homebrew;
    if let Some(picking) = &store.pick {
        game_sheet(canvas, model, picking, palette);
        return;
    }
    let mut hints = vec![(Key::A, if brew { "Install" } else { "Download" }), (Key::Y, "Search"), (Key::Bumpers, "Section"), (Key::Triggers, "Jump"), (Key::X, "Drive")];
    if !brew {
        hints.push((Key::Start, account));
    }
    if stoppable {
        hints.push((Key::Back, "Stop"));
    }
    hints.push((Key::B, "Back"));
    legend(canvas, LEFT, 678.0, DIM, &hints);
    offer(canvas, model, palette);
}

/// A download shown on the screens it is not otherwise on.
pub fn card(canvas: &mut Canvas, model: &Model) {
    let Some(active) = &model.store.active else { return };
    if matches!(model.overlays.last(), Some(Overlay::Store)) || model.overlays.iter().any(|o| matches!(o, Overlay::Page(_))) {
        return;
    }
    let palette = colours(model);
    let mut middle = 36.0;
    if model.downloading.is_some() {
        middle += 82.0;
    }
    if model.download.is_some() {
        middle += 60.0;
    }
    let rect = card_place(model, middle, 52.0);
    canvas.shadow(rect.offset(0.0, 6.0), 12.0, 18.0, 0.45);
    canvas.round_rect(rect, 12.0, Color::rgb(0x262b31).alpha(0.96));
    let percent = format!("{}%", (active.fraction() * 100.0) as u32);
    let room = rect.w - 52.0 - canvas.measure(Face::Small, &percent);
    let name = canvas.fit(Face::Small, &format!("{} {}", doing(active), active.name()), room);
    canvas.text(rect.x + 18.0, rect.y + 9.0, Face::Small, Color::WHITE, &name);
    canvas.text_right(rect.right() - 18.0, rect.y + 9.0, Face::Small, Color::WHITE, &percent);
    bar(canvas, Rect::new(rect.x + 18.0, rect.bottom() - 14.0, rect.w - 36.0, 6.0), active.fraction(), Color::WHITE.alpha(0.18), palette.light);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_for_names_and_times() {
        assert_eq!(split_name("Halo 3 (USA, Europe)"), ("Halo 3", Some("USA, Europe")));
        assert_eq!(split_name("Blob"), ("Blob", None));
        assert_eq!(roughly(30), "about a minute");
        assert_eq!(roughly(35 * 60), "about 35 minutes");
        assert_eq!(roughly(2 * 3600 + 10 * 60), "about 2 hours 10 minutes");
    }
}
