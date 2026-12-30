//! What is shown while Flux starts: its mark drawing itself in a stream of
//! light, in the accent colour.
//!
//! It is drawn from coloured triangles alone, with soft edges of its own, so
//! that it can be on screen before any font or picture has been loaded, and
//! can go on moving while they are.

use std::f32::consts::{FRAC_PI_2, TAU};

use xbox360_draw::draw::{DrawList, DrawState, Vertex};

use crate::app::{HEIGHT, WIDTH};
use crate::canvas::Color;
use crate::config::ThemeKind;
use crate::theme::{self, Palette};

/// The colour of the screen before anything is on it, as the splash begins.
pub const NIGHT: Color = Color::rgb(0x07080d);
/// Seconds the splash takes to give way to the dashboard.
pub const LEAVING: f32 = 0.45;

/// The middle of the mark, and the radius of its disc.
const MARK: [f32; 2] = [WIDTH / 2.0, 296.0];
const DISC: f32 = 76.0;
/// How thick the letter on it is.
const STEM: f32 = 17.0;
/// The top of the name under it, the height of its letters and their weight.
const NAME_TOP: f32 = 428.0;
const NAME_HEIGHT: f32 = 34.0;
const NAME_WEIGHT: f32 = 4.2;
/// The space between two letters of the name.
const TRACKING: f32 = 30.0;

type Point = [f32; 2];

/// From 0 to 1 over `length` seconds after `delay`, slowing as it arrives.
fn eased(time: f32, delay: f32, length: f32) -> f32 {
    let t = ((time - delay) / length).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// Gathers triangles in the 1280x720 screen's measure.
#[derive(Default)]
struct Painter {
    vertices: Vec<Vertex>,
    triangles: Vec<[u32; 3]>,
    scale: f32,
    origin: Point,
    opacity: f32,
}

impl Painter {
    fn vertex(&mut self, at: Point, color: Color) -> u32 {
        let position = [self.origin[0] + at[0] * self.scale, self.origin[1] + at[1] * self.scale];
        self.vertices.push(Vertex { position, color: color.alpha(self.opacity).premultiplied(), ..Vertex::default() });
        self.vertices.len() as u32 - 1
    }

    /// The width of a soft edge: a pixel.
    fn fringe(&self) -> f32 {
        1.0 / self.scale.max(0.001)
    }

    fn flush(&mut self, list: &mut DrawList) {
        // Only an index out of range or more than 2^32 vertices fail.
        let _ = list.push(DrawState::default(), &self.vertices, &self.triangles);
        self.vertices.clear();
        self.triangles.clear();
    }

    /// Joins rows of as many points each to those next to them.
    fn join(&mut self, first: u32, rows: u32, across: u32) {
        for row in 0..rows.saturating_sub(1) {
            for column in 0..across - 1 {
                let a = first + row * across + column;
                self.triangles.push([a, a + 1, a + across + 1]);
                self.triangles.push([a, a + across + 1, a + across]);
            }
        }
    }

    /// The whole screen, from `top` to `bottom`.
    fn screen(&mut self, top: Color, bottom: Color) {
        // Past the edges, which a screen of another shape shows.
        let first = self.vertex([-WIDTH, 0.0], top);
        self.vertex([2.0 * WIDTH, 0.0], top);
        self.vertex([2.0 * WIDTH, HEIGHT], bottom);
        self.vertex([-WIDTH, HEIGHT], bottom);
        self.triangles.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
    }

    /// A soft spot of light, `rx` and `ry` to its edges.
    fn glow(&mut self, [cx, cy]: Point, rx: f32, ry: f32, color: Color) {
        const AROUND: u32 = 40;
        const RINGS: u32 = 9;
        let first = self.vertices.len() as u32;
        let floor = (-4.0f32).exp();
        for ring in 0..RINGS {
            let r = ring as f32 / (RINGS - 1) as f32;
            let strength = ((-4.0 * r * r).exp() - floor) / (1.0 - floor);
            for step in 0..=AROUND {
                let (sin, cos) = (step as f32 / AROUND as f32 * TAU).sin_cos();
                self.vertex([cx + cos * rx * r, cy + sin * ry * r], color.alpha(strength));
            }
        }
        self.join(first, RINGS, AROUND + 1);
    }

    /// A ring from `inner` out to `outer`, soft on both sides, its colour
    /// taken from where each point is.
    fn ring(&mut self, [cx, cy]: Point, inner: f32, outer: f32, color: impl Fn(Point) -> Color) {
        const AROUND: u32 = 72;
        let fringe = self.fringe();
        let first = self.vertices.len() as u32;
        let radii = [(outer + fringe / 2.0, 0.0), ((outer - fringe / 2.0).max(0.0), 1.0), ((inner + fringe / 2.0).max(0.0), 1.0), ((inner - fringe / 2.0).max(0.0), if inner > 0.0 { 0.0 } else { 1.0 })];
        for (radius, alpha) in radii {
            for step in 0..=AROUND {
                let (sin, cos) = (step as f32 / AROUND as f32 * TAU).sin_cos();
                let at = [cx + cos * radius, cy + sin * radius];
                self.vertex(at, color(at).alpha(alpha));
            }
        }
        self.join(first, radii.len() as u32, AROUND + 1);
    }

    /// A line `width` thick through `path`, with round ends and sharp corners.
    /// With `joined` it starts square instead, to lie against another line
    /// without going over it, which would show as it fades.
    fn stroke(&mut self, path: &[Point], width: f32, color: Color, joined: bool) {
        const CAP: u32 = 6;
        let (half, fringe) = (width / 2.0, self.fringe());
        let along = |a: Point, b: Point| {
            let (x, y) = (b[0] - a[0], b[1] - a[1]);
            let length = (x * x + y * y).sqrt().max(0.0001);
            [x / length, y / length]
        };
        if path.len() < 2 {
            return;
        }
        let first = self.vertices.len() as u32;
        let mut rows = 0;
        let clear = color.alpha(0.0);
        // One cross-section: its middle, the way out to one side for each
        // unit of width, and the share of the width it has.
        let mut row = |painter: &mut Self, [x, y]: Point, [nx, ny]: Point, inner: f32, outer: f32, ahead: [f32; 2], beyond: [f32; 2]| {
            painter.vertex([x + beyond[0] + nx * outer, y + beyond[1] + ny * outer], clear);
            painter.vertex([x + ahead[0] + nx * inner, y + ahead[1] + ny * inner], color);
            painter.vertex([x + ahead[0] - nx * inner, y + ahead[1] - ny * inner], color);
            painter.vertex([x + beyond[0] - nx * outer, y + beyond[1] - ny * outer], clear);
            rows += 1;
        };
        let (core, soft) = (half - fringe / 2.0, half + fringe / 2.0);
        let last = path.len() - 1;
        for (at, &point) in path.iter().enumerate() {
            if at == 0 && joined {
                let way = along(point, path[1]);
                row(self, point, [-way[1], way[0]], core, soft, [0.0; 2], [0.0; 2]);
            } else if at == 0 || at == last {
                let way = if at == 0 { along(point, path[1]) } else { along(path[last - 1], point) };
                let normal = [-way[1], way[0]];
                // Backwards off the start, forwards off the end.
                let out = if at == 0 { -1.0 } else { 1.0 };
                for step in 0..=CAP {
                    let step = if at == 0 { CAP - step } else { step };
                    let (sin, cos) = (step as f32 / CAP as f32 * FRAC_PI_2).sin_cos();
                    let reach = |radius: f32| [way[0] * out * radius * sin, way[1] * out * radius * sin];
                    row(self, point, normal, core * cos, soft * cos, reach(core), reach(soft));
                }
            } else {
                let (before, after) = (along(path[at - 1], point), along(point, path[at + 1]));
                let (a, b) = ([-before[1], before[0]], [-after[1], after[0]]);
                // The corner's point is where the two edges meet.
                let grow = 1.0 / (1.0 + a[0] * b[0] + a[1] * b[1]).max(0.35);
                let normal = [(a[0] + b[0]) * grow, (a[1] + b[1]) * grow];
                row(self, point, normal, core, soft, [0.0; 2], [0.0; 2]);
            }
        }
        self.join(first, rows, 4);
    }
}

/// The first `share` of the way along `path`.
fn part(path: &[Point], share: f32) -> Vec<Point> {
    let lengths: Vec<f32> = path.windows(2).map(|pair| ((pair[1][0] - pair[0][0]).powi(2) + (pair[1][1] - pair[0][1]).powi(2)).sqrt()).collect();
    let mut left = lengths.iter().sum::<f32>() * share.clamp(0.0, 1.0);
    if left <= 0.0 {
        return Vec::new();
    }
    let mut taken = vec![path[0]];
    for (pair, length) in path.windows(2).zip(lengths) {
        let t = (left / length.max(0.0001)).min(1.0);
        taken.push([pair[0][0] + (pair[1][0] - pair[0][0]) * t, pair[0][1] + (pair[1][1] - pair[0][1]) * t]);
        left -= length;
        if left <= 0.0 {
            break;
        }
    }
    taken
}

/// Flux's letters, one unit high: how wide each is, and its strokes.
fn letter(letter: char) -> (f32, Vec<Vec<Point>>) {
    // Where a bar starts that lies against an upright.
    let against = NAME_WEIGHT / 2.0 / NAME_HEIGHT;
    match letter {
        'F' => (0.66, vec![vec![[0.66, 0.0], [0.0, 0.0], [0.0, 1.0]], vec![[against, 0.48], [0.54, 0.48]]]),
        'L' => (0.62, vec![vec![[0.0, 0.0], [0.0, 1.0], [0.62, 1.0]]]),
        'U' => {
            let mut path = vec![[0.0, 0.0]];
            path.extend((0..=12).map(|step| {
                let (sin, cos) = (step as f32 / 12.0 * std::f32::consts::PI).sin_cos();
                [0.38 - 0.38 * cos, 0.62 + 0.38 * sin]
            }));
            path.push([0.76, 0.0]);
            (0.76, vec![path])
        }
        _ => (0.74, vec![vec![[0.0, 0.0], [0.74, 1.0]], vec![[0.74, 0.0], [0.0, 1.0]]]),
    }
}

pub struct Splash {
    palette: Palette,
    painter: Painter,
}

impl Splash {
    /// In the colour the `accent` setting names.
    pub fn new(accent: u8) -> Self {
        Self { palette: theme::palette(ThemeKind::Prism, accent), painter: Painter::default() }
    }

    /// Adds the splash to `list`, for a screen of `width` by `height`, `time`
    /// seconds after it began. `leaving` goes from 0 to 1 as it gives way to
    /// what is under it.
    pub fn draw(&mut self, list: &mut DrawList, width: u32, height: u32, time: f32, leaving: f32) {
        let leaving = leaving.clamp(0.0, 1.0);
        if leaving >= 1.0 {
            return;
        }
        let scale = (width as f32 / WIDTH).min(height as f32 / HEIGHT);
        self.painter.scale = scale;
        self.painter.origin = [(width as f32 - WIDTH * scale) / 2.0, (height as f32 - HEIGHT * scale) / 2.0];
        let gone = leaving * leaving * (3.0 - 2.0 * leaving);
        self.night(list, time, 1.0 - gone);
        self.stream(list, time, (1.0 - gone).powf(1.5), gone);
        // The mark comes towards the viewer as it goes, and goes first.
        let fading = (1.0 - gone * 1.35).max(0.0);
        self.mark(list, time, fading, 1.0 + gone * 0.32);
        self.name(list, time, fading, gone);
        self.waiting(list, time, fading);
    }

    /// The dark, warming to the accent colour.
    fn night(&mut self, list: &mut DrawList, time: f32, opacity: f32) {
        let Palette { light, base, dark } = self.palette;
        let painter = &mut self.painter;
        painter.opacity = opacity;
        let lit = eased(time, 0.0, 1.1);
        painter.screen(NIGHT.mix(dark, 0.20 * lit), NIGHT);
        let breath = 1.0 + 0.05 * (time * 1.7).sin();
        painter.glow(MARK, 620.0 * breath, 400.0 * breath, base.alpha(0.34 * lit));
        painter.glow([MARK[0], MARK[1] + 6.0], 240.0, 220.0, light.alpha(0.17 * lit));
        painter.glow([180.0, 760.0], 700.0, 420.0, base.mix(dark, 0.3).alpha(0.30 * lit));
        painter.glow([1140.0, -30.0], 620.0, 360.0, dark.mix(base, 0.5).alpha(0.26 * lit));
        painter.flush(list);
    }

    /// Lines of light that fan in from the edges and pass through the mark.
    fn stream(&mut self, list: &mut DrawList, time: f32, opacity: f32, gone: f32) {
        const LINES: usize = 11;
        const STEPS: usize = 64;
        let Palette { light, base, .. } = self.palette;
        let painter = &mut self.painter;
        painter.opacity = opacity;
        let fringe = painter.fringe();
        for line in 0..LINES {
            // From -1, the highest, to 1.
            let place = line as f32 / (LINES - 1) as f32 * 2.0 - 1.0;
            let seed = (line as f32 * 0.618_034).fract();
            // Each arrives from the sides, a little after the one before.
            let arrived = eased(time, 0.05 + seed * 0.4, 0.9);
            let color = base.mix(light, seed);
            let height = |x: f32| {
                let out = ((x - MARK[0]) / (WIDTH / 2.0)).abs().min(1.4);
                let spread = (8.0 + 205.0 * out.powf(1.7)) * (1.0 + gone * 0.7);
                let sway = (x * 0.0071 + time * 1.15 + seed * TAU).sin() * 20.0 + (x * 0.0138 - time * 0.83 + place * 2.3).sin() * 9.0;
                MARK[1] + place * spread + sway * (0.15 + out)
            };
            let strong = 0.20 + 0.32 * (1.0 - place.abs()) * (0.5 + seed * 0.5);
            // A bright stretch running along it, inwards from either side.
            let run = (time * (0.20 + seed * 0.16) + seed).fract() * 1.3;
            let first = painter.vertices.len() as u32;
            for step in 0..=STEPS {
                let x = step as f32 / STEPS as f32 * WIDTH;
                let inwards = 1.0 - ((x - MARK[0]) / (WIDTH / 2.0)).abs();
                let reached = ((inwards - (1.0 - arrived) * 1.25) * 4.0 + 1.0).clamp(0.0, 1.0);
                // Faint at the screen's edge, and hidden by the disc's glow.
                let along = (inwards * 3.0).clamp(0.0, 1.0) * 0.8 + 0.2;
                let pulse = (1.0 - ((inwards - run) * 7.0).abs()).max(0.0);
                let alpha = (strong * along + pulse * pulse * 0.55) * reached;
                let ink = color.mix(Color::WHITE, pulse * 0.5);
                let y = height(x);
                let thick = 0.8 + 1.4 * seed;
                // A thread, with a soft light round it.
                painter.vertex([x, y - 11.0], ink.alpha(0.0));
                painter.vertex([x, y - thick / 2.0 - fringe / 2.0], ink.alpha(alpha * 0.22));
                painter.vertex([x, y - thick / 2.0 + fringe / 2.0], ink.alpha(alpha));
                painter.vertex([x, y + thick / 2.0 - fringe / 2.0], ink.alpha(alpha));
                painter.vertex([x, y + thick / 2.0 + fringe / 2.0], ink.alpha(alpha * 0.22));
                painter.vertex([x, y + 11.0], ink.alpha(0.0));
            }
            painter.join(first, STEPS as u32 + 1, 6);
        }
        painter.flush(list);
    }

    /// Flux's own letter on its disc, drawn stroke by stroke.
    fn mark(&mut self, list: &mut DrawList, time: f32, opacity: f32, grown: f32) {
        let Palette { light, base, dark } = self.palette;
        let painter = &mut self.painter;
        painter.opacity = opacity;
        // The disc swells into being, a little past its size and back.
        let t = (time / 0.6).clamp(0.0, 1.0);
        let size = (1.0 + 2.2 * (t - 1.0).powi(3) + 1.2 * (t - 1.0).powi(2)) * grown;
        if size <= 0.02 {
            return;
        }
        let [cx, cy] = MARK;
        let radius = DISC * size;
        painter.glow([cx, cy + 16.0 * size], radius * 1.9, radius * 1.9, Color::BLACK.alpha(0.55));
        painter.glow(MARK, radius * 2.3, radius * 2.3, light.alpha(0.30));
        // One ring leaves it as the letter is finished.
        let rung = ((time - 0.75) / 1.1).clamp(0.0, 1.0);
        if rung > 0.0 && rung < 1.0 {
            let out = radius + 150.0 * (1.0 - (1.0 - rung).powi(2));
            painter.ring(MARK, out - 2.0, out, |_| light.alpha((1.0 - rung).powi(2) * 0.6));
        }
        let shade = base.mix(dark, 0.45);
        painter.ring(MARK, 0.0, radius, |[x, y]| {
            let down = (((y - cy) + (x - cx) * 0.35) / radius * 0.5 + 0.5).clamp(0.0, 1.0);
            light.mix(shade, down)
        });
        // Light caught along its upper rim.
        painter.ring(MARK, radius - 2.2 * size, radius - 0.6 * size, |[_, y]| {
            Color::WHITE.alpha(0.08 + 0.42 * ((cy - y) / radius).clamp(0.0, 1.0))
        });
        // Setup's letter: the upright and the top in one movement, round the
        // corner, and then the bar.
        let at = |x: f32, y: f32| [cx + x * size, cy + y * size];
        let mut spine = vec![at(-20.0, 37.0)];
        spine.extend((0..=6).map(|step| {
            let (sin, cos) = (step as f32 / 6.0 * FRAC_PI_2).sin_cos();
            at(-11.0 - 9.0 * cos, -28.0 - 9.0 * sin)
        }));
        spine.push(at(27.0, -37.0));
        painter.stroke(&part(&spine, eased(time, 0.18, 0.55)), STEM * size, Color::WHITE, false);
        let bar = [at(-20.0 + STEM / 2.0, -2.0), at(17.0, -2.0)];
        painter.stroke(&part(&bar, eased(time, 0.55, 0.3)), STEM * size, Color::WHITE, true);
        painter.flush(list);
    }

    /// The name, a letter rising after another.
    fn name(&mut self, list: &mut DrawList, time: f32, opacity: f32, gone: f32) {
        let painter = &mut self.painter;
        let letters: Vec<(f32, Vec<Vec<Point>>)> = "FLUX".chars().map(letter).collect();
        let spacing = TRACKING * (1.0 + gone * 0.6);
        let wide: f32 = letters.iter().map(|(width, _)| width * NAME_HEIGHT).sum::<f32>() + spacing * (letters.len() - 1) as f32;
        let mut x = MARK[0] - wide / 2.0;
        for (n, (width, strokes)) in letters.into_iter().enumerate() {
            let arrived = eased(time, 0.42 + n as f32 * 0.09, 0.55);
            painter.opacity = opacity * arrived;
            let top = NAME_TOP + (1.0 - arrived) * 18.0;
            if arrived > 0.0 {
                for path in strokes {
                    // The one stroke that lies against another starts beside it.
                    let joined = n == 0 && path[0][0] > 0.0 && path[0][1] > 0.0;
                    let path: Vec<Point> = path.iter().map(|&[u, v]| [x + u * NAME_HEIGHT, top + v * NAME_HEIGHT]).collect();
                    painter.stroke(&path, NAME_WEIGHT, Color::WHITE, joined);
                }
            }
            x += width * NAME_HEIGHT + spacing;
        }
        painter.flush(list);
    }

    /// A light going to and fro, if there is any waiting to do.
    fn waiting(&mut self, list: &mut DrawList, time: f32, opacity: f32) {
        const HALF: f32 = 90.0;
        let light = self.palette.light;
        let painter = &mut self.painter;
        painter.opacity = opacity * eased(time, 1.1, 0.6);
        if painter.opacity <= 0.0 {
            return;
        }
        let y = NAME_TOP + NAME_HEIGHT + 58.0;
        painter.stroke(&[[MARK[0] - HALF, y], [MARK[0] + HALF, y]], 3.0, Color::WHITE.alpha(0.10), false);
        let at = MARK[0] + (time * 2.6).sin() * (HALF - 26.0);
        painter.glow([at, y], 44.0, 14.0, light.alpha(0.55));
        painter.stroke(&[[at - 22.0, y], [at + 22.0, y]], 3.0, light.mix(Color::WHITE, 0.35), false);
        painter.flush(list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(time: f32, leaving: f32) -> DrawList {
        let mut list = DrawList::new();
        Splash::new(0).draw(&mut list, 1280, 720, time, leaving);
        list
    }

    #[test]
    fn it_is_a_small_frame_that_covers_the_screen_until_it_has_left() {
        for time in [0.0, 0.3, 1.0, 3.0, 90.0] {
            let list = drawn(time, 0.0);
            // A renderer's arena holds about 58000 triangles.
            assert!(!list.triangles().is_empty() && list.triangles().len() < 16_000);
            assert!(list.vertices().iter().all(|v| v.position.iter().all(|at| at.is_finite())));
        }
        assert!(drawn(2.0, 1.0).triangles().is_empty());
    }

    #[test]
    fn it_begins_as_the_plain_colour_the_screen_is_filled_with() {
        // Every corner there is at the start is that colour or clear.
        let night = NIGHT.premultiplied();
        let list = drawn(0.0, 0.0);
        let clear = |v: &Vertex| [v.color.red(), v.color.green(), v.color.blue(), v.color.alpha()] == [0; 4];
        assert!(list.vertices().iter().all(|v| v.color == night || clear(v)));
    }

    #[test]
    fn a_part_of_a_path_ends_partway_along_it() {
        let path = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]];
        assert!(part(&path, 0.0).is_empty());
        assert_eq!(part(&path, 0.75), [[0.0, 0.0], [10.0, 0.0], [10.0, 5.0]]);
        assert_eq!(part(&path, 1.0), path);
    }
}
