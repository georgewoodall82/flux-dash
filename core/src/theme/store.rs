//! The Marketplace: its pages, what it asks before a download, and the card
//! that shows one while something else is on the screen.
//!
//! What it says and where is here and in [`front`], [`grid`] and [`game`],
//! laid out alike under every theme. Each theme has its own colours and walls
//! for it, in the module of its name: Prism and Coverflow share one.

mod blades;
mod front;
mod game;
mod grid;
mod modern;
mod nxe;
mod tile;

use super::{Key, bar, card_place, clock, colours, download_bar, legend, size_text, wrap};
use crate::app::{HEIGHT, Model, Overlay, WIDTH};
use crate::archive::{Kind, Title};
use crate::shop::Aisle;
use crate::homebrew::Package;
use crate::assets::{Face, Icon};
use crate::config::ThemeKind;
use crate::discsets;
use crate::pick::{self, Line, Pick, State};
use crate::canvas::{Canvas, Color, Rect};
use crate::art::Art;
use crate::store::{self, Active, Form, Lines, Listing, Page, Phase, Room, View};

const GREEN: u32 = 0x5ba313;

/// The list and what stands beside it show this many rows.
const ROWS_HIGH: f32 = store::ROWS as f32;

/// A theme's colours for the Marketplace, and where it puts things.
struct Look {
    theme: ThemeKind,
    /// Words on the panels and dialogs, and quieter ones.
    ink: Color,
    dim: Color,
    /// Behind figures, fields and lines that are not chosen.
    well: Color,
    /// Lines that part things.
    rule: Color,
    /// Stars won.
    star: Color,
    /// How strongly a game's wide picture shows behind its page.
    wallpaper: f32,
    /// What the pages are laid out in.
    content: Rect,
    /// The main button and the words on it.
    accent: [Color; 2],
    on_accent: Color,
    /// The other button.
    plain: [Color; 2],
    /// What the cursor is on, the words on it, and round it.
    chosen: [Color; 2],
    on_chosen: Color,
    on_chosen_dim: Color,
    edge: Color,
    /// Bars that fill, and arrows.
    fill: Color,
    /// Good news, warnings and bad, to be read on the panels.
    good: Color,
    amber: Color,
    red: Color,
    /// The list's corner and width; its rows are `row` apart.
    list: Rect,
    row: f32,
    /// What is beside the list.
    panel: Rect,
    /// Where a download under way, or what went wrong, is told.
    dock: Rect,
    radius: f32,
}

fn look(model: &Model) -> Look {
    match model.config.theme {
        ThemeKind::Nxe => nxe::look(model),
        ThemeKind::Blades => blades::look(model),
        ThemeKind::Prism | ThemeKind::Coverflow => modern::look(model),
    }
}

/// The store's parts: what each is, and what it holds.
fn choices(store: &store::Store) -> [(Page, Icon, Kind, [&'static str; 2], String); 6] {
    let count = |aisle: Option<Aisle>, thing: &str| {
        let count = store.shop.products.iter().filter(|product| aisle.is_none_or(|aisle| product.aisle == aisle)).count();
        if count == 0 { "Opening the list…".to_string() } else { super::counted(count, thing) }
    };
    let added = store.shop.products.iter().map(|product| product.addons.len()).sum::<usize>() + store.shop.loose.len();
    [
        (Page::Home, Icon::Home, Kind::Disc, ["What is popular, and", "what to play next"], "Featured games".to_string()),
        (Page::Games, Icon::Disc, Kind::Disc, ["Xbox 360 games, from", "the Internet Archive"], count(Some(Aisle::Games), "game")),
        (Page::Arcade, Icon::Arcade, Kind::Arcade, ["Xbox LIVE Arcade", "games"], count(Some(Aisle::Arcade), "game")),
        (Page::Indie, Icon::Gamepad, Kind::Indie, ["Xbox LIVE Indie", "Games"], count(Some(Aisle::Indie), "game")),
        (Page::Addons, Icon::Star, Kind::AddOn, ["Add-ons and title updates,", "game by game"], if added == 0 { "Opening the list…".to_string() } else { super::counted(added, "item") }),
        (Page::Homebrew, Icon::Homebrew, Kind::Homebrew, ["Emulators, apps and", "dashboards from ConsoleMods"], "Checked for updates".to_string()),
    ]
}

/// The drive picked: its name, what is free on it and how much of it is used.
fn drive(model: &Model) -> (Icon, String, String, Option<f32>) {
    let volume = model.store_volume();
    let icon = if volume.is_some_and(|v| v.name.starts_with("USB")) { Icon::Usb } else { Icon::Hdd };
    let name = volume.map_or_else(|| "No drive".to_string(), |v| v.name.clone());
    let free = volume.filter(|v| v.total > 0).map_or_else(String::new, |v| format!("{} free", size_text(v.free)));
    let used = volume.filter(|v| v.total > 0).map(|v| 1.0 - v.free as f32 / v.total as f32);
    (icon, name, free, used)
}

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
    canvas.text_mid_center(at.cx(), at.cy(), Face::Label, Color::WHITE, text);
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
    canvas.text_mid_center(band.cx(), band.cy(), Face::Label, Color::WHITE, words);
    canvas.icon(icon_of(kind), at.cx(), at.y + at.h * 0.57, at.w * 0.52, Color::WHITE.alpha(0.92));
    canvas.gradient_h(Rect::new(at.x + 2.0, band.bottom(), at.w * 0.07, at.h - band.h - 4.0), Color::WHITE.alpha(0.16), Color::WHITE.alpha(0.0));
    canvas.round_frame(at, 7.0, 1.2, Color::WHITE.alpha(0.16));
}

/// What is said in place of a page that has nothing to show yet.
fn nothing(store: &store::Store) -> Option<(&'static str, String)> {
    let brew = store.page == Page::Homebrew && !matches!(store.view(), View::List(_));
    let listing = if brew { &store.brew_listing } else { &store.listing };
    match listing {
        Listing::Idle | Listing::Loading if brew => Some(("Asking ConsoleMods…", "The homebrew lists are fetched afresh".to_string())),
        Listing::Idle | Listing::Loading => Some(("Opening the store…", "Seventeen thousand titles take a moment".to_string())),
        Listing::Failed if brew => Some(("The store could not be fetched", store.brew_trouble.clone().unwrap_or_else(|| "Go back and come in to try again".to_string()))),
        Listing::Failed => Some(("The list could not be opened", "Leave and come back to try again".to_string())),
        Listing::Ready => match store.view() {
            View::List(Lines::Search) if store.shown.is_empty() => Some(("No matches", format!("Nothing here is called \"{}\"", store.query))),
            View::List(_) if store.shown.is_empty() => Some(("Nothing here", "This list is empty".to_string())),
            _ => None,
        },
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

/// Where the list's `n`th line stands.
fn line_at(look: &Look, n: usize) -> Rect {
    Rect::new(look.list.x, look.list.y + n as f32 * look.row, look.list.w, look.row - 4.0)
}

/// The behind of a line of the list, and the colours of its words.
fn line(canvas: &mut Canvas, look: &Look, at: Rect, chosen: bool) -> (Color, Color) {
    match look.theme {
        ThemeKind::Nxe => nxe::line(canvas, look, at, chosen),
        ThemeKind::Blades => blades::line(canvas, look, at, chosen),
        ThemeKind::Prism | ThemeKind::Coverflow => modern::line(canvas, look, at, chosen),
    }
}

fn list(canvas: &mut Canvas, art: &mut Art, model: &Model, look: &Look) {
    let store = &model.store;
    for (place, &index) in store.shown.iter().enumerate().skip(store.first).take(store::ROWS) {
        let Some(title) = store.title_at(index) else { continue };
        let at = line_at(look, place - store.first);
        let (ink, quiet) = line(canvas, look, at, place == store.at);
        // A game has its tile; what adds to one, its kind's sign.
        let icon = Rect::new(at.x + 8.0, at.cy() - 22.0, 44.0, 44.0);
        let game = store.shop.owner(index as u32).is_none().then(|| store.shop.by_file(index as u32)).flatten();
        match game {
            Some(product) => tile::game(canvas, art, store, product, icon),
            None => badge(canvas, icon.inset(2.0), title.kind),
        }
        let set = store.set_of(index);
        // Few of the store's say how big they are.
        let size = match set {
            Some(set) => size_text(set_size(store, set)),
            None if title.size > 0 => size_text(title.size),
            None => String::new(),
        };
        canvas.text_mid_right(at.right() - 16.0, at.cy(), Face::Small, quiet, &size);
        let mut edge = at.right() - 112.0;
        let stands = match set {
            Some(set) => set_state(store, set),
            None => state(store, title),
        };
        if let Some((colour, words)) = stands {
            edge = pill(canvas, edge, at.cy(), colour, &words) - 12.0;
        }
        let (name, tags) = match (set, &title.brew) {
            (Some(_), _) => (store.row_name(index), None),
            // Its brackets are part of its name, not tags.
            (None, Some(_)) => (title.name.as_ref(), None),
            (None, None) => split_name(&title.name),
        };
        let x = at.x + 64.0;
        let room = edge - x;
        let name = canvas.fit(Face::Body, name, room);
        canvas.text_mid(x, at.cy() - 11.0, Face::Body, ink, &name);
        let below = match (set, &title.brew) {
            (Some(set), _) => set_line(store, set),
            (None, Some(package)) => by_line(package),
            (None, None) => tags.map_or_else(|| title.kind.name().to_string(), |tags| format!("{}  ·  {tags}", title.kind.name())),
        };
        let below = canvas.fit(Face::Small, &below, room);
        canvas.text_mid(x, at.cy() + 13.0, Face::Small, quiet, &below);
    }
}

/// How far down a list longer than what shows of it stands.
fn scrollbar(canvas: &mut Canvas, look: &Look, store: &store::Store, x: f32) {
    if store.shown.len() <= store::ROWS {
        return;
    }
    let track = Rect::new(x, look.list.y, 5.0, ROWS_HIGH * look.row - 4.0);
    canvas.round_rect(track, 2.5, look.ink.alpha(0.12));
    let height = (track.h * ROWS_HIGH / store.shown.len() as f32).max(18.0);
    let down = store.first as f32 / (store.shown.len() - store::ROWS) as f32;
    canvas.round_rect(Rect::new(track.x, track.y + (track.h - height) * down, track.w, height), 2.5, look.fill);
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
fn figure(canvas: &mut Canvas, look: &Look, x: f32, right: f32, cy: f32, label: &str, value: &str) {
    canvas.text_mid(x, cy, Face::Small, look.dim, label);
    canvas.text_mid_right(right, cy, Face::Label, look.ink, value);
}

/// What a title comes to once installed, as words.
fn installed_size(title: &Title, extract: bool) -> String {
    let size = size_text(title.space(extract).installed);
    if title.kind == Kind::Image { format!("up to {size}") } else { format!("about {size}") }
}

/// A name over the middle of the panel, on as many lines as it needs, and how
/// far down it reaches.
fn heading(canvas: &mut Canvas, look: &Look, panel: Rect, name: &str, mut y: f32, lines: usize) -> f32 {
    for line in wrap(canvas, Face::Body, name, panel.w - 36.0, lines) {
        canvas.text_mid_center(panel.cx(), y + 13.0, Face::Body, look.ink, &line);
        y += 27.0;
    }
    y
}

/// The panel's picture of a title, its name and a line under it. A long name
/// takes its room from the picture. The picture is the tile of the game it is,
/// or is for, where there is one.
fn headed(canvas: &mut Canvas, art: &mut Art, store: &store::Store, look: &Look, kind: Kind, name: &str, below: &str) {
    let panel = look.panel;
    let at = store.shown.get(store.at).copied();
    let product = at.and_then(|at| store.shop.by_file(at as u32).or_else(|| store.shop.owner(at as u32)));
    let lines = wrap(canvas, Face::Body, name, panel.w - 36.0, 3).len();
    let tall = if lines > 2 { 148.0 } else { 172.0 };
    match product {
        Some(product) => tile::game(canvas, art, store, product, Rect::new(panel.cx() - tall / 2.0, panel.y + 18.0, tall, tall)),
        None => case(canvas, Rect::new(panel.cx() - tall * 0.355, panel.y + 18.0, tall * 0.71, tall), kind),
    }
    let y = heading(canvas, look, panel, name, panel.y + 26.0 + tall, lines.max(1));
    let below = canvas.fit(Face::Small, below, panel.w - 36.0);
    canvas.text_mid_center(panel.cx(), y + 11.0, Face::Small, look.dim, &below);
}

/// Beside the list: more of the title chosen.
fn details(canvas: &mut Canvas, art: &mut Art, model: &Model, look: &Look) {
    let store = &model.store;
    let Some(title) = store.chosen() else { return };
    let panel = look.panel;
    match look.theme {
        ThemeKind::Nxe => nxe::panel(canvas, panel),
        ThemeKind::Blades => blades::panel(canvas, panel),
        ThemeKind::Prism | ThemeKind::Coverflow => modern::panel(canvas, panel),
    }
    let button = Rect::new(panel.x + 20.0, panel.bottom() - 52.0, panel.w - 40.0, 38.0);
    if let Some(package) = &title.brew {
        about_package(canvas, look, panel, title, package);
        act(canvas, look, store, title, button);
        return;
    }
    if let Some(&index) = store.shown.get(store.at)
        && let Some(set) = store.set_of(index)
    {
        about_set(canvas, art, look, store, panel, set, store.row_name(index), button);
        return;
    }

    let (name, tags) = split_name(&title.name);
    headed(canvas, art, store, look, title.kind, name, tags.unwrap_or_else(|| title.kind.name()));
    let (x, right) = (panel.x + 22.0, panel.right() - 22.0);
    let figures = panel.bottom() - 138.0;
    canvas.rect(Rect::new(x, figures, right - x, 1.5), look.rule);
    figure(canvas, look, x, right, figures + 17.0, "Download", &size_text(title.size));
    figure(canvas, look, x, right, figures + 40.0, "On the drive", &installed_size(title, false));
    figure(canvas, look, x, right, figures + 63.0, "Free needed", &size_text(title.space(false).peak));

    act(canvas, look, store, title, button);
}

/// The details panel's words for a game from discs.
#[allow(clippy::too_many_arguments)]
fn about_set(canvas: &mut Canvas, art: &mut Art, look: &Look, store: &store::Store, panel: Rect, set: usize, name: &str, button: Rect) {
    headed(canvas, art, store, look, Kind::Image, name, &set_line(store, set));
    let (x, right) = (panel.x + 22.0, panel.right() - 22.0);
    let figures = panel.bottom() - 138.0;
    canvas.rect(Rect::new(x, figures, right - x, 1.5), look.rule);
    let Some(version) = first_release(store, set) else { return };
    let named = discsets::read(&store.titles[version.title as usize].file);
    let speaks = canvas.fit(Face::Small, &pick::languages(&named), right - x);
    canvas.text_mid_center(panel.cx(), figures + 17.0, Face::Small, look.dim, &speaks);
    figure(canvas, look, x, right, figures + 40.0, "Download", &size_text(set_size(store, set)));
    let discs = store.sets.discs(version);
    let count = discs.iter().filter(|disc| disc.chosen()).count();
    figure(canvas, look, x, right, figures + 63.0, "Discs", &count.to_string());

    button_with(canvas, button, look.accent, look.on_accent, Some(('A', GREEN)), Face::Label, if store.had(set).is_some() { "Get more" } else { "Get it" });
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
fn about_package(canvas: &mut Canvas, look: &Look, panel: Rect, title: &Title, package: &Package) {
    badge(canvas, Rect::centered(panel.cx(), panel.y + 56.0, 76.0, 76.0), title.kind);
    let room = panel.w - 36.0;
    let mut y = heading(canvas, look, panel, &title.name, panel.y + 104.0, 2);
    let by = canvas.fit(Face::Small, &by_line(package), room);
    canvas.text_mid_center(panel.cx(), y + 11.0, Face::Small, look.dim, &by);
    y += 30.0;
    let (x, right) = (panel.x + 22.0, panel.right() - 22.0);
    canvas.rect(Rect::new(x, y, right - x, 1.5), look.rule);
    y += 20.0;
    // As much of what it is as there is room for.
    let lines = ((panel.bottom() - 82.0 - y) / 22.0).max(0.0) as usize;
    if lines > 0 {
        for line in wrap(canvas, Face::Small, &package.about, right - x, lines) {
            canvas.text_mid(x, y, Face::Small, look.ink, &line);
            y += 22.0;
        }
    }
    let to = canvas.fit(Face::Small, &format!("To {}", where_to(package)), right - x);
    canvas.text_mid_center(panel.cx(), panel.bottom() - 70.0, Face::Small, look.dim, &to);
}

/// A button with its words in the middle, after the pad's button for it if it
/// is given.
fn button_with(canvas: &mut Canvas, at: Rect, fill: [Color; 2], ink: Color, key: Option<(char, u32)>, face: Face, words: &str) {
    canvas.round_gradient(at, at.h / 2.0, fill[0], fill[1]);
    let words = canvas.fit(face, words, at.w - 64.0);
    let taken = if key.is_some() { 34.0 } else { 0.0 };
    let left = (at.cx() - (canvas.measure(face, &words) + taken) / 2.0).floor();
    if let Some((letter, colour)) = key {
        button_badge(canvas, left + 12.0, at.cy(), 12.0, letter, Color::rgb(colour), Color::WHITE);
    }
    canvas.text_mid(left + taken, at.cy(), face, ink, &words);
}

/// The panel's button, or how the title stands in place of it.
fn act(canvas: &mut Canvas, look: &Look, store: &store::Store, title: &Title, button: Rect) {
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
            canvas.round_rect(button, button.h / 2.0, colour.alpha(0.35));
            canvas.text_mid_center(button.cx(), button.cy(), Face::Label, look.ink, &words);
        }
        None => button_with(canvas, button, look.accent, look.on_accent, Some(('A', GREEN)), Face::Label, words),
    }
}

/// What is under way and of what, in no more than `room`. A disc being
/// converted as it comes says both, where there is space to.
fn headline(canvas: &mut Canvas, face: Face, active: &Active, room: f32) -> String {
    if let Some(beside) = active.beside {
        let verb = if beside.unpacking { "unpacking" } else { "converting" };
        let both = format!("{} & {verb} {}", doing(active), active.name());
        if canvas.measure(face, &both) <= room {
            return both;
        }
    }
    canvas.fit(face, &format!("{} {}", doing(active), active.name()), room)
}

/// The line about a download with what can best be done without left out, for
/// as long as it is wider than `room`.
fn trimmed(canvas: &mut Canvas, line: &str, room: f32) -> String {
    let mut parts: Vec<&str> = line.split("  ·  ").collect();
    while parts.len() > 1 && canvas.measure(Face::Small, &parts.join("  ·  ")) > room {
        // Where it goes and the sizes first: the bar says as much.
        let at = parts.iter().position(|part| part.starts_with("to ")).or_else(|| parts.iter().position(|part| part.contains(" of ")));
        parts.remove(at.unwrap_or(parts.len() - 1));
    }
    parts.join("  ·  ")
}

/// What the line about a download says: how much, how fast, how long.
fn progress_line(active: &Active, waiting: usize) -> String {
    let mut parts = vec![format!("{} of {}", size_text(active.done), size_text(active.total))];
    if let (Some(beside), Some(fraction)) = (active.beside, active.beside_fraction()) {
        let done = if beside.unpacking { "unpacked" } else { "converted" };
        parts.push(format!("{}% {done}", (fraction * 100.0) as u32));
    }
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

/// What is behind the download under way, or the news of one that failed.
fn dock_frame(canvas: &mut Canvas, look: &Look, area: Rect, bad: bool) {
    match look.theme {
        ThemeKind::Nxe => nxe::dock_frame(canvas, look, area, bad),
        ThemeKind::Blades => blades::dock_frame(canvas, look, area, bad),
        ThemeKind::Prism | ThemeKind::Coverflow => modern::dock_frame(canvas, look, area, bad),
    }
}

/// The download under way, or what went wrong with the last. True when there
/// was either to say.
fn dock(canvas: &mut Canvas, model: &Model, look: &Look) -> bool {
    let store = &model.store;
    let area = look.dock;
    // Under Blades it stands on the orange footer.
    let (ink, dim, red, fill) = if look.theme == ThemeKind::Blades {
        (Color::WHITE, Color::WHITE.alpha(0.82), Color::WHITE, Color::WHITE)
    } else {
        (look.ink, look.dim, look.red, look.fill)
    };
    if let Some(active) = &store.active {
        dock_frame(canvas, look, area, false);
        let percent = format!("{}%", (active.fraction() * 100.0) as u32);
        let detail = progress_line(active, store.waiting());
        let track_colour = ink.alpha(0.2);
        if area.w < 700.0 {
            // Narrow: one thing under another.
            let (x, right) = (area.x + 16.0, area.right() - 16.0);
            let wide = canvas.text_mid_right(right, area.y + 17.0, Face::Label, ink, &percent);
            let name = headline(canvas, Face::Label, active, right - x - wide - 16.0);
            canvas.text_mid(x, area.y + 17.0, Face::Label, ink, &name);
            download_bar(canvas, Rect::new(x, area.y + 32.0, right - x, 6.0), active, track_colour, fill);
            let detail = trimmed(canvas, &detail, right - x);
            let detail = canvas.fit(Face::Small, &detail, right - x);
            canvas.text_mid_center(area.cx(), area.y + 53.0, Face::Small, dim, &detail);
            return true;
        }
        badge(canvas, Rect::new(area.x + 9.0, area.cy() - 19.0, 38.0, 38.0), active.title.kind);
        let right = area.right() - 18.0;
        let top = area.y + 18.0;
        canvas.text_mid_right(right, top, Face::Heading, ink, &percent);
        let line_at = right - 84.0;
        // The words on the left have first claim on the line.
        let across = line_at - 24.0 - (area.x + 60.0);
        let whole = headline(canvas, Face::Body, active, f32::MAX);
        let wants = canvas.measure(Face::Body, &whole);
        let detail = trimmed(canvas, &detail, (across - wants).max(across * 0.45));
        let detail_wide = canvas.text_mid_right(line_at, top, Face::Small, dim, &detail);
        let name = headline(canvas, Face::Body, active, across - detail_wide);
        canvas.text_mid(area.x + 60.0, top, Face::Body, ink, &name);
        let track = Rect::new(area.x + 60.0, area.bottom() - 15.0, area.w - 78.0, 6.0);
        download_bar(canvas, track, active, track_colour, fill);
        return true;
    }
    let Some((name, why)) = &store.trouble else { return false };
    dock_frame(canvas, look, area, true);
    canvas.icon(Icon::Info, area.x + 28.0, area.cy(), 26.0, red);
    let room = area.w - 68.0;
    let name = canvas.fit(Face::Body, &format!("{name} was not installed"), room);
    canvas.text_mid(area.x + 52.0, area.cy() - 11.0, Face::Body, ink, &name);
    let why = canvas.fit(Face::Small, why, room);
    canvas.text_mid(area.x + 52.0, area.cy() + 13.0, Face::Small, dim, &why);
    true
}

/// The drive as a bar: what is on it, what this download adds, what is left.
fn drive_bar(canvas: &mut Canvas, look: &Look, at: Rect, room: &Room) {
    let used = room.total.saturating_sub(room.free);
    let extra = room.needed().saturating_sub(room.space.installed);
    let installed = room.needed().min(room.space.installed);
    let ahead = room.reserved;
    let mut parts = vec![(used, look.dim, "In use")];
    if ahead > 0 {
        parts.push((ahead, look.dim.alpha(0.55), "Queued"));
    }
    let mine = if room.short() > 0 { look.red } else { look.fill };
    parts.push((installed, mine, "This download"));
    parts.push((extra, mine.alpha(0.40), "While installing"));
    let left = room.total.saturating_sub(used + ahead + room.needed());
    canvas.round_rect(at, at.h / 2.0, look.ink.alpha(0.12));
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
    let y = at.bottom() + 18.0;
    let mut key = |canvas: &mut Canvas, colour: Color, words: String| {
        canvas.circle(x + 5.0, y, 5.0, colour);
        x += 15.0;
        x += canvas.text_mid(x, y, Face::Small, look.dim, &words) + 18.0;
    };
    for (bytes, colour, words) in parts {
        if bytes > 0 {
            key(canvas, colour, format!("{words} {}", size_text(bytes)));
        }
    }
    key(canvas, look.ink.alpha(0.25), format!("Left {}", size_text(left)));
}

/// The drive picked, what is free on it, and which button picks another, about
/// the height `cy`.
fn drive_line(canvas: &mut Canvas, look: &Look, model: &Model, x: f32, right: f32, cy: f32, missing: &str) {
    let Some(volume) = model.store_volume() else {
        canvas.text_mid(x, cy, Face::Body, look.red, missing);
        return;
    };
    canvas.icon(if volume.name.starts_with("USB") { Icon::Usb } else { Icon::Hdd }, x + 11.0, cy, 22.0, look.ink);
    let after = canvas.text_mid(x + 30.0, cy, Face::Body, look.ink, &volume.name);
    if volume.total > 0 {
        canvas.text_mid(x + 42.0 + after, cy, Face::Small, look.dim, &format!("{} free of {}", size_text(volume.free), size_text(volume.total)));
    }
    if model.store_drives().len() > 1 {
        let wide = canvas.text_mid_right(right, cy, Face::Small, look.dim, "Change drive");
        button_badge(canvas, right - wide - 20.0, cy, 12.0, 'X', Color::rgb(0x1464c8), Color::WHITE);
    }
}

/// The dimmed screen and the card everything asked is asked on.
fn sheet(canvas: &mut Canvas, look: &Look, width: f32, height: f32, kind: Kind) -> Rect {
    canvas.rect(Rect::new(0.0, 0.0, WIDTH, HEIGHT), Color::rgb(0x05060a).alpha(0.66));
    let card = Rect::centered(WIDTH / 2.0, HEIGHT / 2.0, width, height);
    match look.theme {
        ThemeKind::Nxe => nxe::sheet(canvas, card),
        ThemeKind::Blades => blades::sheet(canvas, card),
        ThemeKind::Prism | ThemeKind::Coverflow => modern::sheet(canvas, card, tint(kind)),
    }
    card
}

/// Yes and no, at the foot of a card.
fn answers(canvas: &mut Canvas, look: &Look, card: Rect, words: &str, ready: bool) {
    let (x, right) = (card.x + 36.0, card.right() - 36.0);
    let width = (right - x - 14.0) / 2.0;
    let at = |i: f32| Rect::new(x + i * (width + 14.0), card.bottom() - 76.0, width, 48.0);
    let (fill, ink) = if ready { (look.accent, look.on_accent) } else { (look.plain, look.dim) };
    button_with(canvas, at(0.0), fill, ink, Some(('A', GREEN)), Face::Body, words);
    button_with(canvas, at(1.0), look.plain, look.ink, Some(('B', 0xc8321e)), Face::Body, "Cancel");
}

/// The words at the foot of a dialog about what saying yes would do.
fn note(canvas: &mut Canvas, x: f32, right: f32, cy: f32, colour: Color, words: &str) {
    let words = canvas.fit(Face::Small, words, right - x);
    canvas.text_mid_center((x + right) / 2.0, cy, Face::Small, colour, &words);
}

/// Asks before installing from the store: what it is, and where it goes.
fn package_offer(canvas: &mut Canvas, model: &Model, look: &Look, offer: &store::Offer, package: &Package) {
    let store = &model.store;
    let title = &offer.title;
    let lines = wrap(canvas, Face::Small, &package.about, 800.0 - 72.0 - 36.0, 6);
    let tall = 36.0 + lines.len().max(2) as f32 * 22.0;
    let card = sheet(canvas, look, 800.0, 372.0 + tall, title.kind);
    let (x, right) = (card.x + 36.0, card.right() - 36.0);

    badge(canvas, Rect::new(x, card.y + 34.0, 96.0, 96.0), title.kind);
    titled(canvas, look, title.kind, &package.category.to_uppercase(), &title.name, &by_line(package), x + 124.0, right, card.y + 82.0);

    let about = Rect::new(x, card.y + 154.0, right - x, tall);
    canvas.round_rect(about, look.radius, look.well);
    for (i, line) in lines.iter().enumerate() {
        canvas.text_mid(about.x + 18.0, about.y + 29.0 + i as f32 * 22.0, Face::Small, look.ink, line);
    }

    let mut y = about.bottom() + 30.0;
    drive_line(canvas, look, model, x, right, y, "It only works from a USB drive: plug one in");
    y += 34.0;
    let to = canvas.fit(Face::Small, &format!("Installs to {}", where_to(package)), right - x);
    canvas.text_mid(x, y, Face::Small, look.dim, &to);
    y += 36.0;

    let volume = model.store_volume();
    let room = volume.and_then(|volume| store.room(volume));
    let installed = store.version_installed(title);
    let (colour, words) = match room {
        None => (look.dim, String::new()),
        Some(room) if !room.allows() => (look.red, format!("Not enough room: {} more must be free", size_text(room.short()))),
        _ if store.active.is_some() => (look.dim, format!("Waits its turn behind {}", super::counted(1 + store.waiting(), "download"))),
        _ if store.has_update(title) => (look.amber, format!("Updates {} to {}; your other files there are kept", installed.unwrap_or_default(), package.version)),
        _ if offer.there => (look.amber, "That folder is there already: files of the same name are replaced".to_string()),
        _ => (look.dim, "Downloaded from consolemods.org and unpacked for you".to_string()),
    };
    note(canvas, x, right, y, colour, &words);

    let words = if store.active.is_some() {
        "Add to the list"
    } else if store.has_update(title) {
        "Update"
    } else {
        "Install"
    };
    answers(canvas, look, card, words, room.is_some_and(|room| room.allows()));
}

/// Beside a dialog's picture: what kind of thing is asked about, its name and a
/// line about it, together centred on `cy`.
#[allow(clippy::too_many_arguments)]
fn titled(canvas: &mut Canvas, look: &Look, kind: Kind, over: &str, name: &str, under: &str, x: f32, right: f32, cy: f32) {
    let lines = wrap(canvas, Face::Heading, name, right - x, 2);
    let tall = 24.0 + lines.len() as f32 * 34.0 + if under.is_empty() { 0.0 } else { 24.0 };
    let mut y = cy - tall / 2.0;
    canvas.text_mid(x, y + 10.0, Face::Label, tint(kind).mix(look.ink, 0.35), over);
    y += 24.0;
    for line in &lines {
        canvas.text_mid(x, y + 18.0, Face::Heading, look.ink, line);
        y += 34.0;
    }
    if !under.is_empty() {
        let under = canvas.fit(Face::Small, under, right - x);
        canvas.text_mid(x, y + 13.0, Face::Small, look.dim, &under);
    }
}

/// Asks before a download: what it takes, where it goes, and how.
fn offer(canvas: &mut Canvas, model: &Model, look: &Look) {
    let store = &model.store;
    let Some(offer) = &store.offer else { return };
    let title = &offer.title;
    if let Some(package) = &title.brew {
        package_offer(canvas, model, look, offer, package);
        return;
    }
    let card = sheet(canvas, look, 800.0, 528.0, title.kind);
    let (x, right) = (card.x + 36.0, card.right() - 36.0);

    case(canvas, Rect::new(x, card.y + 30.0, 96.0, 135.0), title.kind);
    let (name, tags) = split_name(&title.name);
    titled(canvas, look, title.kind, &title.kind.name().to_uppercase(), name, tags.unwrap_or_default(), x + 124.0, right, card.y + 97.0);

    let mut y = card.y + 186.0;

    let volume = model.store_volume();
    let room = volume.and_then(|volume| store.room(volume));
    let needed = title.space(false).peak;
    let tiles = [("DOWNLOAD", size_text(title.size)), ("STAYS ON THE DRIVE", installed_size(title, false)), ("NEEDED TO INSTALL", size_text(needed))];
    let width = (right - x - 24.0) / 3.0;
    for (i, (label, value)) in tiles.iter().enumerate() {
        let at = Rect::new(x + i as f32 * (width + 12.0), y, width, 78.0);
        canvas.round_rect(at, look.radius, look.well);
        canvas.text_mid_center(at.cx(), at.y + 23.0, Face::Label, look.dim, label);
        canvas.text_mid_center(at.cx(), at.y + 53.0, Face::Heading, look.ink, value);
    }
    y += 112.0;

    drive_line(canvas, look, model, x, right, y, "There is no drive to put it on");
    y += 28.0;
    if let Some(room) = room.filter(|room| room.total > 0) {
        drive_bar(canvas, look, Rect::new(x, y, right - x, 16.0), &room);
    }
    y += 68.0;

    // What there is to know before saying yes.
    let (colour, words) = match room {
        // Said already, above.
        None => (look.dim, String::new()),
        Some(room) if !room.allows() => (look.red, format!("Not enough room: {} more must be free", size_text(room.short()))),
        Some(room) if room.short() > 0 => (look.amber, "Room is tight, but what was downloaded before is still here".to_string()),
        Some(room) if room.have > 0 => (look.good, format!("Carries on from before: {} is here already", size_text(room.have.min(title.size)))),
        _ if store.active.is_some() => (look.dim, format!("Waits its turn behind {}", super::counted(1 + store.waiting(), "download"))),
        _ => match store.pace() {
            Some(pace) => (look.dim, format!("Downloading takes {} at {}/s, as the last one went", roughly((title.size as f32 / pace) as u64), size_text(pace as u64))),
            None => (look.dim, "You can leave this screen while it downloads".to_string()),
        },
    };
    note(canvas, x, right, y, colour, &words);

    let signed = store.account.is_some();
    let words = if !signed { "Sign in to download" } else if store.active.is_some() { "Add to the list" } else { "Download" };
    answers(canvas, look, card, words, room.is_some_and(|room| !signed || room.allows()));
}

/// Discs in view at once in the game dialog, and releases in its list.
const DISCS: usize = 4;
const RELEASES: usize = 7;

/// A line of the game dialog that the cursor can be on, and the colours of its
/// words.
fn panel_line(canvas: &mut Canvas, look: &Look, at: Rect, chosen: bool) -> (Color, Color) {
    if !chosen {
        canvas.round_rect(at, look.radius, look.well);
        return (look.ink, look.dim);
    }
    canvas.round_rect(at.inset(-2.5), look.radius + 2.0, look.edge);
    canvas.round_gradient(at, look.radius, look.chosen[0], look.chosen[1]);
    (look.on_chosen, look.on_chosen_dim)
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
fn chooser(canvas: &mut Canvas, at: Rect, (ink, quiet): (Color, Color), label: &str, value: &str, note: &str) {
    canvas.text_mid(at.x + 18.0, at.cy(), Face::Label, quiet, label);
    let from = at.x + 140.0;
    arrowhead(canvas, from - 16.0, at.cy(), false, quiet);
    let noted = canvas.measure(Face::Small, note);
    let value = canvas.fit(Face::Body, value, at.right() - 46.0 - noted - from);
    let after = canvas.text_mid(from, at.cy(), Face::Body, ink, &value);
    arrowhead(canvas, from + after + 16.0, at.cy(), true, quiet);
    canvas.text_mid_right(at.right() - 18.0, at.cy(), Face::Small, quiet, note);
}

/// The releases of a game, to choose from.
fn release_list(canvas: &mut Canvas, model: &Model, look: &Look, picking: &Pick, at: usize) {
    let store = &model.store;
    let Some(set) = store.sets.get(picking.set) else { return };
    let versions = store.sets.versions(set);
    let shown = versions.len().min(RELEASES);
    let first = at.saturating_sub(RELEASES - 1).min(versions.len() - shown);
    let card = sheet(canvas, look, 800.0, 130.0 + shown as f32 * 62.0, Kind::Image);
    let (x, right) = (card.x + 36.0, card.right() - 36.0);
    let name = canvas.fit(Face::Heading, &set.name, right - x - 90.0);
    canvas.text_mid(x, card.y + 42.0, Face::Heading, look.ink, &name);
    canvas.text_mid_right(right, card.y + 42.0, Face::Small, look.dim, &format!("{} of {}", at + 1, versions.len()));
    let mut y = card.y + 74.0;
    for (i, version) in versions.iter().enumerate().skip(first).take(shown) {
        let line = Rect::new(x, y, right - x, 57.0);
        let (ink, quiet) = panel_line(canvas, look, line, i == at);
        let named = discsets::read(&store.titles[version.title as usize].file);
        let discs: Vec<_> = store.sets.discs(version).iter().filter(|disc| disc.chosen()).collect();
        let size: u64 = discs.iter().filter_map(|disc| store.titles.get(disc.title as usize)).map(|title| title.size).sum();
        let here = discs.iter().any(|disc| store.titles.get(disc.title as usize).is_some_and(|title| store.is_installed(title)));
        let summary = format!("{}  ·  {}", super::counted(discs.len(), "disc"), size_text(size));
        let wide = canvas.text_mid_right(line.right() - 18.0, line.cy(), Face::Small, quiet, &summary);
        let mut edge = line.right() - 34.0 - wide;
        if here {
            edge = pill(canvas, edge, line.cy(), Color::rgb(GREEN), "INSTALLED") - 12.0;
        }
        let title = canvas.fit(Face::Body, &pick::version_name(version.edition, &named), edge - line.x - 18.0);
        canvas.text_mid(line.x + 18.0, line.cy() - 11.0, Face::Body, ink, &title);
        let speaks = canvas.fit(Face::Small, &pick::languages(&named), edge - line.x - 18.0);
        canvas.text_mid(line.x + 18.0, line.cy() + 13.0, Face::Small, quiet, &speaks);
        y += 62.0;
    }
    canvas.text_mid_center(card.cx(), y + 24.0, Face::Small, look.dim, "A to choose  ·  B to go back");
}

/// Asks what of a game from discs to get.
fn game_sheet(canvas: &mut Canvas, model: &Model, look: &Look, picking: &Pick) {
    let store = &model.store;
    if let Some(at) = picking.choosing {
        release_list(canvas, model, look, picking, at);
        return;
    }
    let Some(set) = store.sets.get(picking.set) else { return };
    let Some(version) = store.sets.versions(set).get(picking.version) else { return };
    let named = discsets::read(&store.titles[version.title as usize].file);
    let several = picking.versions > 1;
    let listed = if picking.items.len() > 1 { picking.items.len().min(DISCS) } else { 0 };
    let height = 346.0 + if several { 50.0 } else { 0.0 } + if listed > 0 { listed as f32 * 44.0 + 4.0 } else { 0.0 };
    let card = sheet(canvas, look, 800.0, height, Kind::Image);
    let (x, right) = (card.x + 36.0, card.right() - 36.0);
    let cursor = picking.line();

    // The game.
    badge(canvas, Rect::new(x, card.y + 24.0, 64.0, 64.0), Kind::Image);
    let words = x + 80.0;
    let more = picking.items.len().saturating_sub(DISCS);
    let name = canvas.fit(Face::Heading, &set.name, right - words);
    canvas.text_mid(words, card.y + 42.0, Face::Heading, look.ink, &name);
    let under = if several { super::counted(picking.versions, "release") } else { pick::version_name(version.edition, &named) };
    let speaks = pick::languages(&named);
    let under = if several || speaks.is_empty() { under } else { format!("{under}  ·  {speaks}") };
    let room = if more > 0 { right - words - 130.0 } else { right - words };
    let under = canvas.fit(Face::Small, &under, room);
    canvas.text_mid(words, card.y + 74.0, Face::Small, look.dim, &under);
    if more > 0 {
        canvas.text_mid_right(right, card.y + 74.0, Face::Small, look.dim, &format!("{more} more below"));
    }

    let mut y = card.y + 104.0;
    if several {
        let at = Rect::new(x, y, right - x, 42.0);
        let inks = panel_line(canvas, look, at, cursor == Line::Version);
        let value = pick::version_name(version.edition, &named);
        chooser(canvas, at, inks, "Release", &value, &speaks);
        y += 50.0;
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
            let line = Rect::new(x, y, right - x, 40.0);
            let on = cursor == Line::Disc(i);
            let (ink, quiet) = panel_line(canvas, look, line, on);
            let tick = Rect::new(line.x + 14.0, line.cy() - 12.0, 24.0, 24.0);
            let taken = matches!(item.state, State::Chosen | State::Installed);
            if taken {
                let fill = if item.state == State::Installed || item.disc.needed { Color::rgb(0x6b7280) } else { Color::rgb(GREEN) };
                canvas.round_rect(tick, 7.0, fill);
                stroke(canvas, [tick.x + 5.5, tick.y + 12.0], [tick.x + 10.5, tick.y + 17.0], 3.2, Color::WHITE);
                stroke(canvas, [tick.x + 9.5, tick.y + 17.0], [tick.x + 18.5, tick.y + 7.5], 3.2, Color::WHITE);
            } else {
                canvas.round_frame(tick, 7.0, 2.0, ink.alpha(0.45));
            }
            canvas.text_mid_right(line.right() - 16.0, line.cy(), Face::Small, quiet, &size_text(title.size));
            let edge = line.right() - 108.0;
            let note = match item.state {
                State::Installed => "Installed",
                State::Queued => "On its way",
                _ => pick::disc_note(&item.disc),
            };
            let note_colour = if item.state == State::Installed && !on { look.good } else { quiet };
            let note_width = canvas.text_mid_right(edge, line.cy(), Face::Small, note_colour, note);
            let mut what = pick::disc_name(&item.disc, &discsets::read(&title.file));
            // Beside an install disc, the other is the one played from.
            let played = item.disc.role == discsets::Role::Game && picking.items.iter().any(|other| other.disc.role == discsets::Role::Install);
            if played && item.disc.number > 0 {
                what = format!("Disc {}  ·  Play disc", item.disc.number);
            }
            let what = canvas.fit(Face::Body, &what, edge - note_width - 16.0 - (line.x + 52.0));
            canvas.text_mid(line.x + 52.0, line.cy(), Face::Body, if taken { ink } else { quiet }, &what);
            y += 44.0;
        }
        y += 4.0;
    }

    let at = Rect::new(x, y, right - x, 42.0);
    let inks = panel_line(canvas, look, at, cursor == Line::Format);
    let (value, about) = if picking.extract { ("Folder", "The disc's own files, for mods") } else { ("Games on Demand", "Starts like a bought game") };
    chooser(canvas, at, inks, "Install as", value, about);
    y += 66.0;

    // Where to, and whether it fits.
    drive_line(canvas, look, model, x, right, y, "There is no drive to put it on");
    y += 22.0;
    let room = model.store_volume().and_then(|volume| store.room(volume));
    if let Some(room) = room.filter(|room| room.total > 0) {
        drive_bar(canvas, look, Rect::new(x, y, right - x, 14.0), &room);
    }
    y += 62.0;
    let count = picking.chosen().count();
    let download: u64 = picking.chosen().filter_map(|item| store.titles.get(item.disc.title as usize)).map(|title| title.size).sum();
    let (colour, words) = match room {
        _ if count == 0 => (look.dim, String::new()),
        Some(room) if !room.allows() => (look.red, format!("Not enough room: {} more must be free", size_text(room.short()))),
        Some(room) if room.have > 0 => (look.good, format!("Carries on from before: {} is here already", size_text(room.have.min(download)))),
        _ => match store.pace() {
            Some(pace) => (look.dim, format!("{} to download, {} at {}/s", size_text(download), roughly((download as f32 / pace) as u64), size_text(pace as u64))),
            None => (look.dim, format!("{} to download: it can be stopped and carried on", size_text(download))),
        },
    };
    note(canvas, x, right, y, colour, &words);

    let button = Rect::new(x, card.bottom() - 70.0, right - x, 48.0);
    let words = match picking.nothing() {
        Some(why) => why.to_string(),
        None if store.account.is_none() => "Sign in to download".to_string(),
        None if count > 1 => format!("Download {count} discs"),
        None => "Download".to_string(),
    };
    let ready = picking.nothing().is_none() && room.is_some_and(|room| store.account.is_none() || room.allows());
    let (fill, ink) = if ready { (look.accent, look.on_accent) } else { (look.plain, look.dim) };
    let on = cursor == Line::Download;
    if on {
        canvas.round_rect(button.inset(-4.0), 28.0, look.edge);
    }
    button_with(canvas, button, fill, ink, on.then_some(('A', GREEN)), Face::Body, &words);
    legend(canvas, 240.0, 684.0, Color::WHITE, &[(Key::A, "Select"), (Key::Start, "Download now"), (Key::X, "Drive"), (Key::B, "Cancel")]);
}

fn field_line(canvas: &mut Canvas, look: &Look, at: Rect, chosen: bool, label: &str, value: &str, placeholder: &str) {
    canvas.text_mid(at.x + 4.0, at.y - 18.0, Face::Label, if chosen { look.ink } else { look.dim }, label);
    if chosen {
        canvas.round_rect(at.inset(-3.0), look.radius + 2.0, look.edge);
        canvas.round_rect(at, look.radius, look.chosen[1]);
    } else {
        canvas.round_rect(at, look.radius, look.well);
    }
    let (ink, quiet) = if chosen { (look.on_chosen, look.on_chosen_dim) } else { (look.ink, look.dim) };
    let (words, ink) = if value.is_empty() { (placeholder.to_string(), quiet) } else { (value.to_string(), ink) };
    // The end of what is long shows.
    let mut shown = words.as_str();
    while canvas.measure(Face::Body, shown) > at.w - 36.0 && !value.is_empty() {
        let mut rest = shown.chars();
        rest.next();
        shown = rest.as_str();
    }
    canvas.text_mid(at.x + 18.0, at.cy(), Face::Body, ink, shown);
}

fn form_view(canvas: &mut Canvas, model: &Model, look: &Look, form: &Form) {
    let card = sheet(canvas, look, 720.0, 516.0, Kind::Other);
    let middle = card.cx();
    canvas.circle(middle, card.y + 56.0, 30.0, look.fill);
    canvas.icon(Icon::Person, middle, card.y + 56.0, 36.0, if look.fill.r + look.fill.g + look.fill.b > 2.6 { Color::rgb(0x0b0d12) } else { Color::WHITE });
    canvas.text_mid_center(middle, card.y + 110.0, Face::Heading, look.ink, "Sign in to the Internet Archive");
    canvas.text_mid_center(middle, card.y + 146.0, Face::Small, look.dim, "Its games need an account. Your password is sent once, safely, and is never saved.");
    let width = 560.0;
    let left = middle - width / 2.0;
    field_line(canvas, look, Rect::new(left, card.y + 200.0, width, 48.0), form.at == 0, "Email", &form.email, "Press A to type your email");
    let dots = "\u{2022}".repeat(form.password.chars().count());
    field_line(canvas, look, Rect::new(left, card.y + 292.0, width, 48.0), form.at == 1, "Password", &dots, "Press A to type your password");
    let button = Rect::new(left, card.y + 372.0, width, 50.0);
    let on = form.at == 2;
    if on {
        canvas.round_rect(button.inset(-4.0), 29.0, look.edge);
    }
    let fill = if on { look.accent } else { look.plain };
    let ink = if form.busy { look.dim } else if on { look.on_accent } else { look.ink };
    button_with(canvas, button, fill, ink, None, Face::Body, if form.busy { "Signing in…" } else { "Sign in" });
    let under = card.y + 450.0;
    if let Some(error) = &form.error {
        let error = canvas.fit(Face::Body, error, card.w - 40.0);
        canvas.text_mid_center(middle, under, Face::Body, look.red, &error);
    } else if form.busy {
        canvas.text_mid_center(middle, under, Face::Small, look.dim, "This takes a few seconds on the console");
    }
    let asked = model.store.pick.as_ref().and_then(|pick| model.store.sets.get(pick.set)).map(|set| &*set.name).or_else(|| model.store.offer.as_ref().map(|offer| &*offer.title.name));
    if let Some(asked) = asked {
        let name = canvas.fit(Face::Small, &format!("Then you can download {asked}"), card.w - 60.0);
        canvas.text_mid_center(middle, card.y + 486.0, Face::Small, look.dim, &name);
    }
}

/// The pages' names along the top, and the drive on the right.
fn header(canvas: &mut Canvas, model: &Model, look: &Look) {
    let store = &model.store;
    const MIDDLE: f32 = 54.0;
    let x = look.content.x;
    canvas.text_mid(x, MIDDLE, Face::Heading, Color::WHITE, "Store");
    let mut x = x + canvas.measure(Face::Heading, "Store") + 30.0;
    for page in Page::ALL {
        let width = canvas.measure(Face::Body, page.name()) + 30.0;
        let at = Rect::new(x, MIDDLE - 19.0, width, 38.0);
        let on = page == store.page;
        let ink = if on { Color::WHITE } else { Color::WHITE.alpha(0.66) };
        match look.theme {
            ThemeKind::Nxe => {
                canvas.text_mid_center(at.cx(), MIDDLE, Face::Body, ink, page.name());
                if on {
                    canvas.rect(Rect::new(at.x + 12.0, at.bottom() - 1.0, at.w - 24.0, 3.0), look.fill);
                }
            }
            ThemeKind::Blades | ThemeKind::Prism | ThemeKind::Coverflow => {
                if on {
                    canvas.round_gradient(at, 19.0, look.chosen[0], look.chosen[1]);
                }
                canvas.text_mid_center(at.cx(), MIDDLE, Face::Body, if on { look.on_chosen } else { ink }, page.name());
            }
        }
        x += width + 2.0;
    }

    let right = look.content.right();
    let (icon, name, free, _) = drive(model);
    let words = if free.is_empty() { name } else { free };
    let words = canvas.fit(Face::Small, &words, 150.0);
    let wide = canvas.text_mid_right(right, MIDDLE, Face::Small, Color::WHITE, &words);
    canvas.icon(icon, right - wide - 16.0, MIDDLE, 20.0, Color::WHITE);
    let search = Rect::new(right - wide - 44.0 - 112.0, MIDDLE - 17.0, 112.0, 34.0);
    if search.x > x + 8.0 {
        canvas.round_rect(search, 17.0, Color::WHITE.alpha(0.12));
        button_badge(canvas, search.x + 18.0, MIDDLE, 11.0, 'Y', Color::rgb(0xe0a40c), Color::WHITE);
        canvas.text_mid(search.x + 36.0, MIDDLE, Face::Small, Color::WHITE, "Search");
    }
}

/// Over a list: whose it is.
fn list_name(canvas: &mut Canvas, store: &store::Store, look: &Look, lines: Lines) {
    let name = |product: u32| store.shop.products.get(product as usize).map_or("", |found| found.name.as_str());
    let (name, what) = match lines {
        Lines::Addons(product) => (name(product).to_string(), "Add-ons"),
        Lines::Loose => ("Other add-ons".to_string(), "For games not in the list"),
        Lines::Search => (format!("\"{}\"", store.query), "Search"),
    };
    let x = look.list.x + 4.0;
    let y = look.list.y - 26.0;
    let what = format!("{what}  ·  {}", store.shown.len());
    let after = canvas.measure(Face::Small, &what) + 16.0;
    let name = canvas.fit(Face::Heading, &name, look.list.w - after - 8.0);
    let wide = canvas.text_mid(x, y, Face::Heading, look.ink, &name);
    canvas.text_mid(x + wide + 16.0, y + 2.0, Face::Small, look.dim, &what);
}

/// The row of button hints.
fn hints(canvas: &mut Canvas, look: &Look, keys: &[(Key, &str)]) {
    legend(canvas, look.content.x, 690.0, Color::WHITE, keys);
}

pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model) {
    let look = look(model);
    let store = &model.store;
    match look.theme {
        ThemeKind::Nxe => nxe::backdrop(canvas, model, &look),
        ThemeKind::Blades => blades::backdrop(canvas, model, &look),
        ThemeKind::Prism | ThemeKind::Coverflow => modern::backdrop(canvas, model, &look),
    }
    if let Some(form) = &store.form {
        form_view(canvas, model, &look, form);
        let keys: &[(Key, &str)] = if form.busy { &[] } else { &[(Key::A, "Type"), (Key::Start, "Sign in"), (Key::B, "Cancel")] };
        legend(canvas, 280.0, 690.0, Color::WHITE, keys);
        return;
    }
    if let &View::Shot { product, at } = store.view() {
        game::screenshot(canvas, art, store, product, at);
        legend(canvas, 64.0, 694.0, Color::WHITE, &[(Key::Bumpers, ""), (Key::B, "Back")]);
        return;
    }
    if let View::Game(game) = store.view() {
        game::wallpaper(canvas, art, store, &look, game.product);
    }
    header(canvas, model, &look);
    let message = nothing(store);
    if let Some((what, more)) = &message {
        let middle = look.content.cx();
        let y = look.content.y;
        canvas.icon(Icon::Gamepad, middle, y + 168.0, 72.0, look.ink.alpha(0.18));
        canvas.text_mid_center(middle, y + 240.0, Face::Heading, look.ink, what);
        let more = canvas.fit(Face::Body, more, look.content.w - 40.0);
        canvas.text_mid_center(middle, y + 280.0, Face::Body, look.dim, &more);
    }
    let account = if store.account.is_some() { "Account" } else { "Sign in" };
    let mut keys = vec![(Key::A, "Open"), (Key::Bumpers, "Page"), (Key::Y, "Search")];
    if message.is_none() {
        match store.view() {
            View::Front(front) => front::draw(canvas, art, store, &look, front),
            View::Grid(grid) => {
                grid::draw(canvas, art, store, &look, grid);
                if grid.of == store::GridOf::Homebrew {
                    keys[0] = (Key::A, "Install");
                }
                keys.push((Key::Triggers, "Jump"));
                if matches!(grid.of, store::GridOf::Aisle(_) | store::GridOf::Collection(_)) {
                    keys.push((Key::X, "Sort"));
                }
            }
            View::Game(game) => {
                game::draw(canvas, art, store, &look, game);
                keys = vec![(Key::A, "Select"), (Key::Bumpers, "Page")];
            }
            View::List(lines) => {
                list_name(canvas, store, &look, *lines);
                list(canvas, art, model, &look);
                details(canvas, art, model, &look);
                scrollbar(canvas, &look, store, look.list.right() + 10.0);
                keys = vec![(Key::A, "Get"), (Key::Y, "Search"), (Key::Triggers, "Jump"), (Key::X, "Drive")];
            }
            View::Shot { .. } => {}
        }
    }
    dock(canvas, model, &look);
    if let Some(picking) = &store.pick {
        game_sheet(canvas, model, &look, picking);
        return;
    }
    keys.push((Key::Start, account));
    if store.stoppable() {
        keys.push((Key::Back, "Stop"));
    }
    keys.push((Key::B, "Back"));
    hints(canvas, &look, &keys);
    offer(canvas, model, &look);
}

/// The walls of the NXE's Marketplace channel.
pub(super) fn market_room(canvas: &mut Canvas, model: &Model) {
    nxe::walls(canvas, model);
}

/// One card of the NXE's Marketplace channel, its reflection from `axis`.
pub(super) fn market_card(canvas: &mut Canvas, store: &store::Store, rect: Rect, s: f32, axis: f32, page: Page) {
    if let Some((_, icon, _, about, _)) = choices(store).into_iter().find(|choice| choice.0 == page) {
        canvas.mirrored(axis, 76.0 * s, 0.24, |canvas| nxe::card(canvas, rect, s, page, icon, None));
        nxe::card(canvas, rect, s, page, icon, Some(about));
    }
}

/// How much there is on one of the Marketplace's pages, in words.
pub(super) fn market_count(store: &store::Store, page: Page) -> String {
    choices(store).into_iter().find(|choice| choice.0 == page).map_or_else(String::new, |choice| choice.4)
}

/// The card at the top of the Marketplace's blade: whose account, and what the
/// drive has room for.
pub(super) fn market_card_blade(canvas: &mut Canvas, model: &Model, card: Rect, ink: Color) {
    let store = &model.store;
    canvas.round_gradient(card, 14.0, Color::WHITE.alpha(0.55), Color::WHITE.alpha(0.30));
    canvas.round_frame(card, 14.0, 2.0, Color::WHITE.alpha(0.60));
    let strip = Rect::new(card.x + 2.0, card.y + 2.0, card.w - 4.0, 36.0);
    canvas.smooth_corners(strip, [12.0, 12.0, 0.0, 0.0], Color::WHITE.alpha(0.30), Color::WHITE.alpha(0.18));
    let name = store.account.as_ref().map_or("Not signed in", |account| account.name.as_str());
    let name = canvas.fit(Face::Body, name, card.w - 30.0);
    canvas.text_mid(card.x + 14.0, strip.cy(), Face::Body, ink, &name);
    let picture = Rect::new(card.x + 15.0, card.y + 50.0, 78.0, 78.0);
    canvas.rect(picture.inset(-3.0), Color::rgb(0x8a4a30).alpha(0.8));
    canvas.rect(picture, Color::BLACK);
    canvas.icon(Icon::Person, picture.cx(), picture.cy() + 3.0, 70.0, Color::WHITE.alpha(0.75));
    let (_, drive_name, free, used) = drive(model);
    let downloads = store.waiting() + usize::from(store.active.is_some());
    let x = card.x + 108.0;
    for (row, (label, value)) in [("Drive", drive_name), ("Free space", free.trim_end_matches(" free").to_string()), ("Downloads", downloads.to_string())].into_iter().enumerate() {
        let y = card.y + 56.0 + row as f32 * 29.0;
        canvas.text_mid(x, y, Face::Body, ink, label);
        canvas.text_mid_right(card.right() - 18.0, y, Face::Body, ink, &value);
    }
    if let Some(used) = used {
        bar(canvas, Rect::new(x, card.bottom() - 9.0, card.right() - 18.0 - x, 4.0), used, Color::BLACK.alpha(0.18), ink.alpha(0.55));
    }
}

/// A download shown on the screens it is not otherwise on.
pub fn card(canvas: &mut Canvas, model: &Model) {
    let Some(active) = &model.store.active else { return };
    if matches!(model.overlays.last(), Some(Overlay::Store)) || model.overlays.iter().any(|o| matches!(o, Overlay::Page(_))) {
        return;
    }
    // The library that is showing says it all itself, if it has the game.
    let listed = |at: usize| model.games[at].coming.as_ref().is_some_and(|coming| coming.files.iter().any(|file| *file == active.title.file));
    if model.overlays.is_empty() && super::library(model).into_iter().any(listed) {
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
    let tall = if active.beside.is_some() { 20.0 } else { 0.0 };
    let rect = card_place(model, middle + tall / 2.0, 52.0 + tall);
    canvas.shadow(rect.offset(0.0, 6.0), 12.0, 18.0, 0.45);
    canvas.round_rect(rect, 12.0, Color::rgb(0x262b31).alpha(0.96));
    let percent = format!("{}%", (active.fraction() * 100.0) as u32);
    let room = rect.w - 52.0 - canvas.measure(Face::Small, &percent);
    let name = canvas.fit(Face::Small, &format!("{} {}", doing(active), active.name()), room);
    canvas.text(rect.x + 18.0, rect.y + 9.0, Face::Small, Color::WHITE, &name);
    canvas.text_right(rect.right() - 18.0, rect.y + 9.0, Face::Small, Color::WHITE, &percent);
    if let (Some(beside), Some(fraction)) = (active.beside, active.beside_fraction()) {
        let verb = if beside.unpacking { "Unpacking" } else { "Converting" };
        let line = format!("{verb} as it comes  ·  {}%", (fraction * 100.0) as u32);
        canvas.text(rect.x + 18.0, rect.y + 29.0, Face::Small, Color::WHITE.alpha(0.65), &line);
    }
    download_bar(canvas, Rect::new(rect.x + 18.0, rect.bottom() - 14.0, rect.w - 36.0, 6.0), active, Color::WHITE.alpha(0.18), palette.light);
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
