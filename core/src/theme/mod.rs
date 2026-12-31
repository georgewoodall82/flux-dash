//! What the themes share: colours, the button legend, cover art, menus.

pub mod coverflow;
pub mod nxe;
pub mod listing;
pub mod page;
pub mod setup;
pub mod shelf;
pub mod blades;
pub mod prism;
pub mod progress;
pub mod store;

use crate::keyboard;
use crate::anim::Smooth;
use crate::app::{Action, MenuKind, Naming, Typing, HEIGHT, Model, Overlay, WIDTH};
use crate::art::{Art, Picture};
use crate::assets::{Face, Icon};
use crate::canvas::{BoxFace, Canvas, Card, Color, Rect};
use crate::config::ThemeKind;
use crate::files::{self, FileManager};
use crate::library::{Category, Game};
use crate::picker::{self, Picker};

/// The colour of a rating's stars, where the background is dark enough.
const GOLD: Color = Color::rgb(0xffc83d);

/// Five stars with `rating`, in hundredths, of them filled, `size` each, from
/// `x`.
fn stars(canvas: &mut Canvas, x: f32, cy: f32, size: f32, rating: u16, lit: Color, unlit: Color) {
    for n in 0..5 {
        let at = x + size * (n as f32 + 0.5);
        canvas.icon(Icon::Star, at, cy, size, unlit);
        let share = (f32::from(rating) / 100.0 - n as f32).clamp(0.0, 1.0);
        if share > 0.0 {
            canvas.clipped(Rect::new(at - size / 2.0, cy - size * 0.6, size * share, size * 1.2), |canvas| {
                canvas.icon(Icon::Star, at, cy, size, lit);
            });
        }
    }
}

struct Accent {
    name: &'static str,
    /// Light, middle and dark shades.
    shades: [u32; 3],
}

const ACCENT_TABLE: [Accent; 7] = [
    Accent { name: "Theme default", shades: [0, 0, 0] },
    Accent { name: "Green", shades: [0xbfe04a, 0x7ab51d, 0x3f6d0c] },
    Accent { name: "Blue", shades: [0x6fd0f5, 0x1b86d1, 0x0b3f7a] },
    Accent { name: "Violet", shades: [0xbb9cff, 0x6f4bd8, 0x2b1a6e] },
    Accent { name: "Orange", shades: [0xffc24d, 0xf07c12, 0x8a3a04] },
    Accent { name: "Crimson", shades: [0xff8094, 0xd1203f, 0x6b0a1c] },
    Accent { name: "Graphite", shades: [0xb4bcc6, 0x66707c, 0x252a31] },
];

pub const ACCENTS: usize = ACCENT_TABLE.len();

pub fn accent_name(accent: u8) -> &'static str {
    ACCENT_TABLE[usize::from(accent) % ACCENTS].name
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub light: Color,
    pub base: Color,
    pub dark: Color,
}

pub fn palette(theme: ThemeKind, accent: u8) -> Palette {
    let mut index = usize::from(accent) % ACCENTS;
    if index == 0 {
        index = match theme {
            ThemeKind::Nxe => 1,
            ThemeKind::Coverflow => 3,
            ThemeKind::Blades => 6,
            ThemeKind::Prism => 2,
        };
    }
    let [light, base, dark] = ACCENT_TABLE[index].shades.map(Color::rgb);
    Palette { light, base, dark }
}

pub fn category_icon(category: Category) -> Icon {
    match category {
        Category::Xbox360 => Icon::Disc,
        Category::Arcade => Icon::Arcade,
        Category::Originals => Icon::Classic,
        Category::Homebrew => Icon::Homebrew,
        Category::Emulators => Icon::Emulator,
    }
}

/// Splits `text` into at most `lines` lines no wider than `width`.
pub fn wrap(canvas: &Canvas, face: Face, text: &str, width: f32, lines: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // A word too long for any line, such as a web address, is cut into pieces
    // that fit one.
    let words = text.split_whitespace().flat_map(|mut word| {
        let mut pieces = Vec::new();
        while canvas.measure(face, word) > width {
            let mut ends = word.char_indices().map(|(at, c)| at + c.len_utf8());
            let first = ends.next().unwrap_or(word.len());
            let cut = ends.take_while(|&at| canvas.measure(face, &word[..at]) <= width).last().unwrap_or(first);
            pieces.push(&word[..cut]);
            word = &word[cut..];
        }
        pieces.push(word);
        pieces.into_iter().filter(|piece| !piece.is_empty())
    });
    for word in words {
        let joined = out.last().map(|line| format!("{line} {word}"));
        match joined {
            Some(joined) if canvas.measure(face, &joined) <= width => *out.last_mut().expect("a line") = joined,
            _ if out.len() < lines => out.push(word.to_string()),
            _ => {
                let line = out.last_mut().expect("a line");
                *line = format!("{line} {word}");
            }
        }
    }
    out.iter().map(|line| canvas.fit(face, line, width)).collect()
}

// A case is 135 by 190 millimetres and 14 thick, with 129 by 183 of its paper
// showing on the front. These are shares of the front's width.

/// Height of the front.
pub const CASE_HEIGHT: f32 = 190.0 / 135.0;
pub const CASE_DEPTH: f32 = 14.0 / 135.0;
/// The plastic above and below the paper, and right of it. On the left the
/// paper wraps round to the spine.
const CASE_RIM: f32 = 1.2 / 135.0;
/// How far a case's edges round off, across its front and into its depth.
const ROUNDED: f32 = 5.0 / 135.0;
const ROUNDED_BACK: f32 = 3.0 / 135.0;
/// How far a rounded edge laps over the front, in the canvas's units.
const LAP: f32 = 0.6;
/// Flat pieces to a quarter turn of a rounded edge.
const ROUND: usize = 4;
const EDGE_RIM: f32 = 1.8 / 135.0;
/// Where the spine lies across a full wrap; the front is right of it.
pub(crate) const WRAP_SPINE: [f32; 2] = [0.4767, 0.53];
/// The width of a blank case's front whose name is at the font's own size.
const NAMED_AT: f32 = 220.0;
/// The height of the band across the top of a blank case.
const BAND: f32 = 0.13;

/// A picture of a whole case: back, spine and front.
fn is_wrap(picture: Picture) -> bool {
    (1.3..1.7).contains(&(picture.width / picture.height))
}

fn band_colour(category: Category) -> Color {
    Color::rgb(match category {
        Category::Xbox360 => 0x8dc21f,
        Category::Arcade => 0xf28c1b,
        Category::Originals => 0x2c7a3c,
        Category::Homebrew => 0x3f7fbf,
        Category::Emulators => 0x7a55c0,
    })
}

/// The colours of a case on a shelf: its top, the light caught along that, and
/// the rounded cap over its spine.
pub fn shelf_colours(category: Category) -> [Color; 3] {
    match category {
        Category::Xbox360 => [0x2f7000, 0x7cc414, 0x66b800],
        Category::Arcade => [0x8c4703, 0xe29430, 0xee8f12],
        Category::Originals => [0x124019, 0x46904f, 0x2e8e3e],
        Category::Homebrew => [0x153a62, 0x5292c6, 0x3586c8],
        Category::Emulators => [0x37255f, 0x8a6ec2, 0x7852b8],
    }
    .map(Color::rgb)
}

/// The colour of a case's plastic.
pub fn plastic(category: Category) -> Color {
    Color::rgb(match category {
        Category::Xbox360 => 0x92d22c,
        Category::Arcade => 0xf59b25,
        Category::Originals => 0x35933f,
        Category::Homebrew => 0x4b93d3,
        Category::Emulators => 0x8d68cf,
    })
}

/// The paper of a case with no picture, its band across the top.
fn blank(canvas: &mut Canvas, game: &Game, rect: Rect) {
    canvas.gradient_v(rect, Color::rgb(0xf4f6f7), Color::rgb(0xbfc6cc));
    let band = Rect { h: rect.h * BAND, ..rect };
    let colour = band_colour(game.category);
    canvas.gradient_v(band, colour.mix(Color::WHITE, 0.18), colour.mix(Color::BLACK, 0.12));
    canvas.rect(Rect::new(rect.x, band.bottom(), rect.w, rect.h * 0.008), colour.mix(Color::BLACK, 0.40));
}

/// `game`'s case facing the viewer in `rect`.
pub fn cover(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect) {
    case(canvas, art, index, game, rect, 0.0, 0.0);
}

/// The plastic round the paper on a case's front, at the top and at the foot.
pub fn front_plastic(category: Category) -> [Color; 2] {
    let [deep, _, cap] = shelf_colours(category);
    [cap.mix(Color::WHITE, 0.15), cap.mix(deep, 0.30)]
}

/// The flat of a case's front filling `rect`: its picture, or blank paper with
/// its name, in a thin rim of plastic.
pub fn face(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect) {
    let soft = std::mem::replace(&mut canvas.soft, true);
    let [top, foot] = front_plastic(game.category);
    canvas.gradient_v(rect, top, foot);
    let rim = rect.w * CASE_RIM;
    let paper = Rect::new(rect.x, rect.y + rim, rect.w * (1.0 - EDGE_RIM), rect.h - rim * 2.0);
    draw_cover(canvas, art, index, game, paper, true);
    canvas.soft = false;
    // The paper folding away at the hinge, the light caught on the fold, and
    // on the film over it.
    canvas.gradient_h(Rect { w: rect.w * 0.035, ..paper }, Color::BLACK.alpha(0.16), Color::BLACK.alpha(0.0));
    canvas.gradient_h(Rect { w: rect.w * 0.012, ..paper }, Color::WHITE.alpha(0.55), Color::WHITE.alpha(0.0));
    canvas.gradient_v(Rect { h: paper.h * 0.30, ..paper }, Color::WHITE.alpha(0.11 * canvas.film), Color::WHITE.alpha(0.0));
    canvas.soft = soft;
}

/// The spine of a case filling `side`: its paper reaches both edges, with next
/// to no plastic above and below, since a rim round the sides would read as a
/// green border.
fn spine(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, side: Rect) {
    let [deep, _, cap] = shelf_colours(game.category);
    let rim = side.h * 0.007;
    canvas.rect(Rect { h: rim + 1.0, ..side }, cap);
    canvas.rect(Rect::new(side.x, side.bottom() - rim - 1.0, side.w, rim + 1.0), deep);
    let paper = Rect::new(side.x, side.y + rim, side.w, side.h - rim * 2.0);
    // As many pixels of the picture as the spine is wide on screen.
    let turned = canvas.card.map_or(1.0, |card| card.yaw.sin().abs());
    let across = side.w / (WRAP_SPINE[1] - WRAP_SPINE[0]) * turned;
    let (width, height) = (across * canvas.scale(), paper.h * canvas.scale());
    match art.get(index, game, width, height).filter(|&picture| is_wrap(picture)) {
        Some(picture) => {
            let picture = if canvas.near { picture.without_quarter() } else { picture };
            let uv = [WRAP_SPINE[0], 0.0, WRAP_SPINE[1], 1.0];
            canvas.image_part(paper, picture.sized(width, height), uv, Color::WHITE, Color::WHITE);
        }
        // White, with a disc for the maker's mark at the head: a coloured band
        // would run into the top of the case.
        None => {
            canvas.gradient_v(paper, Color::rgb(0xfbfcfd), Color::rgb(0xdde3e9));
            if paper.w * turned * canvas.scale() >= 5.0 {
                let (middle, radius) = (paper.y + paper.w * 0.57, paper.w * 0.35);
                let disc: [[f32; 2]; 8] = std::array::from_fn(|i| {
                    let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                    [paper.cx() + cos * radius, middle + sin * radius]
                });
                canvas.polygon(&disc, cap);
            }
            spine_name(canvas, game, paper, turned);
        }
    }
    progress::on_spine(canvas, game, paper);
}

/// `game`'s name down a spine that has no picture, `turned` being how much of
/// its width shows.
fn spine_name(canvas: &mut Canvas, game: &Game, paper: Rect, turned: f32) {
    // Too thin on screen to make out.
    if paper.w * turned * canvas.scale() < 7.0 {
        return;
    }
    let below = Rect::new(paper.x, paper.y + paper.h * (BAND + 0.04), paper.w, paper.h * (0.92 - BAND));
    let line = canvas.assets.line_height(Face::Label);
    canvas.sideways(below, paper.w / line, |canvas, across| {
        if let Some(name) = wrap(canvas, Face::Label, &game.name, across.w, 1).first() {
            canvas.text(across.x, across.y, Face::Label, Color::rgb(0x2c333a), name);
        }
    });
}

/// The spine of `game`'s case filling `side`, without the edges round it.
pub fn shelved(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, side: Rect) {
    let soft = std::mem::replace(&mut canvas.soft, true);
    spine(canvas, art, index, game, side);
    canvas.soft = soft;
}

/// The sines and cosines at either end of the `piece`th of the flat pieces of
/// a quarter turn.
fn quarter(piece: usize) -> [(f32, f32); 2] {
    [piece, piece + 1].map(|at| (at as f32 / ROUND as f32 * std::f32::consts::FRAC_PI_2).sin_cos())
}

/// The colour of a case's plastic where its rounded edge has turned `up`
/// toward the light, or `down` from it, each the sine of the way round: the
/// light runs along the upper one.
fn rounded_colour(category: Category, up: f32, down: f32) -> Color {
    let [deep, _, cap] = shelf_colours(category);
    let light = cap.mix(Color::WHITE, 0.50);
    let catch = 1.0 - ((up - 0.72) / 0.45).abs().min(1.0);
    cap.mix(light, catch * catch * (3.0 - 2.0 * catch)).mix(cap.mix(deep, 0.65), down)
}

/// `game`'s case seen spine on, filling `side`, its top and foot rounded off.
pub fn standing(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, side: Rect) {
    let cut = side.h / CASE_HEIGHT * ROUNDED;
    let corner = cut.min(side.w * 0.30);
    shelved(canvas, art, index, game, Rect::new(side.x, side.y + cut, side.w, side.h - cut * 2.0));
    let soft = std::mem::replace(&mut canvas.soft, true);
    let (left, right, top, foot) = (side.x, side.right(), side.y, side.bottom());
    for piece in 0..ROUND {
        let [(low, wide), (high, narrow)] = quarter(piece);
        let (into, onto) = (corner * (1.0 - wide), corner * (1.0 - narrow));
        let (from, to) = (top + cut * (1.0 - low), top + cut * (1.0 - high));
        let (near, far) = (rounded_colour(game.category, low, 0.0), rounded_colour(game.category, high, 0.0));
        canvas.quad([[left + onto, to], [right - onto, to], [right - into, from], [left + into, from]], [far, far, near, near]);
        let (from, to) = (foot - cut * (1.0 - low), foot - cut * (1.0 - high));
        let (near, far) = (rounded_colour(game.category, 0.0, low), rounded_colour(game.category, 0.0, high));
        canvas.quad([[left + into, from], [right - into, from], [right - onto, to], [left + onto, to]], [near, near, far, far]);
    }
    canvas.soft = soft;
}

/// The side a case opens at: where its two halves meet, down the middle, and
/// the hollow for a thumb.
pub fn opening_edge(canvas: &mut Canvas, game: &Game, side: Rect) {
    let colour = plastic(game.category);
    canvas.gradient_h(side, colour.mix(Color::WHITE, 0.26), colour.mix(Color::BLACK, 0.12));
    let middle = side.x + side.w / 2.0;
    let line = side.w * 0.055;
    canvas.rect(Rect::new(middle - line, side.y, line, side.h), colour.mix(Color::BLACK, 0.34));
    canvas.rect(Rect::new(middle, side.y, line, side.h), colour.mix(Color::WHITE, 0.46));
    let hollow = Rect::centered(middle, side.y + side.h * 0.5, side.w * 0.52, side.h * 0.34);
    let radius = hollow.w / 2.0;
    canvas.smooth_round(hollow, radius, colour.mix(Color::BLACK, 0.36), colour.mix(Color::BLACK, 0.20));
    let floor = Rect::new(hollow.x + hollow.w * 0.22, hollow.y + hollow.w * 0.22, hollow.w * 0.66, hollow.h - hollow.w * 0.36);
    canvas.smooth_round(floor, floor.w / 2.0, colour.mix(Color::BLACK, 0.04), colour.mix(Color::WHITE, 0.22));
}

/// A cover too small for lettering.
pub fn tile(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect) {
    draw_cover(canvas, art, index, game, rect, false);
}

fn draw_cover(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect, named: bool) {
    draw_picture(canvas, art, index, game, rect, named);
    progress::on_cover(canvas, game, rect, 0.0);
}

fn draw_picture(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect, named: bool) {
    // The pixels of screen the rectangle takes, so that no more of a picture
    // is squeezed into them than looks smooth.
    let turned = canvas.card.map_or(1.0, |card| card.yaw.cos().abs());
    let (width, height) = (rect.w * turned * canvas.scale(), rect.h * canvas.scale());
    let picture = art.get(index, game, width / (1.0 - WRAP_SPINE[1]), height);
    let picture = picture.map(|picture| if canvas.near { picture.without_quarter() } else { picture });
    if let Some(picture) = picture {
        // A portrait picture is a cover; a full wrap has the front on the
        // right.
        if picture.width / picture.height < 0.95 {
            canvas.image(rect, picture.sized(width, height), Color::WHITE);
            return;
        }
        if is_wrap(picture) {
            let texture = picture.sized(width / (1.0 - WRAP_SPINE[1]), height);
            canvas.image_part(rect, texture, [WRAP_SPINE[1], 0.0, 1.0, 1.0], Color::WHITE, Color::WHITE);
            return;
        }
    }

    blank(canvas, game, rect);
    // In the middle of what the band leaves, unless the name goes underneath.
    // Above how far it has got, where it is still being downloaded.
    let lift = if game.is_awaited() { 0.10 } else { 0.0 };
    let (middle, share) = if named { (0.44 - lift * 0.5, 0.56) } else { (0.57, 0.78) };
    match picture {
        // A small square picture, as packages carry.
        Some(picture) => {
            let side = rect.w * share;
            let height = side * picture.height / picture.width;
            let at = Rect::centered(rect.cx(), rect.y + rect.h * middle, side, height.min(side));
            canvas.shadow(at.offset(0.0, rect.w * 0.02), rect.w * 0.03, rect.w * 0.07, 0.30);
            canvas.image(at, picture.texture, Color::WHITE);
        }
        None => canvas.icon(category_icon(game.category), rect.cx(), rect.y + rect.h * middle, rect.w * share, Color::rgb(0x6d777f)),
    }
    if !named {
        return;
    }
    // Sized with the case, so that the name breaks the same way however large
    // the case is at the moment.
    let outer = canvas.text_scale;
    canvas.text_scale = outer * rect.w / NAMED_AT;
    let face = Face::Heading;
    let lines = wrap(canvas, face, &game.name, rect.w * 0.90, 3);
    let line_height = canvas.assets.line_height(face) * canvas.text_scale * 0.9;
    let mut y = rect.y + rect.h * (0.82 - lift) - line_height * lines.len() as f32 / 2.0;
    for line in &lines {
        canvas.text_center(rect.cx(), y, face, Color::rgb(0x2c333a), line);
        y += line_height;
    }
    canvas.text_scale = outer;
}

/// `game`'s case as a box standing in `rect`, turned by `yaw` and darkened by
/// `shade`, its edges rounded off as a real one's are. Returns the card of its
/// front, for what is drawn over that.
pub fn case(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect, yaw: f32, shade: f32) -> Card {
    let depth = rect.w * CASE_DEPTH;
    let (cut, back) = (rect.w * ROUNDED, rect.w * ROUNDED_BACK);
    let front = Card { cx: rect.cx(), cy: rect.cy(), yaw, depth, half: rect.w / 2.0, face: BoxFace::Front };
    let outer = (canvas.card, canvas.shade, canvas.soft);
    let shown = canvas.opacity;
    // The case that has flown to its page is no longer where it stood.
    if canvas.focus == Some(index) {
        if !canvas.is_mirrored() && canvas.focused.is_none_or(|(at, _)| at.w < rect.w) {
            canvas.focused = Some((rect, yaw));
        }
        canvas.opacity = 0.0;
    }
    canvas.soft = true;
    // Down the screen, where the flats of the faces start and stop.
    let (upper, lower) = (rect.y + cut, rect.bottom() - cut);
    // Lit from the front, so the sides are darker.
    let lit = |part: f32| shade + (1.0 - shade) * part;
    let (spine_lit, opening_lit) = (lit(0.16), lit(0.08));

    // The spine is drawn from the back to the front, the opening side from the
    // front to the back.
    let side = Rect::new(0.0, upper, depth, lower - upper);
    let left = Card { face: BoxFace::Left, ..front };
    if left.visible(side) {
        (canvas.card, canvas.shade) = (Some(left), spine_lit);
        spine(canvas, art, index, game, side);
    }
    let side = Rect::new(back, upper, depth - back, lower - upper);
    let right = Card { face: BoxFace::Right, ..front };
    if right.visible(side) {
        (canvas.card, canvas.shade) = (Some(right), opening_lit);
        opening_edge(canvas, game, side);
    }
    (canvas.card, canvas.shade) = (Some(front), shade);
    // Turned right round, the back shows.
    let behind = Card { face: BoxFace::Back, ..front };
    let whole = Rect::new(rect.x + back, upper, rect.w - 2.0 * back, lower - upper);
    if behind.visible(whole) {
        (canvas.card, canvas.shade) = (Some(behind), shade);
        back_cover(canvas, art, index, game, whole);
        (canvas.card, canvas.shade) = (Some(front), shade);
    }
    // Turned far enough, the front faces away.
    if front.visible(rect) {
        face(canvas, art, index, game, Rect::new(rect.x, upper, rect.w - cut, lower - upper));
    }

    // The rounded edges. The one between the spine and the front is left out:
    // the paper wraps round it.
    let colour = |up: f32, down: f32| rounded_colour(game.category, up, down);
    let [deep, _, plastic] = shelf_colours(game.category);
    let side_on = plastic.mix(deep, 0.40);
    let half = rect.w / 2.0;
    let (l, inner_r) = (-half, half - cut);
    canvas.card = None;
    let piece_of = |canvas: &mut Canvas, dim: f32, corners: [[f32; 3]; 4], colours: [Color; 4]| {
        if front.shows(corners) {
            canvas.shade = dim;
            canvas.solid(front, corners, colours);
        }
    };
    for piece in 0..ROUND {
        let [a, b] = quarter(piece);
        // Along the top and the foot, from the face's side of the turn to the
        // other.
        for (flat, away, up) in [(upper, -cut, true), (lower, cut, false)] {
            // The line across each of the three faces `sin` and `cos` of the
            // way round.
            let lines = |(sin, cos): (f32, f32)| {
                let (y, behind, inward) = (flat + away * sin, back * (1.0 - cos), cut * (1.0 - cos));
                // Lapped over the front, which is drawn in strips: edges that
                // only meet it leave pinholes.
                let lapped = if sin == 0.0 { y - away.signum() * LAP } else { y };
                [
                    (shade, [[l + inward, lapped, behind], [inner_r, lapped, behind]]),
                    (spine_lit, [[l + inward, y, depth - behind], [l + inward, y, behind]]),
                    (opening_lit, [[inner_r + cut * cos, y, back], [inner_r + cut * cos, y, depth - back]]),
                ]
            };
            let [near_colour, far_colour] = [a, b].map(|(sin, _)| if up { colour(sin, 0.0) } else { colour(0.0, sin) });
            for ((dim, near), (_, far)) in lines(a).into_iter().zip(lines(b)) {
                // Clockwise from outside: downward on top, upward at the foot.
                if up {
                    piece_of(canvas, dim, [far[0], far[1], near[1], near[0]], [far_colour, far_colour, near_colour, near_colour]);
                } else {
                    piece_of(canvas, dim, [near[0], near[1], far[1], far[0]], [near_colour, near_colour, far_colour, far_colour]);
                }
            }
        }
        // Up the front's far edge.
        let x = |(sin, _): (f32, f32)| inner_r + cut * sin;
        let behind = |(_, cos): (f32, f32)| back * (1.0 - cos);
        let turned = |(sin, _): (f32, f32)| plastic.mix(Color::WHITE, 0.30).mix(side_on, sin);
        piece_of(canvas, shade, [[x(a), upper, behind(a)], [x(b), upper, behind(b)], [x(b), lower, behind(b)], [x(a), lower, behind(a)]], [turned(a), turned(b), turned(b), turned(a)]);
    }
    // The corners where those meet, toward the opening side.
    for round in 0..ROUND {
        for piece in 0..ROUND {
            let (around, over) = (quarter(round), quarter(piece));
            for (flat, away, up) in [(upper, -cut, true), (lower, cut, false)] {
                // At `a` of the way from the front to the side and `o` of the
                // way from there to the top or foot.
                let at = |a: (f32, f32), o: (f32, f32)| [inner_r + cut * a.0 * o.1, flat + away * o.0, back * (1.0 - a.1 * o.1)];
                let tint = |a: (f32, f32), o: (f32, f32)| {
                    let level = if up { colour(o.0, 0.0) } else { colour(0.0, o.0) };
                    level.mix(side_on, a.0 * o.1)
                };
                let [a0, a1] = around;
                let [o0, o1] = over;
                // Begun at a corner that stays apart where the turn closes.
                let order = if up { [(a1, o0), (a0, o0), (a0, o1), (a1, o1)] } else { [(a0, o0), (a1, o0), (a1, o1), (a0, o1)] };
                piece_of(canvas, shade, order.map(|(a, o)| at(a, o)), order.map(|(a, o)| tint(a, o)));
            }
        }
    }
    (canvas.card, canvas.shade, canvas.soft) = outer;
    canvas.opacity = shown;
    front
}

/// The paper on the back of a case: a whole wrap has it on the left.
fn back_cover(canvas: &mut Canvas, art: &mut Art, index: usize, game: &Game, rect: Rect) {
    let turned = canvas.card.map_or(1.0, |card| card.yaw.cos().abs());
    let (width, height) = (rect.w * turned * canvas.scale(), rect.h * canvas.scale());
    let picture = art.get(index, game, width / WRAP_SPINE[0], height);
    match picture.filter(|&picture| is_wrap(picture)) {
        Some(picture) => {
            let texture = picture.sized(width / WRAP_SPINE[0], height);
            canvas.image_part(rect, texture, [0.0, 0.0, WRAP_SPINE[0], 1.0], Color::WHITE, Color::WHITE);
        }
        // No picture of the back: the case's own plastic.
        None => {
            let colour = plastic(game.category);
            canvas.gradient_v(rect, colour.mix(Color::WHITE, 0.10), colour.mix(Color::BLACK, 0.30));
        }
    }
}

#[derive(Clone, Copy)]
pub enum Key {
    A,
    B,
    X,
    Y,
    Start,
    /// The small button on the left of the controller's middle.
    Back,
    /// The right bumper alone.
    Rb,
    Bumpers,
    Triggers,
    UpDown,
}

/// A row of button hints starting at (`x`, `y`), the middle of the row.
pub fn legend(canvas: &mut Canvas, x: f32, y: f32, colour: Color, hints: &[(Key, &str)]) {
    let mut x = x;
    for &(key, label) in hints {
        let (letter, fill) = match key {
            Key::A => ("A", 0x5ba313),
            Key::B => ("B", 0xc8321e),
            Key::X => ("X", 0x1464c8),
            Key::Y => ("Y", 0xe0a40c),
            Key::Start | Key::Back => ("", 0x6c737b),
            Key::Bumpers => ("LB RB", 0x6c737b),
            Key::Triggers => ("LT RT", 0x6c737b),
            Key::Rb => ("RB", 0x6c737b),
            Key::UpDown => ("", 0x6c737b),
        };
        let fill = Color::rgb(fill);
        let width = if letter.len() > 1 { canvas.measure(Face::Label, letter) + 18.0 } else { 26.0 };
        let badge = Rect::new(x, y - 13.0, width, 26.0);
        canvas.round_gradient(badge, 13.0, fill.mix(Color::WHITE, 0.3), fill);
        match key {
            Key::Start => {
                for line in [-5.0, 0.0, 5.0] {
                    canvas.rect(Rect::new(badge.cx() - 6.0, y + line - 1.0, 12.0, 2.0), Color::WHITE);
                }
            }
            Key::Back => {
                canvas.round_frame(Rect::new(badge.cx() - 7.0, y - 4.0, 9.0, 8.0), 2.0, 1.5, Color::WHITE);
                canvas.round_frame(Rect::new(badge.cx() - 3.0, y - 7.0, 9.0, 8.0), 2.0, 1.5, Color::WHITE);
            }
            Key::UpDown => {
                canvas.polygon(&[[badge.cx(), y - 8.0], [badge.cx() + 5.0, y - 2.0], [badge.cx() - 5.0, y - 2.0]], Color::WHITE);
                canvas.polygon(&[[badge.cx() - 5.0, y + 2.0], [badge.cx() + 5.0, y + 2.0], [badge.cx(), y + 8.0]], Color::WHITE);
            }
            _ => canvas.text_center(badge.cx(), y - 12.0, Face::Label, Color::WHITE, letter),
        }
        x += width + 8.0;
        x += canvas.text(x, y - 13.0, Face::Small, colour, label) + 24.0;
    }
}

pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{value:.1} {}", UNITS[unit]) }
}

fn showing(model: &Model) -> Option<(crate::app::Filter, usize)> {
    match model.config.theme {
        ThemeKind::Nxe => nxe::showing(&model.nxe),
        ThemeKind::Coverflow => coverflow::showing(&model.flow),
        ThemeKind::Blades => blades::showing(&model.blades),
        ThemeKind::Prism => prism::showing(&model.prism),
    }
}

/// The games of the library that is showing, or none.
pub fn library(model: &Model) -> Vec<usize> {
    showing(model).map(|(filter, _)| model.games_in(filter)).unwrap_or_default()
}

/// The game chosen in the library that is showing, if one is.
pub fn chosen(model: &Model) -> Option<usize> {
    let (filter, at) = showing(model)?;
    let games = model.games_in(filter);
    games.get(at.min(games.len().saturating_sub(1))).copied()
}

/// The game chosen in each library under the theme in use, in the order of
/// [`Filter::ALL`], and of the library that is showing how far along it is.
pub fn cursors(model: &mut Model) -> (&mut [usize], Option<(usize, &mut Smooth)>) {
    match model.config.theme {
        ThemeKind::Nxe => nxe::cursors(&mut model.nxe),
        ThemeKind::Coverflow => coverflow::cursors(&mut model.flow),
        ThemeKind::Blades => blades::cursors(&mut model.blades),
        ThemeKind::Prism => prism::cursors(&mut model.prism),
    }
}

/// "1:05", "1:02:03".
pub fn clock(seconds: u32) -> String {
    if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

fn dim(canvas: &mut Canvas) {
    canvas.rect(Rect::new(0.0, 0.0, WIDTH, HEIGHT), Color::BLACK.alpha(0.55));
}

/// The colours in use: those of the accent chosen, or the theme's own.
pub fn colours(model: &Model) -> Palette {
    match model.config.theme {
        ThemeKind::Prism => prism::colours(model),
        theme => palette(theme, model.config.accent),
    }
}

/// What windows are made of: light under most themes, dark under Prism.
#[derive(Clone, Copy)]
struct Skin {
    /// Words, and quieter ones.
    ink: Color,
    dim: Color,
    /// Behind what is typed, keys and figures.
    well: Color,
    dark: bool,
}

const LIGHT: Skin = Skin { ink: Color::rgb(0x2b3138), dim: Color::rgb(0x6d757f), well: Color::WHITE, dark: false };
const DARK: Skin = Skin { ink: Color::rgb(0xf2f4f8), dim: Color::rgb(0x9aa1ad), well: Color::rgb(0x262a33), dark: true };

fn skin(model: &Model) -> Skin {
    if model.config.theme == ThemeKind::Prism { DARK } else { LIGHT }
}

/// The frame of a dialog: shadow, body and title band.
fn window(canvas: &mut Canvas, rect: Rect, title: &str, palette: Palette, skin: Skin) {
    canvas.shadow(rect.offset(0.0, 12.0), 16.0, 36.0, 0.55);
    let title = canvas.fit(Face::Heading, title, rect.w - 56.0);
    if skin.dark {
        canvas.round_rect(rect, 20.0, Color::rgb(0x14171e).alpha(0.97));
        canvas.round_frame(rect, 20.0, 1.5, Color::WHITE.alpha(0.12));
        canvas.round_rect(Rect::new(rect.x + 24.0, rect.y + 22.0, 5.0, 30.0), 2.5, palette.base);
        canvas.text(rect.x + 40.0, rect.y + 19.0, Face::Heading, Color::WHITE, &title);
        return;
    }
    canvas.round_gradient(rect, 14.0, Color::rgb(0xf4f6f8), Color::rgb(0xdde1e6));
    let band = Rect::new(rect.x + 8.0, rect.y + 8.0, rect.w - 16.0, 56.0);
    canvas.round_gradient(band, 9.0, palette.base, palette.dark);
    canvas.glow(band.x + band.w * 0.7, band.y, band.w * 0.8, 70.0, palette.light.alpha(0.35));
    canvas.text_shadowed(band.x + 20.0, band.y + 9.0, Face::Heading, Color::WHITE, &title);
}

fn row(canvas: &mut Canvas, rect: Rect, selected: bool, palette: Palette, skin: Skin) -> (Color, Color) {
    if !selected {
        return (skin.ink, skin.dim);
    }
    if skin.dark {
        canvas.round_rect(rect, 12.0, Color::WHITE);
        return (Color::rgb(0x0b0d12), Color::rgb(0x4a505c));
    }
    canvas.round_gradient(rect, 7.0, palette.base.mix(palette.light, 0.45), palette.base);
    (Color::WHITE, Color::WHITE)
}

/// A bar filled `fraction` of the way.
fn bar(canvas: &mut Canvas, track: Rect, fraction: f32, empty: Color, filled: Color) {
    canvas.round_rect(track, track.h / 2.0, empty);
    if fraction > 0.0 {
        let width = (track.w * fraction.min(1.0)).max(track.h);
        canvas.round_rect(Rect::new(track.x, track.y, width, track.h), track.h / 2.0, filled);
    }
}

/// The bar of a download. Where a disc is unpacked or converted as it
/// comes, what has come is fainter, and what that has been through fills it
/// from behind.
fn download_bar(canvas: &mut Canvas, track: Rect, active: &crate::store::Active, empty: Color, filled: Color) {
    let Some(beside) = active.beside_fraction() else {
        return bar(canvas, track, active.fraction(), empty, filled);
    };
    bar(canvas, track, active.fraction(), empty, filled.alpha(0.42));
    bar(canvas, track, beside, Color::WHITE.alpha(0.0), filled);
}

/// The update being downloaded, where its line in the list cannot be seen.
fn update_download(canvas: &mut Canvas, model: &Model) {
    let Some(download) = &model.download else { return };
    let listed = model.updates.as_ref().is_some_and(|u| u.places.title_id == download.title_id);
    if listed && matches!(model.overlays.last(), Some(Overlay::Menu { kind: MenuKind::Updates, .. })) {
        return;
    }
    // Under the card for game art, when that is up.
    let paged = model.overlays.iter().any(|o| matches!(o, Overlay::Page(_)));
    let middle = if model.downloading.is_some() && !paged { 118.0 } else { 36.0 };
    let rect = card_place(model, middle, 52.0);
    let palette = colours(model);
    canvas.shadow(rect.offset(0.0, 6.0), 12.0, 18.0, 0.45);
    canvas.round_rect(rect, 12.0, Color::rgb(0x262b31).alpha(0.96));
    let percent = format!("{}%", (download.fraction() * 100.0) as u32);
    let room = rect.w - 52.0 - canvas.measure(Face::Small, &percent);
    let name = canvas.fit(Face::Small, &format!("Downloading {}", download.name), room);
    canvas.text(rect.x + 18.0, rect.y + 9.0, Face::Small, Color::WHITE, &name);
    canvas.text_right(rect.right() - 18.0, rect.y + 9.0, Face::Small, Color::WHITE, &percent);
    let track = Rect::new(rect.x + 18.0, rect.bottom() - 14.0, rect.w - 36.0, 6.0);
    bar(canvas, track, download.fraction(), Color::WHITE.alpha(0.18), palette.light);
}

/// How tall the badge for the disc in the drive is.
pub const DISC_BADGE: f32 = 60.0;

/// The part of `game`'s cover printed on its disc: a square of the front,
/// under the console's banner.
fn disc_print(art: &mut Art, index: usize, game: &Game, size: f32) -> Option<(xbox360_draw::draw::TextureId, [f32; 4])> {
    let picture = art.get(index, game, size / (1.0 - WRAP_SPINE[1]), size * CASE_HEIGHT)?;
    let texture = picture.sized(size / (1.0 - WRAP_SPINE[1]), size * CASE_HEIGHT);
    let shape = picture.width / picture.height;
    // Where the front starts across the picture, how wide it is, and its
    // height for its width.
    let (left, width, tall) = if is_wrap(picture) {
        (WRAP_SPINE[1], 1.0 - WRAP_SPINE[1], 1.0 / (shape * (1.0 - WRAP_SPINE[1])))
    } else if shape < 0.95 {
        (0.0, 1.0, 1.0 / shape)
    } else {
        // A small square picture, as packages carry: all of it.
        return Some((texture, [0.0, 0.0, 1.0, 1.0]));
    };
    let top = 0.16;
    Some((texture, [left, top, left + width, (top + 1.0 / tall).min(1.0)]))
}

/// What is in the drive: a disc with the game's art printed on it, and its
/// name, starting at (`x`, `y`) or ending at `x`. A disc just put in comes
/// down spinning. `accent` colours the words above the name.
pub fn disc_badge(canvas: &mut Canvas, art: &mut Art, model: &Model, x: f32, y: f32, ends: bool, accent: Color) {
    let (Some(disc), Some(game)) = (model.disc, model.disc_game()) else { return };
    let arrived = model.disc_in.value;
    let name = canvas.fit(Face::Body, &game.name, 230.0);
    let width = canvas.measure(Face::Body, &name).max(canvas.measure(Face::Label, "IN THE DRIVE")) + DISC_BADGE + 34.0;
    let left = if ends { x - width } else { x };
    let pill = Rect::new(left, y - (1.0 - arrived) * 26.0, width, DISC_BADGE);
    let outer = canvas.opacity;
    canvas.opacity = outer * (arrived * 3.0).min(1.0);
    canvas.shadow(pill.offset(0.0, 5.0), 30.0, 18.0, 0.40);
    canvas.round_rect(pill, 30.0, Color::rgb(0x0e1117).alpha(0.82));
    canvas.round_frame(pill, 30.0, 1.5, Color::WHITE.alpha(0.14));

    let (cx, cy, radius) = (pill.x + 30.0, pill.cy(), 25.0);
    let angle = (1.0 - arrived) * 4.0 * std::f32::consts::TAU;
    canvas.circle(cx, cy, radius + 1.5, Color::rgb(0xcfd6de));
    match disc_print(art, disc.at, game, radius * 2.0 * canvas.scale()) {
        Some((texture, uv)) => canvas.disc([cx, cy], radius, 7.0, Some(texture), uv, angle, Color::WHITE),
        None => {
            canvas.disc([cx, cy], radius, 7.0, None, [0.0; 4], 0.0, plastic(game.category).mix(Color::WHITE, 0.25));
            canvas.icon(Icon::Disc, cx, cy, radius * 1.9, Color::WHITE.alpha(0.55));
        }
    }
    // The clear middle and the hole, and light across the surface, which
    // stays where it is as the disc turns.
    canvas.circle(cx, cy, 7.5, Color::rgb(0xd9dfe6).alpha(0.92));
    canvas.circle(cx, cy, 3.2, Color::rgb(0x0e1117));
    for side in [-1.0, 1.0] {
        let edge = |angle: f32| {
            let (sin, cos) = angle.sin_cos();
            [cx + side * cos * (radius - 1.0), cy + side * sin * (radius - 1.0)]
        };
        canvas.polygon(&[[cx, cy], edge(-1.05), edge(-0.62)], Color::WHITE.alpha(0.16));
    }

    let words = pill.x + DISC_BADGE + 10.0;
    canvas.text(words, pill.y + 7.0, Face::Label, accent, "IN THE DRIVE");
    canvas.text(words, pill.y + 27.0, Face::Body, Color::WHITE, &name);
    canvas.opacity = outer;
}

/// Where a card about work going on stands: at the top, or under Prism's
/// libraries at the right.
fn card_place(model: &Model, middle: f32, height: f32) -> Rect {
    let prism = model.config.theme == ThemeKind::Prism && !model.overlays.iter().any(|o| matches!(o, Overlay::Page(_)));
    // Under the disc's badge too, when there is one.
    let lower = if model.disc.is_some() { 70.0 } else { 0.0 };
    let (across, down) = if prism { (WIDTH - 284.0, middle + 68.0 + lower) } else { (WIDTH / 2.0, middle) };
    Rect::centered(across, down, 440.0, height)
}

/// The most rows of a menu on the screen at once.
const MENU_ROWS: usize = 11;

fn menu(canvas: &mut Canvas, model: &Model, title: &str, items: &[crate::app::MenuItem], selected: usize) {
    let palette = colours(model);
    let skin = skin(model);
    // A long menu scrolls to keep what is chosen in sight.
    let rows = items.len().min(MENU_ROWS);
    let first = selected.saturating_sub(rows / 2).min(items.len() - rows);
    // An update that is here can be deleted too: a line under the list says so.
    let here = |item: &crate::app::MenuItem| matches!(item.action, Action::UseUpdate(Some(_)));
    let deletes = model.download.is_none() && items.iter().any(here);
    // So can a trainer's file.
    let trainers = matches!(model.overlays.last(), Some(Overlay::Menu { kind: MenuKind::Trainers | MenuKind::Trainer(_), .. }));
    let kept = match model.overlays.last() {
        Some(Overlay::Menu { kind: MenuKind::Trainer(at), .. }) => model.trainers.shown.as_ref().and_then(|shown| shown.entries.get(*at)).is_some_and(|entry| entry.held.is_some()),
        _ => false,
    };
    // Notes are shorter lines, with room after the last before what can be chosen.
    let tall = |at: usize| match (items[at].note, items.get(at + 1).is_some_and(|next| !next.note)) {
        (true, true) => 40.0,
        (true, false) => 30.0,
        _ => 48.0,
    };
    let body: f32 = (first..first + rows).map(tall).sum();
    let height = 92.0 + body + if deletes || trainers { 36.0 } else { 0.0 };
    let widest = items.iter().map(|item| canvas.measure(Face::Body, &item.label) + canvas.measure(Face::Small, &item.value)).fold(0.0, f32::max);
    let rect = Rect::centered(WIDTH / 2.0, HEIGHT / 2.0, (widest + 124.0).clamp(520.0, 720.0), height);
    window(canvas, rect, title, palette, skin);
    if rows < items.len() {
        let track = Rect::new(rect.right() - 8.0, rect.y + 76.0, 4.0, body - 4.0);
        let step = track.h / items.len() as f32;
        canvas.round_rect(track, 2.0, skin.ink.alpha(0.12));
        canvas.round_rect(Rect::new(track.x, track.y + first as f32 * step, track.w, rows as f32 * step), 2.0, palette.base);
    }
    if deletes && items.get(selected).is_some_and(here) {
        legend(canvas, rect.x + 24.0, rect.bottom() - 30.0, skin.ink, &[(Key::A, "Use"), (Key::X, "Delete")]);
    }
    if trainers {
        let act = match items.get(selected).map(|item| &item.action) {
            Some(Action::ToggleCheat(..)) => "Turn on or off",
            Some(_) => "Select",
            None => "",
        };
        let mut keys = vec![(Key::A, act), (Key::B, "Back")];
        if kept {
            keys.push((Key::X, "Delete file"));
        }
        legend(canvas, rect.x + 24.0, rect.bottom() - 30.0, skin.ink, &keys);
    }
    let mut top = rect.y + 76.0;
    for (i, item) in items.iter().enumerate().skip(first).take(rows) {
        let line = Rect::new(rect.x + 12.0, top, rect.w - 24.0, 44.0);
        top += tall(i);
        if item.note {
            let text = canvas.fit(Face::Small, &item.label, line.w - 36.0);
            canvas.text(line.x + 18.0, line.y + 4.0, Face::Small, skin.ink.alpha(0.82), &text);
            continue;
        }
        let (ink, ink_dim) = row(canvas, line, i == selected, palette, skin);
        canvas.icon(item.icon, line.x + 28.0, line.cy(), 26.0, ink);
        let room = line.w - 74.0 - canvas.measure(Face::Small, &item.value) - 16.0;
        let label = canvas.fit(Face::Body, &item.label, room);
        canvas.text(line.x + 56.0, line.y + 7.0, Face::Body, ink, &label);
        if !item.value.is_empty() {
            canvas.text_right(line.right() - 18.0, line.y + 10.0, Face::Small, ink_dim, &item.value);
        }
        if let Some(fraction) = item.progress {
            let track = Rect::new(line.x + 56.0, line.bottom() - 6.0, line.w - 74.0, 5.0);
            bar(canvas, track, fraction, ink.alpha(0.22), ink);
        }
    }
}

/// `text` cut to fit `width` from its start, so that its end is kept.
fn fit_end(canvas: &Canvas, face: Face, text: &str, width: f32) -> String {
    if canvas.measure(face, text) <= width {
        return text.to_string();
    }
    let mut starts = text.char_indices().map(|(at, _)| at).skip(1);
    starts.find_map(|at| Some(format!("…{}", &text[at..])).filter(|cut| canvas.measure(face, cut) <= width)).unwrap_or_default()
}

fn file_window(canvas: &mut Canvas, model: &Model, manager: &FileManager) {
    let palette = colours(model);
    let skin = skin(model);
    let rect = Rect::new(190.0, 64.0, 900.0, 592.0);
    let start = if manager.picking { "Choose a game folder" } else { "File Manager" };
    let title = manager.dir.as_ref().map_or_else(|| start.to_string(), |d| d.display().to_string());
    let title = fit_end(canvas, Face::Heading, &title, rect.w - 64.0);
    window(canvas, rect, &title, palette, skin);
    if let Some(error) = &manager.error {
        canvas.text_center(rect.cx(), rect.y + 260.0, Face::Body, skin.dim, error);
    } else if manager.entries.is_empty() {
        let empty = if manager.picking { "No folders in here" } else { "This folder is empty" };
        canvas.text_center(rect.cx(), rect.y + 260.0, Face::Body, skin.dim, empty);
    }
    for (i, entry) in manager.entries.iter().enumerate().skip(manager.scroll).take(files::ROWS) {
        let y = rect.y + 74.0 + (i - manager.scroll) as f32 * 42.0;
        let line = Rect::new(rect.x + 12.0, y, rect.w - 36.0, 40.0);
        let (ink, ink_dim) = row(canvas, line, i == manager.cursor, palette, skin);
        let icon = match (manager.dir.is_none(), entry.is_dir) {
            (true, _) => Icon::Hdd,
            (false, true) => Icon::Folder,
            (false, false) => Icon::File,
        };
        canvas.icon(icon, line.x + 26.0, line.cy(), 26.0, ink);
        let name = canvas.fit(Face::Body, &entry.name, line.w - 200.0);
        canvas.text(line.x + 54.0, line.y + 5.0, Face::Body, ink, &name);
        if entry.size > 0 {
            canvas.text_right(line.right() - 14.0, line.y + 8.0, Face::Small, ink_dim, &size_text(entry.size));
        }
    }
    if manager.entries.len() > files::ROWS {
        let track = Rect::new(rect.right() - 18.0, rect.y + 74.0, 6.0, files::ROWS as f32 * 42.0 - 2.0);
        canvas.round_rect(track, 3.0, skin.ink.alpha(0.12));
        let total = manager.entries.len() as f32;
        let thumb = Rect::new(track.x, track.y + track.h * manager.scroll as f32 / total, 6.0, track.h * files::ROWS as f32 / total);
        canvas.round_rect(thumb, 3.0, palette.base);
    }
    let keys: &[(Key, &str)] = if manager.picking {
        &[(Key::A, "Open"), (Key::X, "Use this folder"), (Key::B, "Back")]
    } else {
        &[(Key::A, "Open"), (Key::Y, "Options"), (Key::B, "Back")]
    };
    legend(canvas, rect.x + 24.0, rect.bottom() - 26.0, skin.ink, keys);
}

fn system_window(canvas: &mut Canvas, model: &Model) {
    let palette = colours(model);
    let skin = skin(model);
    let info = &model.info;
    let readings = if info.temperatures.is_some() { 136.0 } else { 0.0 };
    let height = 82.0 + 3.0 * 36.0 + 8.0 + readings + model.volumes.len().min(4) as f32 * 34.0 + 18.0;
    let rect = Rect::centered(WIDTH / 2.0, HEIGHT / 2.0, 800.0, height);
    window(canvas, rect, "System Information", palette, skin);
    let mut y = rect.y + 82.0;
    let address = info.address.map_or_else(|| "Not connected".to_string(), |[a, b, c, d]| format!("{a}.{b}.{c}.{d}"));
    for (label, value) in [("Console", info.console.as_str()), ("Kernel", &info.kernel), ("Network", &address)] {
        canvas.text(rect.x + 32.0, y, Face::Body, skin.dim, label);
        canvas.text(rect.x + 200.0, y, Face::Body, skin.ink, value);
        y += 36.0;
    }
    y += 8.0;
    if let Some(t) = info.temperatures {
        for (i, (label, value)) in [("CPU", t.cpu), ("GPU", t.gpu), ("Memory", t.memory), ("Board", t.board)].iter().enumerate() {
            let tile = Rect::new(rect.x + 32.0 + i as f32 * 188.0, y, 172.0, 92.0);
            canvas.round_rect(tile, 10.0, skin.well);
            canvas.text(tile.x + 14.0, tile.y + 8.0, Face::Small, skin.dim, label);
            let colour = if *value >= 75.0 { Color::rgb(0xc8321e) } else { skin.ink };
            canvas.text(tile.x + 14.0, tile.y + 30.0, Face::Title, colour, &format!("{value:.0}°"));
        }
        y += 106.0;
        canvas.text(rect.x + 32.0, y, Face::Small, skin.dim, &format!("Fan {}%", t.fan));
        y += 30.0;
    }
    for volume in model.volumes.iter().take(4) {
        canvas.text(rect.x + 32.0, y, Face::Body, skin.ink, &volume.name);
        if volume.total > 0 {
            let bar = Rect::new(rect.x + 200.0, y + 9.0, 340.0, 12.0);
            canvas.round_rect(bar, 6.0, skin.ink.alpha(0.12));
            let used = 1.0 - volume.free as f32 / volume.total as f32;
            canvas.round_rect(Rect { w: (bar.w * used).max(12.0), ..bar }, 6.0, palette.base);
            let text = format!("{} free of {}", size_text(volume.free), size_text(volume.total));
            canvas.text(bar.right() + 16.0, y + 3.0, Face::Small, skin.dim, &text);
        }
        y += 34.0;
    }
}

fn copy_window(canvas: &mut Canvas, model: &Model, job: &files::CopyJob) {
    let palette = colours(model);
    let skin = skin(model);
    let rect = Rect::centered(WIDTH / 2.0, HEIGHT / 2.0, 560.0, 200.0);
    window(canvas, rect, "Copying", palette, skin);
    let name = canvas.fit(Face::Body, &job.name, rect.w - 60.0);
    canvas.text(rect.x + 30.0, rect.y + 80.0, Face::Body, skin.ink, &name);
    let bar = Rect::new(rect.x + 30.0, rect.y + 122.0, rect.w - 60.0, 14.0);
    canvas.round_rect(bar, 7.0, skin.ink.alpha(0.12));
    let fraction = if job.total == 0 { 0.0 } else { job.done as f32 / job.total as f32 };
    canvas.round_rect(Rect { w: (bar.w * fraction).max(14.0), ..bar }, 7.0, palette.base);
    let text = format!("{} of {}", size_text(job.done), size_text(job.total));
    canvas.text(rect.x + 30.0, rect.y + 150.0, Face::Small, skin.dim, &text);
    legend(canvas, rect.right() - 110.0, rect.bottom() - 30.0, skin.ink, &[(Key::B, "Stop")]);
}

/// "1 cover", "2 covers".
pub fn counted(count: usize, thing: &str) -> String {
    format!("{count} {thing}{}", if count == 1 { "" } else { "s" })
}

/// How far the fetching of game art has got: a small card at the top of the
/// screen, over any theme, while it runs.
pub fn draw_downloads(canvas: &mut Canvas, model: &Model) {
    // Once all is here, the card stays while it is being written.
    if model.downloading.is_none() && model.saving == 0 {
        return;
    }
    let palette = colours(model);
    let height = if model.on_usb { 99.0 } else { 78.0 };
    let rect = card_place(model, 7.0 + height / 2.0, height);
    canvas.shadow(rect.offset(0.0, 4.0), 12.0, 14.0, 0.35);
    canvas.round_rect(rect, 12.0, Color::rgb(0x1d2126).alpha(0.94));
    let (left, right) = (rect.x + 18.0, rect.right() - 18.0);
    if model.on_usb {
        canvas.text(left, rect.y + 70.0, Face::Small, Color::rgb(0xffc34d), "Flux is on a USB drive, so this is slower");
    }
    let Some(got) = model.downloading else {
        let waiting = format!("Saving to the drive: {} left", counted(model.saving, "file"));
        canvas.text(left, rect.y + 6.0, Face::Small, Color::WHITE, &waiting);
        canvas.text(left, rect.y + 32.0, Face::Small, Color::WHITE.alpha(0.70), "Stop now and the rest are downloaded again");
        return;
    };
    let doing = if got.fronts { "Getting small covers" } else { "Getting game art" };
    canvas.text(left, rect.y + 6.0, Face::Small, Color::WHITE, &format!("{doing}: {} of {} titles", got.done, got.total));
    let remaining = format!("{} left", got.total - got.done);
    canvas.text(right - canvas.measure(Face::Small, &remaining), rect.y + 6.0, Face::Small, Color::WHITE.alpha(0.70), &remaining);
    let bar = Rect::new(left, rect.y + 31.0, right - left, 6.0);
    canvas.round_rect(bar, 3.0, Color::WHITE.alpha(0.16));
    let fraction = got.done as f32 / got.total.max(1) as f32;
    if fraction > 0.0 {
        canvas.round_rect(Rect { w: (bar.w * fraction).max(6.0), ..bar }, 3.0, palette.base);
    }
    let saved = if got.fronts {
        "Whole covers and screenshots come next".to_string()
    } else {
        format!("Downloaded {} and {}", counted(got.covers, "cover"), counted(got.screenshots, "screenshot"))
    };
    canvas.text(left, rect.y + 45.0, Face::Small, Color::WHITE.alpha(0.70), &saved);
}

fn keyboard_window(canvas: &mut Canvas, model: &Model, naming: &Naming) {
    let palette = colours(model);
    let skin = skin(model);
    let rect = Rect::centered(WIDTH / 2.0, HEIGHT / 2.0, 760.0, 500.0);
    let title = match naming.of {
        Typing::Name(_) => "Rename",
        Typing::FtpPassword => "FTP password",
        Typing::StoreSearch => "Search",
        Typing::StoreEmail => "Internet Archive email",
        Typing::StorePassword => "Internet Archive password",
    };
    window(canvas, rect, title, palette, skin);
    let field = Rect::new(rect.x + 30.0, rect.y + 82.0, rect.w - 60.0, 48.0);
    canvas.round_rect(field, 8.0, skin.well);
    // The end of a long name is what is being typed.
    let typed = naming.keys.shown();
    let mut shown = typed.as_str();
    while canvas.measure(Face::Body, shown) > field.w - 40.0 {
        let mut rest = shown.chars();
        rest.next();
        shown = rest.as_str();
    }
    let end = field.x + 14.0 + canvas.measure(Face::Body, shown);
    canvas.text(field.x + 14.0, field.y + 9.0, Face::Body, skin.ink, shown);
    canvas.rect(Rect::new(end + 2.0, field.y + 10.0, 2.0, 28.0), palette.base);
    let top = field.bottom() + 16.0;
    let key = |canvas: &mut Canvas, at: Rect, chosen: bool, label: &str| {
        let (ink, _) = if chosen {
            row(canvas, at, true, palette, skin)
        } else {
            canvas.round_rect(at, 7.0, skin.well.alpha(0.75));
            (skin.ink, skin.dim)
        };
        canvas.text_center(at.cx(), at.y + 9.0, Face::Body, ink, label);
    };
    for line in 0..keyboard::ROWS.len() {
        for column in 0..10 {
            let Some(letter) = naming.keys.key(line, column) else { continue };
            let at = Rect::new(rect.x + 30.0 + column as f32 * 70.5, top + line as f32 * 56.0, 64.0, 48.0);
            key(canvas, at, naming.keys.row == line && naming.keys.column == column, &letter.to_string());
        }
    }
    let words = keyboard::WORDS.len() as f32;
    let across = (rect.w - 60.0 + 6.0) / words;
    for (column, word) in keyboard::WORDS.iter().enumerate() {
        let at = Rect::new(rect.x + 30.0 + column as f32 * across, top + keyboard::ROWS.len() as f32 * 56.0, across - 6.0, 48.0);
        let chosen = naming.keys.row == keyboard::ROWS.len() && naming.keys.column == column;
        // The key that swaps letters and marks says what it brings.
        let label = if column == 1 && naming.keys.marks { "Letters" } else { word };
        key(canvas, at, chosen || (column == 0 && naming.keys.shift) || (column == 1 && naming.keys.marks), label);
    }
    let mut hints = vec![(Key::A, "Type"), (Key::X, "Delete"), (Key::Y, "Space"), (Key::Start, "Done"), (Key::B, "Cancel")];
    if naming.keys.hidden {
        hints.insert(3, (Key::Rb, if naming.keys.reveal { "Hide" } else { "Show" }));
    }
    legend(canvas, rect.x + 30.0, rect.bottom() - 30.0, skin.ink, &hints);
}

/// The covers there are for a game, as pictures of their fronts.
fn cover_window(canvas: &mut Canvas, art: &mut Art, model: &Model, picker: &Picker) {
    let palette = colours(model);
    let skin = skin(model);
    let rect = Rect::new(60.0, 36.0, 1160.0, 648.0);
    window(canvas, rect, &format!("Cover for {}", picker.name), palette, skin);
    let wraps = picker.wraps();
    let said = match &picker.list {
        None => Some("Asking XboxUnity…".to_string()),
        Some(Err(why)) => Some(format!("The list could not be had: {why}")),
        Some(Ok(wraps)) => wraps.is_empty().then(|| "XboxUnity has no covers for this game".to_string()),
    };
    if let Some(said) = said {
        let said = canvas.fit(Face::Body, &said, rect.w - 80.0);
        canvas.text_center(rect.cx(), rect.y + 300.0, Face::Body, skin.dim, &said);
    }
    let (across, down) = (160.0, 218.0);
    let left = rect.cx() - (picker::COLUMNS as f32 * (across + 22.0) - 22.0) / 2.0;
    for (place, (at, wrap)) in wraps.iter().enumerate().skip(picker.first()).take(picker::COLUMNS * picker::ROWS).enumerate() {
        let tile = Rect::new(left + (place % picker::COLUMNS) as f32 * (across + 22.0), rect.y + 86.0 + (place / picker::COLUMNS) as f32 * 262.0, across, down);
        let chosen = at == picker.at;
        if chosen {
            canvas.shadow(tile.offset(0.0, 8.0), 10.0, 24.0, 0.45);
            canvas.round_rect(Rect::new(tile.x - 5.0, tile.y - 5.0, tile.w + 10.0, tile.h + 10.0), 11.0, palette.base);
        }
        match art.held(&wrap.front) {
            Some(picture) => {
                let texture = picture.sized(tile.w * canvas.scale(), tile.h * canvas.scale());
                canvas.rounded_image(tile, 7.0, texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE);
            }
            None => {
                canvas.round_rect(tile, 7.0, skin.ink.alpha(0.10));
                let coming = picker.fronts.get(at) != Some(&Some(false));
                canvas.text_center(tile.cx(), tile.cy() - 10.0, Face::Small, skin.dim, if coming { "Loading…" } else { "No picture" });
            }
        }
        if picker.current == Some(wrap.size) {
            let badge = Rect::new(tile.x + 8.0, tile.y + 8.0, canvas.measure(Face::Label, "IN USE") + 20.0, 26.0);
            canvas.round_rect(badge, 13.0, Color::rgb(0x0b0d12).alpha(0.88));
            canvas.text(badge.x + 10.0, badge.y + 3.0, Face::Label, Color::WHITE, "IN USE");
        }
        if picker.saving && chosen {
            canvas.round_rect(tile, 7.0, Color::BLACK.alpha(0.66));
            canvas.text_center(tile.cx(), tile.cy() - 10.0, Face::Small, Color::WHITE, "Downloading…");
        }
        let kind = if wrap.official { "Official" } else { "Custom" };
        let ink = if chosen { skin.ink } else { skin.dim };
        let under = tile.bottom() + 9.0;
        let after = tile.x + 2.0 + canvas.text(tile.x + 2.0, under, Face::Small, ink, kind);
        if wrap.rating > 0.0 {
            canvas.icon(Icon::Star, after + 18.0, under + 10.0, 15.0, Color::rgb(0xe0a40c));
            canvas.text(after + 29.0, under, Face::Small, ink, &format!("{:.0}", wrap.rating));
        }
        canvas.text_right(tile.right() - 2.0, under, Face::Small, skin.dim, &wrap.year);
    }
    let mut hints = vec![(Key::B, "Back")];
    if picker.picked {
        hints.insert(0, (Key::X, "Usual cover"));
    }
    if !wraps.is_empty() {
        hints.insert(0, (Key::A, "Use"));
        canvas.text_right(rect.right() - 28.0, rect.bottom() - 39.0, Face::Small, skin.dim, &format!("{} of {}", picker.at + 1, wraps.len()));
    }
    legend(canvas, rect.x + 28.0, rect.bottom() - 28.0, skin.ink, &hints);
}

pub fn draw_overlays(canvas: &mut Canvas, art: &mut Art, model: &Model) {
    // Only the topmost window and what it was opened from are drawn.
    for (depth, overlay) in model.overlays.iter().enumerate() {
        let top = depth + 1 == model.overlays.len();
        if !top && matches!(overlay, Overlay::Menu { .. }) {
            continue;
        }
        if !matches!(overlay, Overlay::Page(_) | Overlay::Store) {
            dim(canvas);
        }
        match overlay {
            Overlay::Menu { kind, selected } => {
                menu(canvas, model, &model.menu_title(kind), &model.menu_items(kind), *selected);
            }
            Overlay::Files(manager) => file_window(canvas, model, manager),
            Overlay::SystemInfo => system_window(canvas, model),
            Overlay::Copy(job) => copy_window(canvas, model, job),
            Overlay::Keyboard(naming) => keyboard_window(canvas, model, naming),
            Overlay::Covers(picker) => cover_window(canvas, art, model, picker),
            Overlay::Store => store::draw(canvas, art, model),
            // Drawn with the art it needs, before the windows over it.
            Overlay::Page(_) => {}
        }
    }
    let in_store = model.overlays.iter().any(|o| matches!(o, Overlay::Store));
    if !in_store {
        update_download(canvas, model);
    }
    store::card(canvas, model);
    if let Some(doing) = &model.busy {
        dim(canvas);
        let palette = colours(model);
        let skin = skin(model);
        let rect = Rect::centered(WIDTH / 2.0, HEIGHT / 2.0, 560.0, 140.0);
        window(canvas, rect, "Please wait", palette, skin);
        let doing = canvas.fit(Face::Body, doing, rect.w - 40.0);
        canvas.text_center(rect.cx(), rect.y + 86.0, Face::Body, skin.ink, &doing);
    }
    if let Some((message, left)) = &model.toast {
        let width = canvas.measure(Face::Body, message) + 90.0;
        // Above the download under way on Get Games.
        // Lower still over a menu, whose lines would be under it.
        let in_menu = matches!(model.overlays.last(), Some(Overlay::Menu { .. }));
        let y = if in_menu { 693.0 } else if in_store { 566.0 } else { 610.0 };
        let rect = Rect::centered(WIDTH / 2.0, y, width, 48.0);
        canvas.opacity = (left * 3.0).min(1.0);
        canvas.shadow(rect.offset(0.0, 6.0), 24.0, 18.0, 0.45);
        canvas.round_rect(rect, 24.0, Color::rgb(0x262b31).alpha(0.96));
        canvas.icon(Icon::Info, rect.x + 30.0, rect.cy(), 24.0, Color::WHITE);
        canvas.text_mid(rect.x + 54.0, rect.cy(), Face::Body, Color::WHITE, message);
        canvas.opacity = 1.0;
    }
}
