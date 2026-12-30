//! Four more ways to lay out a library, after Aurora's: an aisle of spines
//! going into the distance, a carousel, a line, and a bookshelf. They all go
//! round: past the last game comes the first again.

use std::f32::consts::FRAC_PI_2;
use std::time::Instant;

use crate::app::{Model, WIDTH};
use crate::art::Art;
use crate::assets::Icon;
use crate::canvas::{length, Canvas, Color, Rect, Warp};
use crate::case_art::TOP_MARGIN;
use crate::config::{BoxStyle, GameList};
use crate::library::{Category, Game};
use crate::theme;

/// Where a theme puts a layout: scaled by `k` about the middle of the screen,
/// then moved.
#[derive(Clone, Copy)]
pub struct Stage {
    pub k: f32,
    pub dx: f32,
    pub dy: f32,
}

impl Stage {
    fn x(self, x: f32) -> f32 {
        WIDTH / 2.0 + (x - WIDTH / 2.0) * self.k + self.dx
    }

    fn y(self, y: f32) -> f32 {
        360.0 + (y - 360.0) * self.k + self.dy
    }
}

/// The height of the floor behind a layout, where a theme draws one.
pub fn floor(list: GameList) -> f32 {
    match list {
        GameList::Aisle => 90.0,
        GameList::Bookshelf => BOOK_CY + BOOK_H / 2.0,
        _ => 440.0,
    }
}

/// Draws `games` with the one at `pos` chosen, all of it `fade` opaque.
pub fn draw(canvas: &mut Canvas, art: &mut Art, model: &Model, games: &[usize], pos: f32, fade: f32, stage: Stage) {
    if games.is_empty() {
        return;
    }
    let mut scene = Scene { canvas, art, model, games, pos, fade, stage };
    match model.config.game_list() {
        GameList::Aisle => {
            let began = Instant::now();
            scene.aisle();
            *scene.canvas.aisle.get_or_insert_default() += began.elapsed();
        }
        GameList::Carousel => scene.carousel(),
        GameList::Lineup => scene.lineup(),
        _ => scene.bookshelf(),
    }
    scene.canvas.opacity = 1.0;
}

struct Scene<'a, 'b> {
    canvas: &'a mut Canvas<'b>,
    art: &'a mut Art,
    model: &'a Model,
    games: &'a [usize],
    pos: f32,
    fade: f32,
    stage: Stage,
}

/// How far out of its shelf the game `d` places from the chosen one is.
fn out(d: f32) -> f32 {
    let t = (1.0 - d.abs()).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The value at `at` places along a table of one value a place.
fn along(table: &[f32], at: f32) -> f32 {
    let from = (at as usize).min(table.len() - 2);
    lerp(table[from], table[from + 1], (at - from as f32).min(1.0))
}

// The aisle: cases stood along a line running from the near right to the far
// left, seen by a level eye above them. Lengths are a real case's, in
// millimetres: across (x), down (y) and away (z) from the eye.
const FOCAL: f32 = 1354.0;
/// The height on screen that is level with the eye.
const HORIZON: f32 = -25.0;
/// Which way the line runs, away from the viewer: x and z.
const LINE: [f32; 2] = [-0.459, 0.888];
/// Square to the line, from a spine into the shelf.
const INTO: [f32; 2] = [LINE[1], -LINE[0]];
/// The middle of the chosen game's spine as it stands on the shelf.
const SLOT: [f32; 2] = [90.0, 1072.0];
/// How far below the eye the shelf stands.
const SHELF_Y: f32 = 356.0;
/// A case, as coverflow's: width, height and thickness.
const CASE: [f32; 3] = [135.0, 135.0 * theme::CASE_HEIGHT, 135.0 * theme::CASE_DEPTH];
/// From one case on the shelf to the next: they touch.
const PITCH: f32 = CASE[2];
/// Flat pieces to a quarter turn of a rounded edge.
const ROUND: usize = 4;
/// How far a rounded edge laps over the face it starts from, as a part of half
/// the case's height. The faces are drawn in strips, and edges that only meet
/// leave pinholes between them.
const LAP: f32 = 0.004;
/// How far the edges of a case round off: from its ends, from its top and
/// from its covers. On the shelf the covers' are left square, the cases
/// touching; they round off as one comes out.
const BEVEL: [f32; 3] = [4.6, 5.0, 1.4];
/// As much of that as shows on the shelf, where the next cases hide the rest.
const SHELF_BEVEL: [f32; 2] = [3.0, 3.4];
/// How thick on screen, in pixels, a case must be for its top to be a picture.
const FINE_TOP: f32 = 5.0;
/// Where the light comes from: above, before and a little to the left.
const LIGHT: [f32; 3] = [-0.35, -0.80, -0.48];
/// Where the game taken off the shelf stands: left of the eye, so turned well
/// past facing it for its spine to show.
const AISLE_HERO: Pose = Pose { x: -160.0, y: 223.0, z: 804.0, yaw: 0.62 };
/// Cases farther down the line than this, in places from the chosen one, may be
/// drawn from the smallest copies of their covers. The one right behind the
/// chosen one is not yet: its front shows through the gap.
const FAR: f32 = -1.5;
/// How far a case slides out, and for how much of its way, before it turns.
const PULL: f32 = 160.0;
const SLIDE: f32 = 0.35;

/// Where a case is: its middle, and its turn about the upright, 0 with the
/// front to the viewer.
#[derive(Clone, Copy)]
struct Pose {
    x: f32,
    y: f32,
    z: f32,
    yaw: f32,
}

impl Pose {
    /// Standing on the shelf, `along` places farther than the chosen one.
    fn shelved(along: f32) -> Self {
        let out = [0, 1].map(|i| SLOT[i] + LINE[i] * along * PITCH + INTO[i] * CASE[0] / 2.0);
        Self { x: out[0], y: SHELF_Y - CASE[1] / 2.0, z: out[1], yaw: INTO[1].atan2(INTO[0]) }
    }

    fn towards(self, to: Self, t: f32) -> Self {
        Self { x: lerp(self.x, to.x, t), y: lerp(self.y, to.y, t), z: lerp(self.z, to.z, t), yaw: lerp(self.yaw, to.yaw, t) }
    }

    fn turned(self) -> Turned {
        // Its own directions: along its front towards the side it opens at,
        // down, and out of its front.
        let (sin, cos) = self.yaw.sin_cos();
        Turned { centre: [self.x, self.y, self.z], axes: [[cos, 0.0, sin], [0.0, 1.0, 0.0], [sin, 0.0, -cos]] }
    }
}

/// A case in its place with its turn worked out, which all its points need.
#[derive(Clone, Copy)]
struct Turned {
    centre: [f32; 3],
    axes: [[f32; 3]; 3],
}

impl Turned {
    /// The place in the room of a point of the case: across its front, down
    /// and out of it, each -1 to 1 from one side of it to the other.
    fn room(self, v: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| self.centre[i] + (0..3).map(|axis| v[axis] * CASE[axis] / 2.0 * self.axes[axis][i]).sum::<f32>())
    }

    /// Where that point is on screen.
    fn point(self, stage: Stage, v: [f32; 3]) -> [f32; 2] {
        let [x, y, z] = self.room(v);
        let z = z.max(1.0);
        [stage.x(WIDTH / 2.0 + FOCAL * x / z), stage.y(HORIZON + FOCAL * y / z)]
    }

    /// The way a part of the surface facing along `v` faces in the room.
    fn normal(self, v: [f32; 3]) -> [f32; 3] {
        unit(std::array::from_fn(|i| (0..3).map(|axis| v[axis] * self.axes[axis][i]).sum()))
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let length = dot(v, v).sqrt().max(0.001);
    v.map(|a| a / length)
}

/// `plastic` facing along `normal` at `at`: lit, and shining where it turns the
/// light back to the eye.
fn lit(plastic: Color, normal: [f32; 3], at: [f32; 3]) -> Color {
    let bright = 0.50 + 0.68 * dot(normal, unit(LIGHT)).max(0.0);
    let colour = if bright < 1.0 { plastic.mix(Color::BLACK, 1.0 - bright) } else { plastic.mix(Color::WHITE, bright - 1.0) };
    let light = unit(LIGHT);
    let eye = unit(at.map(|a| -a));
    let between = unit(std::array::from_fn(|i| light[i] + eye[i]));
    colour.mix(Color::WHITE, 0.32 * dot(normal, between).max(0.0).powi(12))
}

/// Whether a face with these corners is turned toward the viewer.
fn facing([a, b, c, _]: [[f32; 2]; 4]) -> bool {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.5
}

/// A case with its edges rounded off by `bevel`: a flat face on each side, a
/// quarter round along each edge and an eighth of a ball at each corner.
#[derive(Clone, Copy)]
struct Shape {
    pose: Turned,
    stage: Stage,
    /// How far in from the sides the flat faces stop, as parts of the case.
    inset: [f32; 3],
    /// The plastic of the front's face at its top and foot, as drawn: the
    /// rounded edges start from it, so that no line shows where they meet.
    rim: [Color; 2],
}

impl Shape {
    fn new(pose: Turned, stage: Stage, bevel: [f32; 3]) -> Self {
        Self { pose, stage, inset: std::array::from_fn(|i| 1.0 - 2.0 * bevel[i] / CASE[i]), rim: [Color::BLACK; 2] }
    }

    /// `colour`, `y` down the case, turned towards the front's colour there by
    /// how much it looks out of the front.
    fn framed(self, colour: Color, y: f32, outward: f32) -> Color {
        let rim = self.rim[0].mix(self.rim[1], ((y + 1.0) / 2.0).clamp(0.0, 1.0));
        colour.mix(rim, outward.max(0.0).powi(2))
    }

    /// Which way the rounded surface really faces where it is called
    /// `towards`: the edges are far shallower into the case than across it.
    fn surface_normal(self, at: [f32; 3], towards: [f32; 3]) -> [f32; 3] {
        let radius: [f32; 3] = std::array::from_fn(|i| (1.0 - self.inset[i]) * CASE[i]);
        self.pose.normal(std::array::from_fn(|i| at[i] * towards[i] * radius[(i + 1) % 3] * radius[(i + 2) % 3]))
    }

    /// The corner of the flat face across `axis` nearest the case's corner
    /// `at`, whose parts are each -1 or 1.
    fn vertex(self, axis: usize, at: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| if i == axis { at[i] } else { at[i] * self.inset[i] })
    }

    /// A corner of the front, which reaches right to the spine.
    fn front_vertex(self, at: [f32; 3]) -> [f32; 3] {
        let mut v = self.vertex(2, at);
        if at[0] < 0.0 {
            v[0] = -1.0;
        }
        v
    }

    /// A corner of the spine, which reaches right to the front.
    fn spine_vertex(self, at: [f32; 3]) -> [f32; 3] {
        let mut v = self.vertex(0, at);
        if at[2] > 0.0 {
            v[2] = 1.0;
        }
        v
    }

    /// A flat face's corners, given those of the case it is nearest to.
    fn face(self, axis: usize, corners: [[f32; 3]; 4]) -> [[f32; 2]; 4] {
        corners.map(|at| self.pose.point(self.stage, self.vertex(axis, at)))
    }

    /// Fills a piece of the surface, facing along `towards`, if it is turned to
    /// the eye. The foot of it, on the shelf, is in shade.
    fn piece(self, canvas: &mut Canvas, plastic: Color, towards: [f32; 3], points: [[f32; 3]; 4]) {
        let normal = self.pose.normal(towards);
        let room = points.map(|v| self.pose.room(v));
        let middle: [f32; 3] = std::array::from_fn(|i| room.iter().map(|p| p[i]).sum::<f32>() / 4.0);
        if dot(normal, middle) >= 0.0 {
            return;
        }
        self.shaded(canvas, points, [lit(plastic, normal, middle); 4]);
    }

    fn shaded(self, canvas: &mut Canvas, points: [[f32; 3]; 4], colours: [Color; 4]) {
        let colours = std::array::from_fn(|i| colours[i].mix(Color::BLACK, 0.28 * points[i][1].max(0.0)));
        canvas.quad(points.map(|v| self.pose.point(self.stage, v)), colours);
    }

    /// The point of the rounded surface by the case's corner `at` that faces
    /// along `towards`, a direction of length one with no part negative.
    fn rounded(self, at: [f32; 3], towards: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|i| at[i] * (self.inset[i] + (1.0 - self.inset[i]) * towards[i]))
    }

    /// The direction `turn` of the `ROUND` parts of the way from the one the
    /// face across `from` looks in to the one across `to` does.
    fn turned(from: usize, to: usize, turn: usize) -> [f32; 3] {
        let (sin, cos) = (turn as f32 / ROUND as f32 * FRAC_PI_2).sin_cos();
        std::array::from_fn(|i| if i == from { cos } else if i == to { sin } else { 0.0 })
    }

    /// Fills a piece of a rounded surface, each corner given as the case's
    /// corner it is by and the way it faces, and shaded by that.
    fn smooth(self, canvas: &mut Canvas, plastic: Color, points: [([f32; 3], [f32; 3]); 4]) {
        let surface = points.map(|(at, towards)| self.rounded(at, towards));
        let room = surface.map(|v| self.pose.room(v));
        let middle: [f32; 3] = std::array::from_fn(|i| room.iter().map(|p| p[i]).sum::<f32>() / 4.0);
        let real = points.map(|(at, towards)| self.surface_normal(at, towards));
        let facing: [f32; 3] = std::array::from_fn(|i| real.iter().map(|n| n[i]).sum::<f32>());
        if dot(facing, middle) >= 0.0 {
            return;
        }
        // Lit as if the edge were as deep as it is wide, which grades evenly.
        let colours = std::array::from_fn(|i| {
            let (at, towards) = points[i];
            let normal = self.pose.normal(std::array::from_fn(|i| at[i] * towards[i]));
            let y = surface[i][1];
            let colour = lit(plastic, normal, room[i]).mix(Color::BLACK, 0.28 * y.max(0.0));
            if at[2] > 0.0 { self.framed(colour, y, towards[2]) } else { colour }
        });
        canvas.quad(surface.map(|v| self.pose.point(self.stage, v)), colours);
    }

    /// The quarter round between the faces across `from` and `to`, along the
    /// case from its corner `one` to its corner `other`.
    fn fillet(self, canvas: &mut Canvas, plastic: Color, [one, other]: [[f32; 3]; 2], from: usize, to: usize) {
        for turn in 0..ROUND {
            let [a, b] = [turn, turn + 1].map(|turn| Self::turned(from, to, turn));
            self.smooth(canvas, plastic, [(one, a), (other, a), (other, b), (one, b)]);
        }
    }

    /// The rounded corner of the case at `at`.
    fn corner(self, canvas: &mut Canvas, plastic: Color, at: [f32; 3]) {
        for up in 0..ROUND {
            let [low, high] = [up, up + 1].map(|turn| (turn as f32 / ROUND as f32 * FRAC_PI_2).sin_cos());
            for round in 0..ROUND {
                let [a, b] = [round, round + 1].map(|turn| (turn as f32 / ROUND as f32 * FRAC_PI_2).sin_cos());
                // Round from the end to the cover, and over toward the top.
                let towards = |(around_sin, around_cos): (f32, f32), (over_sin, over_cos): (f32, f32)| [around_cos * over_cos, over_sin, around_sin * over_cos];
                self.smooth(canvas, plastic, [(at, towards(a, low)), (at, towards(b, low)), (at, towards(b, high)), (at, towards(a, high))]);
            }
        }
    }

    /// The front's edge along the top (`d` -1) or the foot (1), which at the
    /// spine's end turns with what is there.
    fn front_edge(self, canvas: &mut Canvas, plastic: Color, d: f32) {
        let (near, far) = ([-1.0, d, 1.0], [1.0, d, 1.0]);
        for turn in 0..ROUND {
            let [a, b] = [turn, turn + 1].map(|turn| Self::turned(2, 1, turn));
            let surface = [(near, a), (far, a), (far, b), (near, b)].map(|(at, towards)| {
                let mut v = self.rounded(at, towards);
                if at[0] < 0.0 {
                    v[0] = -(self.inset[0] + (1.0 - self.inset[0]) * towards[2]);
                }
                if turn == 0 && towards == a {
                    v[1] -= d * LAP;
                }
                v
            });
            let turns = [a, a, b, b];
            let normals = turns.map(|n| self.pose.normal([0.0, d * n[1], n[2]]));
            let real = turns.map(|n| self.surface_normal([1.0, d, 1.0], n));
            let room = surface.map(|v| self.pose.room(v));
            if dot(real[0], room[1]) < 0.0 || dot(real[2], room[2]) < 0.0 {
                let colours = std::array::from_fn(|i| {
                    let colour = lit(plastic, normals[i], room[i]);
                    // The light is from above, so the foot is lifted from the
                    // dark that facing down would leave it in.
                    let colour = if d < 0.0 { colour } else { colour.mix(plastic, 0.55) };
                    self.framed(colour, surface[i][1], turns[i][2])
                });
                canvas.quad(surface.map(|v| self.pose.point(self.stage, v)), colours);
            }
        }
    }

    /// The rounded end over the spine (`up` -1) or under it (1) of a case that
    /// stands clear of the others.
    fn spine_edge(self, canvas: &mut Canvas, plastic: Color, up: f32) {
        let [across, down, out] = self.inset;
        for turn in 0..ROUND {
            let ends = [turn, turn + 1].map(|turn| Self::turned(0, 1, turn));
            let [(a, b), (c, d)] = ends.map(|[cos, sin, _]| {
                let lap = if sin == 0.0 { LAP } else { 0.0 };
                let (x, y) = (-(across + (1.0 - across) * cos), up * (down + (1.0 - down) * sin - lap));
                ([x, y, -out], [x, y, out + (1.0 - out) * cos])
            });
            let surface = [a, b, d, c];
            let [low, high] = ends.map(|turned| self.pose.normal([-turned[0], up * turned[1], 0.0]));
            let real = ends.map(|turned| self.surface_normal([-1.0, up, 1.0], turned));
            let room = surface.map(|v| self.pose.room(v));
            if dot(real[0], room[1]) < 0.0 || dot(real[1], room[2]) < 0.0 {
                let normals = [low, low, high, high];
                let colours = std::array::from_fn(|i| {
                    let colour = lit(plastic, normals[i], room[i]);
                    let colour = if up < 0.0 { colour } else { colour.mix(plastic, 0.55) };
                    // The front ends meet the front's edge.
                    let outward = match i {
                        1 => ends[0][0],
                        2 => ends[1][0],
                        _ => 0.0,
                    };
                    self.framed(colour, surface[i][1], outward)
                });
                canvas.quad(surface.map(|v| self.pose.point(self.stage, v)), colours);
            }
        }
    }

    /// The rounded edges and corners between the faces.
    fn edges(self, canvas: &mut Canvas, plastic: Color) {
        const SIDES: [f32; 2] = [-1.0, 1.0];
        for a in SIDES {
            // The spine's end of the top is the cap, drawn by itself.
            let capped = a < 0.0;
            // Up the corners, between the ends and the covers. Not between the
            // spine and the front: the paper wraps round there.
            for o in SIDES {
                if capped && o > 0.0 {
                    continue;
                }
                self.fillet(canvas, plastic, [[a, -1.0, o], [a, 1.0, o]], 0, 2);
                if !capped {
                    self.corner(canvas, plastic, [a, -1.0, o]);
                    self.corner(canvas, plastic, [a, 1.0, o]);
                }
            }
            if !capped {
                // Over the top and under the foot of the other end.
                self.fillet(canvas, plastic, [[a, -1.0, -1.0], [a, -1.0, 1.0]], 0, 1);
                self.fillet(canvas, plastic, [[a, 1.0, -1.0], [a, 1.0, 1.0]], 0, 1);
            }
        }
        // Along the top of each cover.
        self.fillet(canvas, plastic, [[-1.0, -1.0, -1.0], [1.0, -1.0, -1.0]], 2, 1);
        self.front_edge(canvas, plastic, -1.0);
        self.front_edge(canvas, plastic, 1.0);
        self.spine_edge(canvas, plastic, 1.0);
    }

    /// How wide on screen, in pixels, the line across the case from `from` to
    /// `over` is, square to the way the edge from `from` to `along` runs.
    fn pixels(canvas: &Canvas, from: [f32; 2], along: [f32; 2], over: [f32; 2]) -> f32 {
        let run = [along[0] - from[0], along[1] - from[1]];
        let width = ((over[0] - from[0]) * run[1] - (over[1] - from[1]) * run[0]).abs() / length(run[0], run[1]).max(0.001);
        width * canvas.scale()
    }

    /// The top, from the spine's end to the far one.
    fn lid(self, canvas: &mut Canvas, category: Category) {
        let [across, _, out] = self.inset;
        // Past the far end by as much as the picture is clear there.
        let end = -across + (across + 1.0) * TOP_MARGIN;
        let at = |a: f32, o: f32| self.pose.point(self.stage, [a, -1.0, o * out]);
        let corners = [at(-across, -1.0), at(end, -1.0), at(end, 1.0), at(-across, 1.0)];
        let pixels = Self::pixels(canvas, corners[0], corners[1], corners[3]);
        if pixels >= FINE_TOP {
            let texture = canvas.assets.cases.top(category, pixels);
            canvas.stretched(corners, texture, Color::WHITE, Color::WHITE);
            return;
        }
        // Too narrow for a picture, which would ripple: one colour, with the
        // parting and the ridge as lines.
        let [deep, high, _] = theme::shelf_colours(category);
        canvas.quad([at(-across, -1.0), at(across, -1.0), at(across, 1.0), at(-across, 1.0)], [deep.mix(high, 0.22); 4]);
        // The gap to the next case is a deeper green, never black.
        let dark = deep.mix(Color::BLACK, 0.15);
        if canvas.smoothed {
            // The chip averages its samples, so stripes that are a share of
            // the case hold up to about a pixel a case.
            let strength = ((pixels - 0.6) / 0.6).clamp(0.0, 1.0);
            let stripe = |canvas: &mut Canvas, from: f32, to: f32, color: Color| {
                canvas.quad([at(-across, from), at(across, from), at(across, to), at(-across, to)], [color; 4]);
            };
            stripe(canvas, -1.0, -0.45, dark.alpha(0.85 * strength));
            stripe(canvas, 0.1, 0.65, high.alpha(0.70 * strength));
            return;
        }
        let strength = ((pixels - 1.0) / 2.0).clamp(0.0, 1.0);
        canvas.hairline(at(-across, -1.0), at(across, -1.0), dark.alpha(0.85 * strength));
        canvas.hairline(at(-across, 0.45), at(across, 0.45), high.alpha(0.55 * strength));
    }

    /// The top in one colour, with soft edges.
    fn top(self, canvas: &mut Canvas, plastic: Color) {
        let [across, _, out] = self.inset;
        let points = [[-across, -1.0, -out], [across, -1.0, -out], [across, -1.0, out], [-across, -1.0, out]];
        self.piece(canvas, plastic.mix(Color::BLACK, 0.20), [0.0, -1.0, 0.0], points);
    }

    /// The rounded end of the top over the spine, curving down from the top to
    /// the paper.
    fn cap(self, canvas: &mut Canvas, category: Category) {
        let [across, down, out] = self.inset;
        // `sin` and `cos` of the way up from the spine, at the back or front.
        let at = |(sin, cos): (f32, f32), front: bool| {
            let o = if front { out + (1.0 - out) * cos } else { -out };
            self.pose.point(self.stage, [-(across + (1.0 - across) * cos), -(down + (1.0 - down) * sin), o])
        };
        let quarter = |turn: usize, of: usize| (turn as f32 / of as f32 * FRAC_PI_2).sin_cos();
        let (lid, foot) = (at((1.0, 0.0), false), at((1.0, 0.0), true));
        let width = (foot[0] - lid[0]).abs() * canvas.scale();
        // Where the curve takes only a pixel or two, one flat piece does.
        let tall = (at((0.0, 1.0), true)[1] - foot[1]).abs() * canvas.scale();
        let pieces = if tall > 3.0 { ROUND } else { 1 };
        let texture = canvas.assets.cases.cap(category, width);
        for turn in 0..pieces {
            let (low, high) = (quarter(turn, pieces), quarter(turn + 1, pieces));
            let corners = [at(high, false), at(high, true), at(low, true), at(low, false)];
            let down_from = |turn: usize| 1.0 - turn as f32 / pieces as f32;
            canvas.stretched_part(corners, texture, [0.0, down_from(turn + 1), 1.0, down_from(turn)], Color::WHITE, Color::WHITE);
        }
    }

    /// The thin shadow where a spine meets the next, and the shade at its foot.
    /// `sharp` is 0 where the spine is too narrow to carry a line.
    fn partings(self, canvas: &mut Canvas, sharp: f32) {
        let [_, down, out] = self.inset;
        let at = |o: f32, d: f32| self.pose.point(self.stage, [-1.0, d * down, o * out]);
        let (line, clear) = (Color::rgb(0x1c2836), Color::rgb(0x1c2836).alpha(0.0));
        let near = line.alpha(0.55 * sharp);
        canvas.quad([at(0.66, -1.0), at(1.0, -1.0), at(1.0, 1.0), at(0.66, 1.0)], [clear, near, near, clear]);
        let far = line.alpha(0.36 * sharp);
        canvas.quad([at(-1.0, -1.0), at(-0.66, -1.0), at(-0.66, 1.0), at(-1.0, 1.0)], [far, clear, clear, far]);
        let (shade, clear) = (Color::BLACK.alpha(0.28), Color::BLACK.alpha(0.0));
        canvas.quad([at(-1.0, 0.80), at(1.0, 0.80), at(1.0, 1.0), at(-1.0, 1.0)], [clear, clear, shade, shade]);
    }
}

/// Draws a face of a case onto `corners`: `draw` is given an upright rectangle
/// of a face `across` millimetres wide, and its reflection is `shine` bright.
fn slanted(canvas: &mut Canvas, corners: [[f32; 2]; 4], across: f32, [shade, shine, foot]: [f32; 3], mut draw: impl FnMut(&mut Canvas, Rect)) {
    let [tl, tr, br, bl] = corners;
    let tall = (bl[1] - tl[1] + br[1] - tr[1]) / 2.0;
    let from = Rect::new(tl[0], tl[1], tall * across / CASE[1], bl[1] - tl[1]);
    canvas.warp = Some(Warp::new(from, corners));
    canvas.shade = shade;
    if shine > 0.0 {
        // Below the rounded foot, `foot` of the face's height.
        canvas.mirrored(from.bottom() + from.h * foot / 2.0, from.h * 0.4, shine, |canvas| draw(canvas, from));
    }
    draw(canvas, from);
    canvas.shade = 0.0;
    canvas.warp = None;
}

const BOOK_H: f32 = 300.0;
const BOOK_CY: f32 = 300.0;
const BOOK_HERO: f32 = 412.0;
/// The turn of a game off its shelf, showing a little of its spine.
const HERO_YAW: f32 = 0.20;

impl<'a> Scene<'a, '_> {
    /// The game at a place along the layout, which goes round.
    fn game(&self, place: isize) -> (usize, &'a Game) {
        let index = self.games[place.rem_euclid(self.games.len() as isize) as usize];
        (index, &self.model.games[index])
    }

    fn star(&mut self, game: &Game, rect: Rect) {
        if self.model.config.is_favourite(&game.key()) {
            let size = 32.0 * self.stage.k;
            self.canvas.icon(Icon::Star, rect.right() - size * 0.7, rect.y + size * 0.7, size, Color::rgb(0xffd23c));
        }
    }

    /// A front standing in `rect`, with its reflection.
    fn front(&mut self, place: isize, rect: Rect, shade: f32) {
        let (index, game) = self.game(place);
        let (canvas, art) = (&mut *self.canvas, &mut *self.art);
        canvas.mirrored(rect.bottom() + 0.5, rect.h * 0.6, 0.30, |canvas| theme::cover(canvas, art, index, game, rect));
        canvas.shadow(rect.offset(0.0, 6.0), 6.0, 20.0, 0.35);
        theme::case(canvas, art, index, game, rect, 0.0, shade);
    }

    /// A game part of the way, `t`, from its shelf to standing in front:
    /// turning from its spine as it comes. `shelved` is the middle and height
    /// of its spine on the shelf, `hero` of its front once out.
    fn taken(&mut self, place: isize, shelved: [f32; 3], hero: [f32; 3], t: f32) {
        let yaw = if self.model.config.boxes == BoxStyle::Solid { HERO_YAW } else { 0.0 };
        let yaw = lerp(std::f32::consts::FRAC_PI_2, yaw, t);
        // Seen end on, a case stands nearer than its middle and looks bigger.
        let spine = 900.0 * shelved[2] / (900.0 + 0.37 * shelved[2]);
        let height = lerp(spine, hero[2], t);
        let width = height / theme::CASE_HEIGHT;
        let rect = Rect::new(lerp(shelved[0], hero[0], t) - width / 2.0, lerp(shelved[1], hero[1], t) - height / 2.0, width, height);
        let (index, game) = self.game(place);
        let (canvas, art) = (&mut *self.canvas, &mut *self.art);
        canvas.mirrored(rect.bottom() + 0.5, rect.h * 0.55, 0.30 * t, |canvas| {
            theme::case(canvas, art, index, game, rect, yaw, 0.0);
        });
        let card = theme::case(canvas, art, index, game, rect, yaw, 0.0);
        if t > 0.9 {
            canvas.card = Some(card);
            self.star(game, rect);
            self.canvas.card = None;
        }
    }

    fn aisle(&mut self) {
        let (pos, stage) = (self.pos, self.stage);
        let middle = pos.round() as isize;
        let mut taken = Vec::new();
        // Farthest first: the low numbers go away to the left.
        for place in middle - 115..=middle + 40 {
            let d = place as f32 - pos;
            let t = out(d);
            if t >= SLIDE {
                taken.push((place, t));
                continue;
            }
            let pose = self.pose(place, t);
            // Off the right of the screen, or too near the eye to be in view.
            if pose.z < 200.0 || pose.turned().point(stage, [-1.0, -1.0, -1.0])[0] > WIDTH {
                continue;
            }
            self.canvas.opacity = self.fade * ((115.0 + d) / 20.0).clamp(0.0, 1.0);
            // The next one nearer covers the front, unless it has been taken.
            let front = out(d + 1.0) > 0.0 || t > 0.0;
            // One stood in the row with its front covered overlaps no other,
            // and most are such: their pieces are drawn together.
            if front {
                self.canvas.release();
            } else {
                self.canvas.gather();
            }
            self.case_in_aisle(place, pose, front, t);
        }
        self.canvas.release();
        // The one farther out of the shelf goes over the one going back.
        taken.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (place, t) in taken {
            self.canvas.opacity = self.fade;
            let pose = self.pose(place, t);
            self.case_in_aisle(place, pose, true, t);
        }
    }

    /// Where the case at `place` is, `t` of the way from the shelf to the front:
    /// it slides straight out, then turns as it comes across.
    fn pose(&self, place: isize, t: f32) -> Pose {
        let slot = Pose::shelved(self.pos - place as f32);
        let pulled = Pose { x: slot.x - INTO[0] * PULL, z: slot.z - INTO[1] * PULL, ..slot };
        let hero = if self.model.config.boxes == BoxStyle::Solid { AISLE_HERO } else { Pose { yaw: 0.0, ..AISLE_HERO } };
        if t < SLIDE { slot.towards(pulled, t / SLIDE) } else { pulled.towards(hero, (t - SLIDE) / (1.0 - SLIDE)) }
    }

    /// The parts of a case that show. Its front is left out where `front` says
    /// something covers it.
    fn case_in_aisle(&mut self, place: isize, pose: Pose, front: bool, t: f32) {
        let (index, game) = self.game(place);
        let stage = self.stage;
        let rounded = (t * 4.0).min(1.0);
        let pose = pose.turned();
        let mut shape = Shape::new(pose, stage, [lerp(SHELF_BEVEL[0], BEVEL[0], rounded), lerp(SHELF_BEVEL[1], BEVEL[1], rounded), BEVEL[2] * rounded]);
        // Darker on the shelf, where the next one stands over it.
        let shade = 0.30 * (1.0 - t);
        shape.rim = theme::front_plastic(game.category).map(|colour| colour.mix(Color::BLACK, shade));
        let thick = CASE[2] * shape.inset[2];
        // The spine and the front meet: each is that much longer on that side.
        let across = CASE[0] * (1.0 + shape.inset[0]) / 2.0;
        let along = CASE[2] * (1.0 + shape.inset[2]) / 2.0;
        let spine = [[-1.0, -1.0, -1.0], [-1.0, -1.0, 1.0], [-1.0, 1.0, 1.0], [-1.0, 1.0, -1.0]].map(|at| pose.point(stage, shape.spine_vertex(at)));
        let cover = [[-1.0, -1.0, 1.0], [1.0, -1.0, 1.0], [1.0, 1.0, 1.0], [-1.0, 1.0, 1.0]].map(|at| pose.point(stage, shape.front_vertex(at)));
        let edge = shape.face(0, [[1.0, -1.0, 1.0], [1.0, -1.0, -1.0], [1.0, 1.0, -1.0], [1.0, 1.0, 1.0]]);
        // The chosen one, when its page is to fly it from here: note where it
        // stands and leave it out.
        if self.canvas.focus == Some(index) && t > 0.5 {
            let tall = (cover[3][1] - cover[0][1] + cover[2][1] - cover[1][1]) / 2.0;
            let [x, y] = [0, 1].map(|axis| cover.iter().map(|corner| corner[axis]).sum::<f32>() / 4.0);
            let yaw = if self.model.config.boxes == BoxStyle::Solid { HERO_YAW } else { 0.0 };
            self.canvas.focused = Some((Rect::centered(x, y, tall / theme::CASE_HEIGHT, tall), yaw));
            return;
        }
        // How wide the spine is on screen.
        let wide = (spine[1][0] - spine[0][0]).abs();
        // Far down the aisle a reflection is too small to be worth drawing.
        let shine = if spine[3][1] - spine[0][1] > 100.0 * stage.k { 0.28 } else { 0.0 };
        let d = place as f32 - self.pos;
        // How much of this front is on show: all of it once its case is out of
        // the shelf, else as far as the next one nearer has left the gap.
        let bared = if t > 0.0 { 1.0 } else { out(d + 1.0) };
        self.canvas.near = d > FAR;
        let [_, _, plastic] = theme::shelf_colours(game.category);
        let (canvas, art) = (&mut *self.canvas, &mut *self.art);
        let soft = std::mem::replace(&mut canvas.soft, false);
        let front = front && facing(cover);
        // How far the rounded foot hangs below the faces.
        let foot = if t > 0.0 { rounded * BEVEL[1] / (CASE[1] * shape.inset[1]) } else { 0.0 };
        if front {
            slanted(canvas, cover, across, [shade, shine * bared, foot], |canvas, from| theme::face(canvas, art, index, game, from));
        }
        if facing(spine) {
            slanted(canvas, spine, along, [0.16 * t, shine, foot], |canvas, from| theme::shelved(canvas, art, index, game, from));
            shape.partings(canvas, ((wide * canvas.scale() - 3.0) / 5.0).clamp(0.0, 1.0));
        }
        if t > 0.0 && facing(edge) {
            slanted(canvas, edge, thick, [0.08, shine, foot], |canvas, from| theme::opening_edge(canvas, game, from));
        }
        // What stands against the background has soft edges.
        canvas.soft = true;
        if t > 0.0 {
            shape.edges(canvas, plastic);
        } else if front {
            // The top edge of a cover seen past a gap.
            shape.front_edge(canvas, plastic, -1.0);
        }
        if t > SLIDE {
            // Turning to the front the top comes all but edge on, where a
            // picture of it would break up into dashes.
            shape.top(canvas, plastic);
            // The painted end has the shade of its neighbours on it.
            shape.spine_edge(canvas, plastic, -1.0);
        } else {
            shape.lid(canvas, game.category);
            shape.cap(canvas, game.category);
        }
        canvas.soft = soft;
        canvas.near = false;
        if t > 0.9 {
            let [_, corner, ..] = cover;
            let size = 32.0 * stage.k;
            if self.model.config.is_favourite(&game.key()) {
                self.canvas.icon(Icon::Star, corner[0] - size * 0.7, corner[1] + size * 0.7, size, Color::rgb(0xffd23c));
            }
        }
    }

    fn bookshelf(&mut self) {
        let k = self.stage.k;
        let (height, cy) = (BOOK_H * k, self.stage.y(BOOK_CY));
        let thick = height / theme::CASE_HEIGHT * theme::CASE_DEPTH;
        let pitch = thick + 2.5 * k;
        let hero = [self.stage.x(WIDTH / 2.0), cy, BOOK_HERO * k];
        // Room for the front of the chosen one, and a little either side.
        let room = BOOK_HERO * k / theme::CASE_HEIGHT / 2.0 + 14.0 * k + pitch / 2.0;
        let pos = self.pos;
        let reach = (WIDTH / 2.0 / pitch) as isize + 2;
        let middle = pos.round() as isize;
        let mut taken = Vec::new();
        for place in middle - reach..=middle + reach {
            let d = place as f32 - pos;
            let x = hero[0] + d * pitch + d.clamp(-1.0, 1.0) * (room - pitch);
            let t = out(d);
            if t > 0.0 {
                taken.push((place, [x, cy, height], t));
                continue;
            }
            let side = Rect::new(x - thick / 2.0, cy - height / 2.0, thick, height);
            let (index, game) = self.game(place);
            let (canvas, art) = (&mut *self.canvas, &mut *self.art);
            canvas.opacity = self.fade;
            canvas.mirrored(side.bottom() + 0.5, height * 0.45, 0.30, |canvas| theme::standing(canvas, art, index, game, side));
            theme::standing(canvas, art, index, game, side);
        }
        taken.sort_by(|a, b| a.2.total_cmp(&b.2));
        for (place, shelved, t) in taken {
            self.canvas.opacity = self.fade;
            self.taken(place, shelved, hero, t);
        }
    }

    fn lineup(&mut self) {
        const SMALL: f32 = 226.0;
        const LARGE: f32 = 336.0;
        const FIRST: f32 = 212.0;
        const PITCH: f32 = 176.0;
        let k = self.stage.k;
        let pos = self.pos;
        let middle = pos.round() as isize;
        // The chosen one last, over its neighbours as they pass.
        let mut places: Vec<isize> = (middle - 5..=middle + 5).collect();
        places.sort_by(|&a, &b| (b as f32 - pos).abs().total_cmp(&(a as f32 - pos).abs()));
        for place in places {
            let d = place as f32 - pos;
            let near = d.abs().min(1.0);
            let x = WIDTH / 2.0 + d.signum() * (near * FIRST + (d.abs() - 1.0).max(0.0) * PITCH);
            let height = lerp(LARGE, SMALL, near) * k;
            let width = height / theme::CASE_HEIGHT;
            let rect = Rect::new(self.stage.x(x) - width / 2.0, self.stage.y(318.0) - height / 2.0, width, height);
            self.canvas.opacity = self.fade * (5.0 - d.abs()).clamp(0.0, 1.0);
            self.front(place, rect, near * 0.10);
            if near < 0.1 {
                let game = self.game(place).1;
                self.star(game, rect);
            }
        }
    }

    fn carousel(&mut self) {
        // By places from the middle: height, distance across and the bottom.
        const HEIGHTS: [f32; 8] = [398.0, 304.0, 254.0, 234.0, 214.0, 198.0, 184.0, 172.0];
        const ACROSS: [f32; 8] = [0.0, 262.0, 402.0, 478.0, 540.0, 590.0, 634.0, 674.0];
        const BOTTOMS: [f32; 8] = [512.0, 468.0, 448.0, 436.0, 426.0, 418.0, 411.0, 405.0];
        let k = self.stage.k;
        let pos = self.pos;
        let middle = pos.round() as isize;
        let mut places: Vec<isize> = (middle - 7..=middle + 7).collect();
        places.sort_by(|&a, &b| (b as f32 - pos).abs().total_cmp(&(a as f32 - pos).abs()));
        for place in places {
            let d = place as f32 - pos;
            let away = d.abs();
            let height = along(&HEIGHTS, away) * k;
            let width = height / theme::CASE_HEIGHT;
            let x = self.stage.x(WIDTH / 2.0 + d.signum() * along(&ACROSS, away));
            let rect = Rect::new(x - width / 2.0, self.stage.y(along(&BOTTOMS, away)) - height, width, height);
            self.canvas.opacity = self.fade * (7.0 - away).clamp(0.0, 1.0);
            self.front(place, rect, (away * 0.07).min(0.34));
            if away < 0.1 {
                let game = self.game(place).1;
                self.star(game, rect);
            }
        }
    }
}
