//! Drawing a game's page, over whichever theme it was opened from.

use super::{Key, case, colours as colours_of, legend, prism, progress, wrap};
use crate::app::{Action, Model};
use crate::art::Art;
use crate::assets::Face;
use crate::config::ThemeKind;
use crate::canvas::{Canvas, Color, Rect};
use crate::page::{self, Page};

use super::{CASE_HEIGHT, HEIGHT, WIDTH};

/// Where the case comes to rest: its middle, its height and its turn.
const REST: (f32, f32, f32, f32) = (245.0, 345.0, 480.0, 0.34);
/// The left of the words.
const LEFT: f32 = 460.0;

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `2010-07-06` as `6 July 2010`.
fn date(released: &str) -> String {
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let mut parts = released.split('-').map(|part| part.parse::<usize>().ok());
    match (parts.next().flatten(), parts.next().flatten(), parts.next().flatten()) {
        (Some(year), Some(month @ 1..=12), Some(day)) => format!("{day} {} {year}", MONTHS[month - 1]),
        _ => released.to_string(),
    }
}

/// `424088` as `424,088`.
fn grouped(mut number: u32) -> String {
    let mut groups = Vec::new();
    while number >= 1000 {
        groups.push(format!("{:03}", number % 1000));
        number /= 1000;
    }
    groups.push(number.to_string());
    groups.reverse();
    groups.join(",")
}

pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model, page: &Page) {
    let Some(game) = model.games.get(page.game) else { return };
    let colours = colours_of(model);
    let t = page.t;
    // The theme behind goes dark first, then the case arrives, then the words.
    let dark = ease(t / 0.4);
    let words = ease((t - 0.55) / 0.45);
    let night = colours.dark.mix(Color::rgb(0x05070a), 0.72);
    let everywhere = Rect::new(0.0, 0.0, WIDTH, HEIGHT);
    if model.config.theme == ThemeKind::Prism {
        prism::behind_page(canvas, art, model, page.game, dark);
    } else {
        canvas.gradient_v(everywhere, night.mix(colours.base, 0.20).alpha(dark), night.alpha(dark));
        canvas.glow(REST.0, REST.1 + 40.0, 620.0, 620.0, colours.base.alpha(0.34 * dark));
    }

    // The case: from where it was, a full turn on the way, to the left.
    let fly = ease(t / 0.75);
    let rest = Rect::centered(REST.0, REST.1, REST.2 / CASE_HEIGHT, REST.2);
    let (from, turned) = canvas.focused.unwrap_or((Rect::centered(rest.cx(), rest.cy(), rest.w * 0.8, rest.h * 0.8), REST.3));
    let lerp = |a: f32, b: f32| a + (b - a) * fly;
    let at = Rect::centered(lerp(from.cx(), rest.cx()), lerp(from.cy(), rest.cy()), lerp(from.w, rest.w), lerp(from.h, rest.h));
    let spin = if canvas.focused.is_some() { fly * std::f32::consts::TAU } else { 0.0 };
    let outer = canvas.opacity;
    // Nothing to fly from: it fades in where it rests.
    if canvas.focused.is_none() {
        canvas.opacity = outer * dark;
    }
    canvas.shadow(Rect::new(at.x + at.w * 0.1, at.bottom() - 8.0, at.w * 0.85, 16.0), 8.0, 30.0, 0.55 * fly);
    canvas.film = 1.0 - fly;
    case(canvas, art, page.game, game, at, lerp(turned, REST.3) + spin, 0.0);
    canvas.film = 1.0;
    canvas.opacity = outer;

    if words <= 0.0 {
        return;
    }
    canvas.opacity = outer * words;
    let slide = (1.0 - words) * 30.0;
    let x = LEFT + slide;
    let room = WIDTH - 60.0 - LEFT;
    let info = page::info(art, game);
    let dim = Color::WHITE.alpha(0.66);

    let name = canvas.fit(Face::Title, &game.name, room);
    canvas.text_shadowed(x, 66.0, Face::Title, Color::WHITE, &name);
    let mut by = info.developer.clone();
    if !info.publisher.is_empty() && info.publisher != info.developer {
        if !by.is_empty() {
            by.push_str("  ·  ");
        }
        by.push_str(&info.publisher);
    }
    if by.is_empty() {
        by = game.category.name().to_string();
    }
    let by = canvas.fit(Face::Body, &by, room);
    canvas.text(x, 126.0, Face::Body, dim, &by);

    // What it is, in small tags.
    // Never a surprise: what the game will start with is on its page, first,
    // where a long genre cannot push it off.
    let cheats = model.cheats_on(game);
    let warned = cheats.map(|cheats| match cheats {
        0 => "Trainer on: cheats off".to_string(),
        1 => "Trainer on: 1 cheat".to_string(),
        _ => format!("Trainer on: {cheats} cheats"),
    });
    let mut tags: Vec<String> = warned.iter().cloned().collect();
    tags.push(game.category.name().to_string());
    tags.extend((!info.genre.is_empty()).then(|| info.genre.clone()));
    tags.extend((!info.released.is_empty()).then(|| date(&info.released)));
    tags.extend(game.disc_count());
    tags.push(game.volume.clone());
    tags.extend(model.config.is_favourite(&game.key()).then(|| "Favourite".to_string()));
    let mut across = x;
    for tag in tags {
        let width = canvas.measure(Face::Small, &tag) + 24.0;
        if across + width > x + room {
            break;
        }
        let (behind, ink) = if warned.as_ref() == Some(&tag) { (super::GOLD, Color::BLACK) } else { (Color::WHITE.alpha(0.12), Color::WHITE.alpha(0.90)) };
        canvas.round_rect(Rect::new(across, 164.0, width, 30.0), 15.0, behind);
        canvas.text(across + 12.0, 167.0, Face::Small, ink, &tag);
        across += width + 8.0;
    }

    let gold = super::GOLD;
    if info.rating > 0 {
        super::stars(canvas, x, 228.0, 30.0, info.rating, gold, Color::WHITE.alpha(0.18));
        let text = format!("{:.1} out of 5  ·  {} ratings", f32::from(info.rating) / 100.0, grouped(info.ratings));
        canvas.text(x + 160.0, 217.0, Face::Small, dim, &text);
    } else {
        super::stars(canvas, x, 228.0, 30.0, 0, gold, Color::WHITE.alpha(0.18));
        canvas.text(x + 160.0, 217.0, Face::Small, dim, "Not rated");
    }

    canvas.rect(Rect::new(x, 258.0, room, 1.0), Color::WHITE.alpha(0.18));
    let about = if !info.about.is_empty() {
        info.about.clone()
    } else if page::published(game).is_none() {
        "Homebrew and emulators have no description.".to_string()
    } else if model.downloading.is_some() {
        "Still being fetched.".to_string()
    } else {
        "No description. It is fetched at startup when Download game art is on.".to_string()
    };
    let mut y = 274.0;
    let mut lines = 8;
    if let Some(coming) = &game.coming {
        progress::panel(canvas, coming, x, y, room);
        y += progress::PANEL + 14.0;
        lines = 5;
    }
    for line in wrap(canvas, Face::Body, &about, room, lines) {
        canvas.text(x, y, Face::Body, Color::WHITE.alpha(0.90), &line);
        y += 31.0;
    }

    // The buttons.
    let choices = page::choices(model, page.game);
    // A long row sits closer.
    let gap = if choices.len() > 8 { 7.0 } else { 10.0 };
    let width = ((room - gap * (choices.len().saturating_sub(1)) as f32) / choices.len().max(1) as f32).min(126.0);
    for (n, choice) in choices.iter().enumerate() {
        let button = Rect::new(x + n as f32 * (width + gap), 548.0, width, 88.0);
        let chosen = n == page.at;
        if chosen {
            canvas.shadow(button.offset(0.0, 6.0), 12.0, 18.0, 0.45);
            canvas.round_gradient(button, 12.0, colours.base.mix(colours.light, 0.45), colours.base);
            canvas.round_frame(button, 12.0, 2.0, Color::WHITE.alpha(0.75));
        } else {
            canvas.round_rect(button, 12.0, Color::WHITE.alpha(0.10));
        }
        let ink = if chosen { Color::WHITE } else { Color::WHITE.alpha(0.78) };
        canvas.icon(choice.icon, button.cx(), button.y + 34.0, 34.0, ink);
        // A name too long for its button is made smaller rather than cut.
        let scale = ((width - 4.0) / canvas.measure(Face::Small, choice.label)).clamp(0.75, 1.0);
        canvas.sized(scale, |canvas| {
            let label = canvas.fit(Face::Small, choice.label, width - 2.0);
            canvas.text_center(button.cx(), button.y + 58.0, Face::Small, ink, &label);
        });
    }
    let mut keys = vec![(Key::A, "Select")];
    if choices.iter().any(|choice| matches!(choice.action, Action::Trainers(_))) {
        keys.push((Key::Y, "Trainers"));
    }
    keys.push((Key::B, "Back"));
    legend(canvas, x, 678.0, dim, &keys);
    canvas.opacity = outer;
}
