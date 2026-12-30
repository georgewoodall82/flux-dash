//! What is asked before a download, laid out as a page of the store: the
//! game's tile down the left with the drive under it, and on the right its name
//! and what there is to choose.

use super::{GREEN, Look, badge, button_badge, button_with, by_line, drive, front, grid, installed_size, pill, roughly, split_name, stroke, tile, tint, where_to};
use crate::app::Model;
use crate::archive::{Kind, Title};
use crate::art::Art;
use crate::assets::Face;
use crate::canvas::{Canvas, Color, Rect};
use crate::discsets;
use crate::homebrew::Package;
use crate::pick::{self, Line, Pick, State};
use crate::store::{self, Room, Store};
use crate::theme::{Key, counted, size_text, wrap};

/// The left column: the tile's side, and the drive card's width.
const SIDE: f32 = 264.0;
/// Between the columns.
const BETWEEN: f32 = 36.0;
/// Discs in view at once, and releases in their list.
const DISCS: usize = 4;
const RELEASES: usize = 7;
/// A button at the foot of what is asked.
const BUTTON: f32 = 46.0;

/// The game that is being asked about, if the store has a page for it.
pub(super) fn about(store: &Store) -> Option<u32> {
    if let Some(picking) = &store.pick {
        return store.shop.products.iter().position(|product| product.set.is_some_and(|set| set as usize == picking.set)).map(|at| at as u32);
    }
    let offer = store.offer.as_ref()?;
    if offer.title.brew.is_some() {
        return None;
    }
    let at = store.titles.iter().position(|title| title.file == offer.title.file)? as u32;
    store.shop.by_file(at).or_else(|| store.shop.owner(at))
}

/// The page for whatever is asked, and the buttons that answer it.
pub(super) fn draw<'a>(canvas: &mut Canvas, art: &mut Art, model: &'a Model, look: &Look) -> Vec<(Key, &'a str)> {
    let store = &model.store;
    let product = about(store);
    if let Some(picking) = &store.pick {
        side(canvas, art, model, look, product, None, Kind::Image);
        return match picking.choosing {
            Some(at) => {
                releases(canvas, model, look, picking, at);
                vec![(Key::A, "Choose"), (Key::B, "Back")]
            }
            None => {
                choices(canvas, model, look, picking, product);
                vec![(Key::A, "Select"), (Key::Start, "Download now"), (Key::X, "Drive"), (Key::B, "Cancel")]
            }
        };
    }
    let Some(offer) = &store.offer else { return Vec::new() };
    side(canvas, art, model, look, product, Some(&offer.title), offer.title.kind);
    match &offer.title.brew {
        Some(package) => install(canvas, model, look, offer, package),
        None => download(canvas, model, look, offer, product),
    }
    vec![(Key::X, "Drive"), (Key::B, "Cancel")]
}

/// Where the right column starts and ends.
fn column(look: &Look) -> (f32, f32) {
    (look.content.x + SIDE + BETWEEN, look.content.right())
}

/// The tile, and under it the drive and what this would take of it.
fn side(canvas: &mut Canvas, art: &mut Art, model: &Model, look: &Look, product: Option<u32>, title: Option<&Title>, kind: Kind) {
    let store = &model.store;
    let at = Rect::new(look.content.x, look.content.y + 6.0, SIDE, SIDE);
    canvas.shadow(at.offset(0.0, 10.0), 6.0, 26.0, 0.55);
    match (product, title) {
        (Some(product), _) => tile::game(canvas, art, store, product, at),
        (None, Some(title)) if title.brew.is_some() => grid::package(canvas, store, title, at),
        _ => badge(canvas, at, kind),
    }
    let under = at.bottom() + 16.0;
    let card = Rect::new(at.x, under, SIDE, look.content.bottom() - 6.0 - under);
    let usb_only = title.is_some_and(|title| title.brew.is_some());
    drive_card(canvas, model, look, card, if usb_only { "It only works from a USB drive: plug one in" } else { "There is no drive to put it on" });
}

/// The drive picked, what is free on it, and as a bar what is on it, what this
/// would add and what would be left.
fn drive_card(canvas: &mut Canvas, model: &Model, look: &Look, card: Rect, missing: &str) {
    canvas.round_rect(card, look.radius, look.well);
    let (x, right) = (card.x + 18.0, card.right() - 18.0);
    let Some(volume) = model.store_volume() else {
        for (n, line) in wrap(canvas, Face::Small, missing, right - x, 3).iter().enumerate() {
            canvas.text_mid(x, card.y + 26.0 + n as f32 * 22.0, Face::Small, look.red, line);
        }
        return;
    };
    let (icon, name, ..) = drive(model);
    canvas.icon(icon, x + 11.0, card.y + 25.0, 22.0, look.ink);
    let name = canvas.fit(Face::Body, &name, right - x - 32.0);
    canvas.text_mid(x + 32.0, card.y + 25.0, Face::Body, look.ink, &name);
    if volume.total > 0 {
        let free = canvas.fit(Face::Small, &format!("{} free of {}", size_text(volume.free), size_text(volume.total)), right - x);
        canvas.text_mid(x, card.y + 51.0, Face::Small, look.dim, &free);
    }
    if let Some(room) = model.store.room(volume).filter(|room| room.total > 0) {
        bar(canvas, look, Rect::new(x, card.y + 68.0, right - x, 12.0), &room);
    }
    if model.store_drives().len() > 1 {
        let cy = card.bottom() - 20.0;
        button_badge(canvas, x + 11.0, cy, 11.0, 'X', Color::rgb(0x1464c8), Color::WHITE);
        canvas.text_mid(x + 32.0, cy, Face::Small, look.dim, "Change drive");
    }
}

/// The drive's bar, and under it what each colour is and how much of it.
fn bar(canvas: &mut Canvas, look: &Look, at: Rect, room: &Room) {
    let used = room.total.saturating_sub(room.free);
    let extra = room.needed().saturating_sub(room.space.installed);
    let installed = room.needed().min(room.space.installed);
    let ahead = room.reserved;
    let mine = if room.short() > 0 { look.red } else { look.fill };
    let parts = [(used, look.dim, "In use"), (ahead, look.dim.alpha(0.55), "Queued"), (installed, mine, "This download"), (extra, mine.alpha(0.40), "While installing")];
    let left = room.total.saturating_sub(used + ahead + room.needed());
    canvas.round_rect(at, at.h / 2.0, look.ink.alpha(0.12));
    let scale = at.w / room.total.max(1) as f32;
    let mut x = at.x;
    let full: f32 = parts.iter().map(|&(bytes, ..)| bytes as f32 * scale).sum();
    let last = parts.iter().rposition(|part| part.0 > 0);
    for (i, &(bytes, colour, _)) in parts.iter().enumerate() {
        let width = (bytes as f32 * scale).min(at.right() - x);
        if bytes == 0 || width < 0.5 {
            continue;
        }
        let first = if x <= at.x { at.h / 2.0 } else { 0.0 };
        let end = if x + width >= at.right() - 1.0 || (Some(i) == last && full >= at.w - 1.0) { at.h / 2.0 } else { 0.0 };
        canvas.smooth_corners(Rect::new(x, at.y, width, at.h), [first, end, end, first], colour, colour);
        x += width;
    }
    let mut y = at.bottom() + 19.0;
    let shown = parts.into_iter().filter(|part| part.0 > 0).chain([(left, look.ink.alpha(0.25), "Left")]);
    for (bytes, colour, words) in shown {
        canvas.circle(at.x + 5.0, y, 5.0, colour);
        canvas.text_mid(at.x + 18.0, y, Face::Small, look.dim, words);
        canvas.text_mid_right(at.right(), y, Face::Small, look.ink, &size_text(bytes));
        y += 22.0;
    }
}

/// The name of what is asked about, what kind of thing it is over it where
/// that needs saying, and a line under it: how far down the page it all comes.
fn head(canvas: &mut Canvas, look: &Look, over: Option<(Kind, &str)>, name: &str, under: &str) -> (f32, f32) {
    let (x, right) = column(look);
    let mut y = look.content.y + 4.0;
    if let Some((kind, over)) = over {
        canvas.text_mid(x, y + 8.0, Face::Label, tint(kind).mix(look.ink, 0.45), over);
        y += 22.0;
    }
    if canvas.measure(Face::Title, name) <= right - x {
        canvas.text_mid(x - 2.0, y + 24.0, Face::Title, look.ink, name);
        y += 54.0;
    } else {
        for line in wrap(canvas, Face::Heading, name, right - x, 2) {
            canvas.text_mid(x, y + 17.0, Face::Heading, look.ink, &line);
            y += 33.0;
        }
        y += 4.0;
    }
    let under = canvas.fit(Face::Body, under, right - x);
    let wide = canvas.text_mid(x, y + 13.0, Face::Body, look.dim, &under);
    (y + 44.0, wide)
}

/// A button of the page, as a game's page has them.
fn button(canvas: &mut Canvas, look: &Look, at: Rect, chosen: bool, ready: bool, key: Option<(char, u32)>, words: &str) {
    if chosen {
        canvas.round_rect(at.inset(-4.0), at.h / 2.0 + 4.0, look.edge);
    }
    let (fill, ink) = match (chosen, ready) {
        (true, true) => (look.accent, look.on_accent),
        (_, true) => (look.plain, look.ink),
        (_, false) => (look.plain, look.dim),
    };
    button_with(canvas, at, fill, ink, key, Face::Body, words);
}

/// Yes and no, side by side from `y`.
fn answers(canvas: &mut Canvas, look: &Look, y: f32, words: &str, ready: bool) {
    let (x, _) = column(look);
    let width = 280.0;
    button(canvas, look, Rect::new(x, y, width, BUTTON), ready, ready, Some(('A', GREEN)), words);
    button(canvas, look, Rect::new(x + width + 16.0, y, 170.0, BUTTON), false, true, Some(('B', 0xc8321e)), "Cancel");
}

/// What saying yes would do.
fn note(canvas: &mut Canvas, look: &Look, cy: f32, colour: Color, words: &str) {
    let (x, right) = column(look);
    let words = canvas.fit(Face::Small, words, right - x);
    canvas.text_mid(x, cy, Face::Small, colour, &words);
}

/// Asks before installing from the store: what it is, and where it goes.
fn install(canvas: &mut Canvas, model: &Model, look: &Look, offer: &store::Offer, package: &Package) {
    let store = &model.store;
    let title = &offer.title;
    let (x, right) = column(look);
    let (mut y, _) = head(canvas, look, Some((title.kind, &package.category.to_uppercase())), &title.name, &by_line(package));

    let lines = wrap(canvas, Face::Small, &package.about, right - x - 36.0, 8);
    if !lines.is_empty() {
        let about = Rect::new(x, y, right - x, 28.0 + lines.len() as f32 * 22.0);
        canvas.round_rect(about, look.radius, look.well);
        for (i, line) in lines.iter().enumerate() {
            canvas.text_mid(about.x + 18.0, about.y + 25.0 + i as f32 * 22.0, Face::Small, look.ink, line);
        }
        y = about.bottom() + 26.0;
    }
    note(canvas, look, y, look.dim, &format!("Installs to {}", where_to(package)));
    y += 28.0;

    let room = model.store_volume().and_then(|volume| store.room(volume));
    let installed = store.version_installed(title);
    let (colour, words) = match room {
        None => (look.dim, String::new()),
        Some(room) if !room.allows() => (look.red, format!("Not enough room: {} more must be free", size_text(room.short()))),
        _ if store.active.is_some() => (look.dim, format!("Waits its turn behind {}", counted(1 + store.waiting(), "download"))),
        _ if store.has_update(title) => (look.amber, format!("Updates {} to {}; your other files there are kept", installed.unwrap_or_default(), package.version)),
        _ if offer.there => (look.amber, "That folder is there already: files of the same name are replaced".to_string()),
        _ => (look.dim, "Downloaded from consolemods.org and unpacked for you".to_string()),
    };
    note(canvas, look, y, colour, &words);

    let words = if store.active.is_some() {
        "Add to the list"
    } else if store.has_update(title) {
        "Update"
    } else {
        "Install"
    };
    answers(canvas, look, y + 28.0, words, room.is_some_and(|room| room.allows()));
}

/// Asks before a download of one file: what it takes.
fn download(canvas: &mut Canvas, model: &Model, look: &Look, offer: &store::Offer, product: Option<u32>) {
    let store = &model.store;
    let title = &offer.title;
    let (x, right) = column(look);
    let (name, tags) = split_name(&title.name);
    // An add-on says which game it is for.
    let game = product.filter(|_| matches!(title.kind, Kind::AddOn | Kind::Update)).map(|product| format!("For {}", store.shop.products[product as usize].name));
    let under = game.into_iter().chain(tags.map(str::to_string)).collect::<Vec<_>>().join("  ·  ");
    let (mut y, _) = head(canvas, look, Some((title.kind, &title.kind.name().to_uppercase())), name, &under);

    let tiles = [("DOWNLOAD", size_text(title.size)), ("STAYS ON THE DRIVE", installed_size(title, false)), ("NEEDED TO INSTALL", size_text(title.space(false).peak))];
    let width = (right - x - 24.0) / 3.0;
    for (i, (label, value)) in tiles.iter().enumerate() {
        let at = Rect::new(x + i as f32 * (width + 12.0), y, width, 78.0);
        canvas.round_rect(at, look.radius, look.well);
        canvas.text_mid_center(at.cx(), at.y + 23.0, Face::Label, look.dim, label);
        canvas.text_mid_center(at.cx(), at.y + 53.0, Face::Heading, look.ink, value);
    }
    y += 112.0;

    let room = model.store_volume().and_then(|volume| store.room(volume));
    let (colour, words) = match room {
        // Said already, under the tile.
        None => (look.dim, String::new()),
        Some(room) if !room.allows() => (look.red, format!("Not enough room: {} more must be free", size_text(room.short()))),
        Some(room) if room.short() > 0 => (look.amber, "Room is tight, but what was downloaded before is still here".to_string()),
        Some(room) if room.have > 0 => (look.good, format!("Carries on from before: {} is here already", size_text(room.have.min(title.size)))),
        _ if store.active.is_some() => (look.dim, format!("Waits its turn behind {}", counted(1 + store.waiting(), "download"))),
        _ => match store.pace() {
            Some(pace) => (look.dim, format!("Downloading takes {} at {}/s, as the last one went", roughly((title.size as f32 / pace) as u64), size_text(pace as u64))),
            None => (look.dim, "You can leave this screen while it downloads".to_string()),
        },
    };
    note(canvas, look, y, colour, &words);

    let signed = store.account.is_some();
    let words = if !signed { "Sign in to download" } else if store.active.is_some() { "Add to the list" } else { "Download" };
    answers(canvas, look, y + 28.0, words, room.is_some_and(|room| !signed || room.allows()));
}

/// A line that the cursor can be on, and the colours of its words.
fn row(canvas: &mut Canvas, look: &Look, at: Rect, chosen: bool) -> (Color, Color) {
    if !chosen {
        canvas.round_rect(at, look.radius, look.well);
        return (look.ink, look.dim);
    }
    canvas.round_rect(at.inset(-3.0), look.radius + 2.0, look.edge);
    canvas.round_gradient(at, look.radius, look.chosen[0], look.chosen[1]);
    (look.on_chosen, look.on_chosen_dim)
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
fn releases(canvas: &mut Canvas, model: &Model, look: &Look, picking: &Pick, at: usize) {
    let store = &model.store;
    let Some(set) = store.sets.get(picking.set) else { return };
    let versions = store.sets.versions(set);
    let shown = versions.len().min(RELEASES);
    let first = at.saturating_sub(RELEASES - 1).min(versions.len() - shown);
    let (x, right) = column(look);
    let (mut y, _) = head(canvas, look, None, &set.name, &format!("Choose a release  ·  {} of {}", at + 1, versions.len()));
    for (i, version) in versions.iter().enumerate().skip(first).take(shown) {
        let line = Rect::new(x, y, right - x, 55.0);
        let (ink, quiet) = row(canvas, look, line, i == at);
        let named = discsets::read(&store.titles[version.title as usize].file);
        let discs: Vec<_> = store.sets.discs(version).iter().filter(|disc| disc.chosen()).collect();
        let size: u64 = discs.iter().filter_map(|disc| store.titles.get(disc.title as usize)).map(|title| title.size).sum();
        let here = discs.iter().any(|disc| store.titles.get(disc.title as usize).is_some_and(|title| store.is_installed(title)));
        let summary = format!("{}  ·  {}", counted(discs.len(), "disc"), size_text(size));
        let wide = canvas.text_mid_right(line.right() - 18.0, line.cy(), Face::Small, quiet, &summary);
        let mut edge = line.right() - 34.0 - wide;
        if here {
            edge = pill(canvas, edge, line.cy(), Color::rgb(GREEN), "INSTALLED") - 12.0;
        }
        let title = canvas.fit(Face::Body, &pick::version_name(version.edition, &named), edge - line.x - 18.0);
        canvas.text_mid(line.x + 18.0, line.cy() - 11.0, Face::Body, ink, &title);
        let speaks = canvas.fit(Face::Small, &pick::languages(&named), edge - line.x - 18.0);
        canvas.text_mid(line.x + 18.0, line.cy() + 12.0, Face::Small, quiet, &speaks);
        y += 61.0;
    }
}

/// Asks what of a game from discs to get.
fn choices(canvas: &mut Canvas, model: &Model, look: &Look, picking: &Pick, product: Option<u32>) {
    let store = &model.store;
    let Some(set) = store.sets.get(picking.set) else { return };
    let Some(version) = store.sets.versions(set).get(picking.version) else { return };
    let named = discsets::read(&store.titles[version.title as usize].file);
    let several = picking.versions > 1;
    let listed = if picking.items.len() > 1 { picking.items.len().min(DISCS) } else { 0 };
    let cursor = picking.line();
    let (x, right) = column(look);

    // The game: what its page says of it, or else which release this is.
    let speaks = pick::languages(&named);
    let made = product.map_or_else(String::new, |product| front::made(store, product));
    let which = match (several, speaks.is_empty()) {
        (true, _) => counted(picking.versions, "release"),
        (false, true) => pick::version_name(version.edition, &named),
        (false, false) => format!("{}  ·  {speaks}", pick::version_name(version.edition, &named)),
    };
    let under = if made.is_empty() || !several { which } else { made };
    let (mut y, wide) = head(canvas, look, None, &set.name, &under);
    if let Some(facts) = product.and_then(|product| store.shop.facts(product)).filter(|facts| facts.ratings > 0)
        && x + wide + 18.0 + tile::STARS <= right
    {
        tile::stars(canvas, x + wide + 18.0, y - 31.0, facts.rating, look.star, look.ink.alpha(0.18));
    }

    if several {
        let at = Rect::new(x, y, right - x, 46.0);
        let inks = row(canvas, look, at, cursor == Line::Version);
        chooser(canvas, at, inks, "Release", &pick::version_name(version.edition, &named), &speaks);
        y += 56.0;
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
            let line = Rect::new(x, y, right - x, 44.0);
            let on = cursor == Line::Disc(i);
            let (ink, quiet) = row(canvas, look, line, on);
            let box_at = Rect::new(line.x + 14.0, line.cy() - 12.0, 24.0, 24.0);
            let taken = matches!(item.state, State::Chosen | State::Installed);
            if taken {
                let fill = if item.state == State::Installed || item.disc.needed { Color::rgb(0x6b7280) } else { Color::rgb(GREEN) };
                canvas.round_rect(box_at, 7.0, fill);
                stroke(canvas, [box_at.x + 5.5, box_at.y + 12.0], [box_at.x + 10.5, box_at.y + 17.0], 3.2, Color::WHITE);
                stroke(canvas, [box_at.x + 9.5, box_at.y + 17.0], [box_at.x + 18.5, box_at.y + 7.5], 3.2, Color::WHITE);
            } else {
                canvas.round_frame(box_at, 7.0, 2.0, ink.alpha(0.45));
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
            y += 50.0;
        }
        let below = picking.items.len() - (first + listed);
        if below > 0 || first > 0 {
            let words = [(first, "above"), (below, "below")].into_iter().filter(|part| part.0 > 0).map(|(count, side)| format!("{count} more {side}")).collect::<Vec<_>>().join("  ·  ");
            canvas.text_mid_right(right, y + 2.0, Face::Small, look.dim, &words);
            y += 14.0;
        }
        y += 6.0;
    }

    let at = Rect::new(x, y, right - x, 46.0);
    let inks = row(canvas, look, at, cursor == Line::Format);
    let (value, about) = if picking.extract { ("Folder", "The disc's own files, for mods") } else { ("Games on Demand", "Starts like a bought game") };
    chooser(canvas, at, inks, "Install as", value, about);
    y += 72.0;

    // Whether it fits, and how long it will be.
    let room = model.store_volume().and_then(|volume| store.room(volume));
    let count = picking.chosen().count();
    let coming: u64 = picking.chosen().filter_map(|item| store.titles.get(item.disc.title as usize)).map(|title| title.size).sum();
    let (colour, words) = match room {
        _ if count == 0 => (look.dim, String::new()),
        Some(room) if !room.allows() => (look.red, format!("Not enough room: {} more must be free", size_text(room.short()))),
        Some(room) if room.have > 0 => (look.good, format!("Carries on from before: {} is here already", size_text(room.have.min(coming)))),
        _ => match store.pace() {
            Some(pace) => (look.dim, format!("{} to download, {} at {}/s", size_text(coming), roughly((coming as f32 / pace) as u64), size_text(pace as u64))),
            None => (look.dim, format!("{} to download: it can be stopped and carried on", size_text(coming))),
        },
    };
    note(canvas, look, y, colour, &words);

    let words = match picking.nothing() {
        Some(why) => why.to_string(),
        None if store.account.is_none() => "Sign in to download".to_string(),
        None if count > 1 => format!("Download {count} discs"),
        None => "Download".to_string(),
    };
    let ready = picking.nothing().is_none() && room.is_some_and(|room| store.account.is_none() || room.allows());
    let on = cursor == Line::Download;
    let wide = (canvas.measure(Face::Body, &words) + 110.0).max(320.0);
    button(canvas, look, Rect::new(x, y + 26.0, wide, BUTTON), on, ready, on.then_some(('A', GREEN)), &words);
}
