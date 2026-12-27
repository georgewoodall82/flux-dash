//! The screen for getting games, and the card that shows a download while
//! something else is on the screen.

use super::{Key, Palette, Skin, bar, card_place, colours, legend, row, size_text, skin, window};
use crate::app::{Model, Overlay};
use crate::archive::{Kind, Section};
use crate::assets::{Face, Icon};
use crate::canvas::{Canvas, Color, Rect};
use crate::store::{self, Active, Form, Listing, Phase};

const GREEN: u32 = 0x5ba313;
const RED: u32 = 0xc8321e;

fn icon_of(kind: Kind) -> Icon {
    match kind {
        Kind::Arcade => Icon::Arcade,
        Kind::Disc => Icon::Disc,
        Kind::App => Icon::Grid,
        Kind::AddOn => Icon::File,
        Kind::Update => Icon::Refresh,
        Kind::Indie | Kind::Other => Icon::Gamepad,
    }
}

/// "1:05", "1:02:03".
fn clock(seconds: u32) -> String {
    if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

/// A small label on a rounded background, ending at `right`, and how far left
/// it reaches.
fn pill(canvas: &mut Canvas, right: f32, middle: f32, colour: Color, text: &str) -> f32 {
    let width = canvas.measure(Face::Label, text) + 20.0;
    let at = Rect::new(right - width, middle - 12.0, width, 24.0);
    canvas.round_rect(at, 12.0, colour);
    canvas.text_center(at.cx(), at.y + 3.0, Face::Label, Color::WHITE, text);
    at.x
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
    parts.join("  ·  ")
}

fn doing(active: &Active) -> &'static str {
    match active.phase {
        Phase::Starting => "Starting",
        Phase::Downloading => "Downloading",
        Phase::Unpacking => "Unpacking",
    }
}

fn tabs(canvas: &mut Canvas, model: &Model, rect: Rect, palette: Palette, skin: Skin) {
    let mut x = rect.x + 22.0;
    for section in Section::ALL {
        let name = section.name();
        let width = canvas.measure(Face::Body, name) + 32.0;
        let tab = Rect::new(x, rect.y + 78.0, width, 38.0);
        let chosen = section == model.store.section;
        let ink = if chosen { row(canvas, tab, true, palette, skin).0 } else { skin.dim };
        canvas.text_center(tab.cx(), tab.y + 7.0, Face::Body, ink, name);
        x += width + 6.0;
    }
    // Who is signed in.
    let (icon_ink, words) = match &model.store.account {
        Some(account) => (skin.ink, account.name.clone()),
        None => (skin.dim, "Not signed in".to_string()),
    };
    let words = canvas.fit(Face::Small, &words, 250.0);
    let wide = canvas.measure(Face::Small, &words);
    canvas.text_right(rect.right() - 26.0, rect.y + 87.0, Face::Small, icon_ink, &words);
    canvas.icon(Icon::Person, rect.right() - 26.0 - wide - 20.0, rect.y + 97.0, 22.0, icon_ink);
}

fn search_line(canvas: &mut Canvas, model: &Model, rect: Rect, skin: Skin) {
    let store = &model.store;
    let field = Rect::new(rect.x + 22.0, rect.y + 126.0, 460.0, 38.0);
    canvas.round_rect(field, 8.0, skin.well);
    if store.query.is_empty() {
        canvas.text(field.x + 14.0, field.y + 7.0, Face::Body, skin.dim, "Press Y to search");
    } else {
        let shown = canvas.fit(Face::Body, &store.query, field.w - 28.0);
        canvas.text(field.x + 14.0, field.y + 7.0, Face::Body, skin.ink, &shown);
    }
    let count = match (store.shown.len(), store.titles.len()) {
        (_, 0) => String::new(),
        (shown, total) if shown == total => format!("{total} titles"),
        (shown, total) => format!("{shown} of {total}"),
    };
    canvas.text_right(rect.right() - 26.0, rect.y + 134.0, Face::Small, skin.dim, &count);
}

fn list(canvas: &mut Canvas, model: &Model, rect: Rect, palette: Palette, skin: Skin) {
    let store = &model.store;
    let top = rect.y + 178.0;
    let said = match &store.listing {
        Listing::Idle | Listing::Loading if store.titles.is_empty() => Some("Fetching the list from the Internet Archive…".to_string()),
        Listing::Failed(why) if store.titles.is_empty() => Some(format!("The list could not be had: {why}")),
        _ if store.shown.is_empty() && store.query.is_empty() => Some("Nothing in this part of the list".to_string()),
        _ if store.shown.is_empty() => Some(format!("Nothing is called \"{}\"", store.query)),
        _ => None,
    };
    if let Some(said) = said {
        let said = canvas.fit(Face::Body, &said, rect.w - 80.0);
        canvas.text_center(rect.cx(), top + 130.0, Face::Body, skin.dim, &said);
        return;
    }
    for (place, &index) in store.shown.iter().enumerate().skip(store.first).take(store::ROWS) {
        let Some(title) = store.titles.get(index) else { continue };
        let line = Rect::new(rect.x + 14.0, top + (place - store.first) as f32 * 42.0, rect.w - 44.0, 40.0);
        let (ink, ink_dim) = row(canvas, line, place == store.at, palette, skin);
        canvas.icon(icon_of(title.kind), line.x + 26.0, line.cy(), 24.0, ink);
        // From the right: the size, then what state it is in.
        canvas.text_right(line.right() - 16.0, line.y + 9.0, Face::Small, ink_dim, &size_text(title.size));
        let mut edge = line.right() - 110.0;
        let active = store.active.as_ref().filter(|a| a.title.file == title.file);
        if store.is_installed(title) {
            edge = pill(canvas, edge, line.cy(), Color::rgb(GREEN), "INSTALLED") - 10.0;
        } else if let Some(active) = active {
            let text = if active.phase == Phase::Unpacking { "UNPACKING".to_string() } else { format!("{}%", (active.fraction() * 100.0) as u32) };
            edge = pill(canvas, edge, line.cy(), palette.base, &text) - 10.0;
        } else if store.is_queued(title) {
            edge = pill(canvas, edge, line.cy(), Color::rgb(0x6c737b), "WAITING") - 10.0;
        }
        let kind = title.kind.name();
        canvas.text_right(edge, line.y + 9.0, Face::Small, ink_dim, kind);
        let room = edge - canvas.measure(Face::Small, kind) - 24.0 - (line.x + 54.0);
        let name = canvas.fit(Face::Body, &title.name, room);
        canvas.text(line.x + 54.0, line.y + 6.0, Face::Body, ink, &name);
    }
    if store.shown.len() > store::ROWS {
        let track = Rect::new(rect.right() - 20.0, top, 6.0, store::ROWS as f32 * 42.0 - 2.0);
        canvas.round_rect(track, 3.0, skin.ink.alpha(0.12));
        let total = store.shown.len() as f32;
        let thumb = Rect::new(track.x, track.y + track.h * store.first as f32 / total, 6.0, (track.h * store::ROWS as f32 / total).max(14.0));
        canvas.round_rect(thumb, 3.0, palette.base);
    }
}

/// Under the list: the download under way, or where games go.
fn panel(canvas: &mut Canvas, model: &Model, rect: Rect, palette: Palette, skin: Skin) {
    let store = &model.store;
    let area = Rect::new(rect.x + 22.0, rect.y + 530.0, rect.w - 44.0, 74.0);
    if let Some(active) = &store.active {
        canvas.round_rect(area, 10.0, skin.well);
        let percent = format!("{}%", (active.fraction() * 100.0) as u32);
        let name = canvas.fit(Face::Body, &format!("{} {}", doing(active), active.title.name), area.w - 110.0);
        canvas.text(area.x + 16.0, area.y + 6.0, Face::Body, skin.ink, &name);
        canvas.text_right(area.right() - 16.0, area.y + 6.0, Face::Body, skin.ink, &percent);
        bar(canvas, Rect::new(area.x + 16.0, area.y + 34.0, area.w - 32.0, 8.0), active.fraction(), skin.ink.alpha(0.14), palette.base);
        let line = canvas.fit(Face::Small, &format!("{}  ·  to {}", progress_line(active, store.waiting()), active.drive), area.w - 32.0);
        canvas.text(area.x + 16.0, area.y + 46.0, Face::Small, skin.dim, &line);
        return;
    }
    if let Some((name, why)) = &store.trouble {
        let text = canvas.fit(Face::Small, &format!("{name}: {why}"), area.w - 44.0);
        canvas.icon(Icon::Info, area.x + 12.0, area.y + 14.0, 20.0, Color::rgb(RED));
        canvas.text(area.x + 32.0, area.y + 5.0, Face::Small, Color::rgb(RED), &text);
    }
    let drive = match model.store_volume() {
        Some(volume) if volume.total > 0 => format!("Games go to {}  ·  {} free of {}", volume.name, size_text(volume.free), size_text(volume.total)),
        Some(volume) => format!("Games go to {}", volume.name),
        None => "There is no drive to put games on".to_string(),
    };
    canvas.icon(Icon::Hdd, area.x + 12.0, area.y + 44.0, 20.0, skin.dim);
    canvas.text(area.x + 32.0, area.y + 35.0, Face::Small, skin.dim, &drive);
}

fn field_line(canvas: &mut Canvas, at: Rect, chosen: bool, label: &str, value: &str, placeholder: &str, palette: Palette, skin: Skin) {
    canvas.text(at.x, at.y - 24.0, Face::Small, skin.dim, label);
    if chosen {
        canvas.round_rect(Rect::new(at.x - 4.0, at.y - 4.0, at.w + 8.0, at.h + 8.0), 11.0, palette.base);
    }
    canvas.round_rect(at, 8.0, skin.well);
    let (words, ink) = if value.is_empty() { (placeholder.to_string(), skin.dim) } else { (value.to_string(), skin.ink) };
    // The end of what is long shows.
    let mut shown = words.as_str();
    while canvas.measure(Face::Body, shown) > at.w - 28.0 && !value.is_empty() {
        let mut rest = shown.chars();
        rest.next();
        shown = rest.as_str();
    }
    canvas.text(at.x + 14.0, at.y + 9.0, Face::Body, ink, shown);
}

fn form_view(canvas: &mut Canvas, form: &Form, rect: Rect, palette: Palette, skin: Skin) {
    let middle = rect.cx();
    canvas.text_center(middle, rect.y + 92.0, Face::Heading, skin.ink, "Sign in to the Internet Archive");
    canvas.text_center(middle, rect.y + 132.0, Face::Small, skin.dim, "These games are kept behind an account. Your password is sent once, safely, and is never saved.");
    let width = 560.0;
    let left = middle - width / 2.0;
    field_line(canvas, Rect::new(left, rect.y + 198.0, width, 44.0), form.at == 0, "Email", &form.email, "Press A to type your email", palette, skin);
    let dots = "\u{2022}".repeat(form.password.chars().count());
    field_line(canvas, Rect::new(left, rect.y + 288.0, width, 44.0), form.at == 1, "Password", &dots, "Press A to type your password", palette, skin);
    let button = Rect::new(left, rect.y + 364.0, width, 48.0);
    if form.at == 2 {
        let (ink, _) = row(canvas, button, true, palette, skin);
        canvas.text_center(button.cx(), button.y + 10.0, Face::Body, ink, if form.busy { "Signing in…" } else { "Sign in" });
    } else {
        canvas.round_rect(button, 10.0, skin.well);
        canvas.text_center(button.cx(), button.y + 10.0, Face::Body, if form.busy { skin.dim } else { skin.ink }, if form.busy { "Signing in…" } else { "Sign in" });
    }
    if let Some(error) = &form.error {
        let error = canvas.fit(Face::Body, error, width + 80.0);
        canvas.text_center(middle, rect.y + 432.0, Face::Body, Color::rgb(RED), &error);
    } else if form.busy {
        canvas.text_center(middle, rect.y + 432.0, Face::Small, skin.dim, "This takes a few seconds on the console");
    }
    if let Some(title) = &form.pending {
        let name = canvas.fit(Face::Small, &format!("Then {} is downloaded", title.name), width + 80.0);
        canvas.text_center(middle, rect.y + 470.0, Face::Small, skin.dim, &name);
    }
}

pub fn draw(canvas: &mut Canvas, model: &Model) {
    let (palette, skin) = (colours(model), skin(model));
    let store = &model.store;
    let rect = Rect::new(60.0, 36.0, 1160.0, 648.0);
    window(canvas, rect, "Get Games", palette, skin);
    canvas.text_right(rect.right() - 28.0, rect.y + 24.0, Face::Small, Color::WHITE.alpha(0.88), "Internet Archive  ·  Xbox 360 Digital");
    if let Some(form) = &store.form {
        form_view(canvas, form, rect, palette, skin);
        let hints: &[(Key, &str)] = if form.busy { &[] } else { &[(Key::A, "Type"), (Key::Start, "Sign in"), (Key::B, "Cancel")] };
        legend(canvas, rect.x + 28.0, rect.bottom() - 28.0, skin.ink, hints);
        return;
    }
    tabs(canvas, model, rect, palette, skin);
    search_line(canvas, model, rect, skin);
    list(canvas, model, rect, palette, skin);
    panel(canvas, model, rect, palette, skin);
    let mut hints = vec![(Key::A, "Download"), (Key::X, "Drive"), (Key::Y, "Search"), (Key::Bumpers, "Section"), (Key::Start, if store.account.is_some() { "Account" } else { "Sign in" })];
    if store.active.is_some() || store.waiting() > 0 {
        hints.push((Key::Back, "Stop"));
    }
    hints.push((Key::B, "Back"));
    legend(canvas, rect.x + 28.0, rect.bottom() - 28.0, skin.ink, &hints);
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
    let name = canvas.fit(Face::Small, &format!("{} {}", doing(active), active.title.name), room);
    canvas.text(rect.x + 18.0, rect.y + 9.0, Face::Small, Color::WHITE, &name);
    canvas.text_right(rect.right() - 18.0, rect.y + 9.0, Face::Small, Color::WHITE, &percent);
    bar(canvas, Rect::new(rect.x + 18.0, rect.bottom() - 14.0, rect.w - 36.0, 6.0), active.fraction(), Color::WHITE.alpha(0.18), palette.light);
}
