//! Antialiased shapes, images and text on top of a [`DrawList`].

use xbox360_draw::draw::{ClipRect, DrawList, DrawState, Rgba8, TextureId, Vertex};

use crate::assets::{Assets, Face, Icon};
use crate::config::ThemeKind;
use crate::theme::progress::Look;

/// A straight (not premultiplied) color with components in 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const WHITE: Self = Self::rgb(0xffffff);
    pub const BLACK: Self = Self::rgb(0x000000);
    pub const CLEAR: Self = Self { r: 1.0, g: 1.0, b: 1.0, a: 0.0 };

    pub const fn rgb(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xff) as f32 / 255.0,
            g: ((hex >> 8) & 0xff) as f32 / 255.0,
            b: (hex & 0xff) as f32 / 255.0,
            a: 1.0,
        }
    }

    /// The color with its opacity multiplied by `alpha`.
    pub fn alpha(self, alpha: f32) -> Self {
        Self { a: self.a * alpha, ..self }
    }

    pub fn mix(self, other: Self, t: f32) -> Self {
        let lerp = |a: f32, b: f32| a + (b - a) * t;
        Self { r: lerp(self.r, other.r), g: lerp(self.g, other.g), b: lerp(self.b, other.b), a: lerp(self.a, other.a) }
    }

    pub fn premultiplied(self) -> Rgba8 {
        let a = self.a.clamp(0.0, 1.0);
        let byte = |v: f32| (v.clamp(0.0, 1.0) * a * 255.0 + 0.5) as u8;
        Rgba8::new(byte(self.r), byte(self.g), byte(self.b), (a * 255.0 + 0.5) as u8)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn centered(cx: f32, cy: f32, w: f32, h: f32) -> Self {
        Self::new(cx - w / 2.0, cy - h / 2.0, w, h)
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn cx(self) -> f32 {
        self.x + self.w / 2.0
    }

    pub fn cy(self) -> f32 {
        self.y + self.h / 2.0
    }

    pub fn inset(self, by: f32) -> Self {
        Self::new(self.x + by, self.y + by, self.w - 2.0 * by, self.h - 2.0 * by)
    }

    pub fn offset(self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

/// A card turned around its vertical axis, seen in perspective.
#[derive(Clone, Copy, Debug)]
pub struct Card {
    pub cx: f32,
    pub cy: f32,
    /// Radians; positive turns the right edge away.
    pub yaw: f32,
    /// How thick the box is that the card is a face of; 0 for a flat card.
    pub depth: f32,
    /// Half the width of that box's front.
    pub half: f32,
    pub face: BoxFace,
}

/// A face of a box, each drawn flat as it looks from outside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BoxFace {
    /// Drawn in place.
    Front,
    /// The spine: drawn from x = 0 (the back) to `depth` (the front).
    Left,
    /// The opening side: drawn from x = 0 (the front) to `depth`.
    Right,
    /// The back: drawn in place as it looks from behind.
    Back,
    /// Not a face: a point drawn in place, this far behind the front.
    At(f32),
}

impl Card {
    const FOCAL: f32 = 900.0;

    pub fn flat(cx: f32, cy: f32, yaw: f32) -> Self {
        Self { cx, cy, yaw, depth: 0.0, half: 0.0, face: BoxFace::Front }
    }

    fn project(self, p: [f32; 2]) -> [f32; 2] {
        // Across and into the screen, from the middle of the front.
        let (lx, lz) = match self.face {
            BoxFace::Front => (p[0] - self.cx, 0.0),
            BoxFace::Left => (-self.half, self.depth - p[0]),
            BoxFace::Right => (self.half, p[0]),
            BoxFace::Back => (self.cx - p[0], self.depth),
            BoxFace::At(back) => (p[0] - self.cx, back),
        };
        let ly = p[1] - self.cy;
        // Turned about the middle of the box.
        let (sin, cos) = self.yaw.sin_cos();
        let lz = lz - self.depth / 2.0;
        let x = lx * cos - lz * sin;
        let z = lx * sin + lz * cos + self.depth / 2.0;
        let s = Self::FOCAL / (Self::FOCAL + z);
        [self.cx + x * s, self.cy + ly * s]
    }

    /// Whether a flat piece with these corners, clockwise from outside, is
    /// turned toward the viewer. Each is across from the middle of the box,
    /// down the screen as if it faced the viewer, and back from its front.
    pub fn shows(self, corners: [[f32; 3]; 4]) -> bool {
        let [a, b, c, _] = corners.map(|[x, y, back]| Card { face: BoxFace::At(back), ..self }.project([self.cx + x, y]));
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.5
    }

    /// Whether this face of the box is turned toward the viewer.
    pub fn visible(self, rect: Rect) -> bool {
        let [a, b, c] = [[rect.x, rect.y], [rect.right(), rect.y], [rect.right(), rect.bottom()]].map(|p| self.project(p));
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]) > 0.5
    }
}

/// Draws what is in the upright `from` onto four corners, clockwise from the
/// top left: an upright flat thing seen at a slant, the farther of its sides
/// the shorter, or one merely stretched.
#[derive(Clone, Copy)]
pub struct Warp {
    from: Rect,
    to: [[f32; 2]; 4],
    /// How long its left and right sides are, which every point needs.
    sides: [f32; 2],
}

impl Warp {
    /// `from` onto the four corners `to`.
    pub fn new(from: Rect, to: [[f32; 2]; 4]) -> Self {
        let [tl, tr, br, bl] = to;
        let tall = |a: [f32; 2], b: [f32; 2]| length(b[0] - a[0], b[1] - a[1]);
        Self { from, to, sides: [tall(tl, bl), tall(tr, br)] }
    }

    fn map(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let (u, v) = ((x - self.from.x) / self.from.w, (y - self.from.y) / self.from.h);
        let [tl, tr, br, bl] = self.to;
        // In perspective the nearer, taller side takes more of the width.
        let [left, right] = self.sides;
        let u = u * left / ((1.0 - u) * right + u * left).max(0.001);
        [0, 1].map(|i| {
            let top = tl[i] + (tr[i] - tl[i]) * u;
            let bottom = bl[i] + (br[i] - bl[i]) * u;
            top + (bottom - top) * v
        })
    }
}

#[derive(Clone, Copy)]
struct Mirror {
    axis: f32,
    depth: f32,
    strength: f32,
}

/// Vertical strips an image is cut into under perspective, so that the
/// affine texture mapping of the GPU is not visible.
const CARD_STRIPS: usize = 16;

/// The length of a line `x` across and `y` down. `hypot` is worked out in
/// software on the console; a square root is one instruction there.
pub fn length(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

/// Triangles drawn with one state, held back to go out together.
struct Batch {
    state: DrawState,
    vertices: Vec<Vertex>,
    triangles: Vec<[u32; 3]>,
}

/// What has been drawn of things that stand apart from each other, their
/// alike pieces put together. Every change of picture or clip is a draw of its
/// own, and many small things cost more in draws than in triangles.
#[derive(Default)]
struct Gathered {
    batches: Vec<Batch>,
    /// The batch that the thing being drawn has got to: nothing of it may go
    /// earlier, or it would be under what it was drawn over.
    from: usize,
}

impl Gathered {
    fn add(&mut self, state: DrawState, vertices: &[Vertex], triangles: &[[u32; 3]]) {
        let at = match self.batches[self.from..].iter().position(|batch| batch.state == state) {
            Some(found) => self.from + found,
            // Straight after, so that the next thing finds what follows it.
            None => {
                let at = (self.from + 1).min(self.batches.len());
                self.batches.insert(at, Batch { state, vertices: Vec::new(), triangles: Vec::new() });
                at
            }
        };
        let batch = &mut self.batches[at];
        let base = batch.vertices.len() as u32;
        batch.vertices.extend_from_slice(vertices);
        batch.triangles.extend(triangles.iter().map(|triangle| triangle.map(|index| index + base)));
        self.from = at;
    }
}

pub struct Canvas<'a> {
    list: &'a mut DrawList,
    pub assets: &'a Assets,
    pub card: Option<Card>,
    pub warp: Option<Warp>,
    /// The game whose case is followed, to be flown from where it stands.
    pub focus: Option<usize>,
    /// Where the largest case of that game was drawn this frame, and its turn.
    pub focused: Option<(Rect, f32)>,
    gathered: Option<Gathered>,
    /// The last two corner colours turned into bytes. Most corners repeat one
    /// of them, and turning floats into integers is slow on the console.
    converted: [(Color, Rgba8); 2],
    /// A quarter turn, made before anything else is done to a point.
    turn: Option<Warp>,
    /// Multiplies the opacity of everything drawn.
    pub opacity: f32,
    /// Darkens everything drawn, from 0 for not at all.
    pub shade: f32,
    /// Whether rectangles get a soft edge a pixel wide, however they are
    /// turned.
    pub soft: bool,
    /// How much of the light caught on the film over a case's front is drawn.
    /// It pales what is under it, so a case looked at closely goes without.
    pub film: f32,
    /// Covers are drawn from no copy smaller than half their size: for what
    /// is near enough for the quarter size one to show as blur.
    pub near: bool,
    /// How the theme shows progress on covers and under names.
    pub progress: Look,
    /// How long drawing the aisle of games took, where one was drawn.
    pub aisle: Option<std::time::Duration>,
    /// The renderer smooths the edges of triangles itself, so flat shapes are
    /// not faded out past theirs as well, which would blur them.
    pub smoothed: bool,
    /// Multiplies the size of text.
    pub text_scale: f32,
    mirror: Option<Mirror>,
    pub clip: Option<ClipRect>,
    /// Set while what is drawn has been placed to the pixel already.
    placed: bool,
    /// Logical to screen pixels: scale and offset.
    scale: f32,
    origin: [f32; 2],
    vertices: Vec<Vertex>,
    triangles: Vec<[u32; 3]>,
}

impl<'a> Canvas<'a> {
    pub fn new(list: &'a mut DrawList, assets: &'a Assets) -> Self {
        Self {
            list,
            assets,
            card: None,
            focus: None,
            focused: None,
            warp: None,
            gathered: None,
            converted: [(Color { r: f32::NAN, g: 0.0, b: 0.0, a: 0.0 }, Rgba8::TRANSPARENT); 2],
            turn: None,
            opacity: 1.0,
            shade: 0.0,
            soft: false,
            film: 1.0,
            near: false,
            progress: Look { theme: ThemeKind::Nxe, light: Color::WHITE, base: Color::WHITE },
            aisle: None,
            smoothed: false,
            text_scale: 1.0,
            mirror: None,
            clip: None,
            placed: false,
            scale: 1.0,
            origin: [0.0, 0.0],
            vertices: Vec::new(),
            triangles: Vec::new(),
        }
    }

    /// Fits the 1280x720 logical screen into `width` by `height`, centered.
    pub fn fit_screen(&mut self, width: f32, height: f32) {
        self.scale = (width / crate::app::WIDTH).min(height / crate::app::HEIGHT);
        self.origin =
            [(width - crate::app::WIDTH * self.scale) / 2.0, (height - crate::app::HEIGHT * self.scale) / 2.0];
    }

    /// Screen pixels to a logical one.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// A pixel of the screen, in logical units.
    fn pixel(&self) -> f32 {
        1.0 / self.scale.max(0.001)
    }

    /// Flat pieces to a quarter turn of a corner of `radius`, enough for it to
    /// look round at the size it has on the screen.
    fn steps(&self, radius: f32) -> usize {
        (((radius * self.scale).max(0.0).sqrt() * 1.4).ceil() as usize).clamp(3, 20)
    }

    /// Whether edges are moved onto whole pixels: where the screen is not the
    /// logical size, for what lies flat on it.
    fn snaps(&self) -> bool {
        self.scale != 1.0 && !self.placed && self.still() && self.mirror.is_none()
    }

    /// `rect` with its edges between pixels, as one half way across a pixel is
    /// drawn as two faint rows.
    fn snapped(&self, rect: Rect) -> Rect {
        if !self.snaps() {
            return rect;
        }
        let edges = |from: f32, length: f32, origin: f32| {
            let start = (origin + from * self.scale).round();
            let end = (origin + (from + length) * self.scale).round();
            // What is there at all keeps a pixel.
            let end = if length > 0.0 { end.max(start + 1.0) } else { end };
            ((start - origin) / self.scale, (end - start) / self.scale)
        };
        let ((x, w), (y, h)) = (edges(rect.x, rect.w, self.origin[0]), edges(rect.y, rect.h, self.origin[1]));
        Rect::new(x, y, w, h)
    }

    /// Where to cut a shape that a feather goes round, and by how much its
    /// corners shrink: half a pixel in, so that the fade lies across its edge.
    fn under_feather(&self, rect: Rect) -> (Rect, f32) {
        let half = if self.snaps() { self.pixel() / 2.0 } else { 0.0 };
        (rect.inset(half), half)
    }

    fn vertex(&mut self, x: f32, y: f32, u: f32, v: f32, color: Color) -> u32 {
        let mut point = self.turn.map_or([x, y], |turn| turn.map([x, y]));
        let mut opacity = self.opacity;
        // Mirrored before the perspective, so that the reflection of a turned
        // card stays joined to it.
        if let Some(mirror) = self.mirror {
            point[1] = 2.0 * mirror.axis - point[1];
            opacity *= mirror.strength * (1.0 - (point[1] - mirror.axis) / mirror.depth).clamp(0.0, 1.0);
        }
        let position = match (self.warp, self.card) {
            (Some(warp), _) => warp.map(point),
            (None, Some(card)) => card.project(point),
            (None, None) => point,
        };
        let position = [self.origin[0] + position[0] * self.scale, self.origin[1] + position[1] * self.scale];
        let light = 1.0 - self.shade;
        let color = Color { r: color.r * light, g: color.g * light, b: color.b * light, a: color.a };
        let color = self.bytes(color.alpha(opacity));
        self.vertices.push(Vertex { position, uv: [u, v], color });
        self.vertices.len() as u32 - 1
    }

    fn bytes(&mut self, color: Color) -> Rgba8 {
        let [last, before] = self.converted;
        if color == last.0 {
            return last.1;
        }
        let bytes = if color == before.0 { before.1 } else { color.premultiplied() };
        self.converted = [(color, bytes), last];
        bytes
    }

    fn flush(&mut self, texture: Option<TextureId>) {
        let state = DrawState { texture, clip: self.clip, ..DrawState::default() };
        match &mut self.gathered {
            Some(gathered) => gathered.add(state, &self.vertices, &self.triangles),
            // Only an index out of range or more than 2^32 vertices fail.
            None => {
                let _ = self.list.push(state, &self.vertices, &self.triangles);
            }
        }
        self.vertices.clear();
        self.triangles.clear();
    }

    /// Starts a thing that overlaps none of the others started since the last
    /// [`Self::release`]. What is drawn of them is held until then. Only
    /// where the chip smooths edges: the soft edges made without it lie over
    /// the neighbours, so there the order counts.
    pub fn gather(&mut self) {
        if self.smoothed {
            self.gathered.get_or_insert_with(Gathered::default).from = 0;
        }
    }

    /// Draws what [`Self::gather`] held back.
    pub fn release(&mut self) {
        for batch in self.gathered.take().into_iter().flat_map(|gathered| gathered.batches) {
            let _ = self.list.push(batch.state, &batch.vertices, &batch.triangles);
        }
    }

    /// Draws on its side, top to the right: what `draw` puts in the upright
    /// rectangle it is given fills `rect`, a unit of it `unit` units here.
    pub fn sideways(&mut self, rect: Rect, unit: f32, draw: impl FnOnce(&mut Self, Rect)) {
        let across = Rect::new(rect.x, rect.y, rect.h / unit, rect.w / unit);
        let to = [[rect.right(), rect.y], [rect.right(), rect.bottom()], [rect.x, rect.bottom()], [rect.x, rect.y]];
        let outer = self.turn.replace(Warp::new(across, to));
        draw(self, across);
        self.turn = outer;
    }

    /// As [`Self::sideways`] the other way up: top to the left, so that
    /// lettering reads upward.
    pub fn sideways_up(&mut self, rect: Rect, unit: f32, draw: impl FnOnce(&mut Self, Rect)) {
        let across = Rect::new(rect.x, rect.y, rect.h / unit, rect.w / unit);
        let to = [[rect.x, rect.bottom()], [rect.x, rect.y], [rect.right(), rect.y], [rect.right(), rect.bottom()]];
        let outer = self.turn.replace(Warp::new(across, to));
        draw(self, across);
        self.turn = outer;
    }

    /// Draws with everything outside `rect` cut off.
    pub fn clipped(&mut self, rect: Rect, draw: impl FnOnce(&mut Self)) {
        let x = |v: f32| (self.origin[0] + v * self.scale).round() as i32;
        let y = |v: f32| (self.origin[1] + v * self.scale).round() as i32;
        let clip = ClipRect { left: x(rect.x), top: y(rect.y), right: x(rect.right()), bottom: y(rect.bottom()) };
        let outer = self.clip;
        self.clip = Some(outer.map_or(clip, |o| o.intersect(clip)));
        if !self.clip.is_some_and(ClipRect::is_empty) {
            draw(self);
        }
        self.clip = outer;
    }

    /// A grid of `columns` cells over `rect` with texture coordinates `uv`
    /// (left, top, right, bottom) and a color per point.
    fn grid(&mut self, mut rect: Rect, mut uv: [f32; 4], columns: usize, color: impl Fn(f32, f32) -> Color) {
        // What a reflection has faded out before is left off, so that the
        // fade ends where it should whatever the size of what it reflects.
        if let Some(mirror) = self.mirror {
            let end = mirror.axis - mirror.depth;
            if rect.bottom() <= end {
                return;
            }
            if rect.y < end {
                uv[1] += (uv[3] - uv[1]) * (end - rect.y) / rect.h;
                rect = Rect::new(rect.x, end, rect.w, rect.bottom() - end);
            }
        }
        let base = self.vertices.len() as u32;
        let columns = if self.card.is_some() || self.warp.is_some() { columns.max(((rect.w / 16.0) as usize).clamp(1, CARD_STRIPS)) } else { columns };
        let at = self.snapped(rect);
        for i in 0..=columns {
            let t = i as f32 / columns as f32;
            let (x, asked) = (at.x + at.w * t, rect.x + rect.w * t);
            let u = uv[0] + (uv[2] - uv[0]) * t;
            self.vertex(x, at.y, u, uv[1], color(asked, rect.y));
            self.vertex(x, at.bottom(), u, uv[3], color(asked, rect.bottom()));
        }
        for i in 0..columns as u32 {
            let a = base + i * 2;
            self.triangles.push([a, a + 2, a + 3]);
            self.triangles.push([a, a + 3, a + 1]);
        }
        if self.soft && !self.smoothed {
            // Round the outside: along the top, then back along the bottom.
            let columns = columns as u32;
            let top = (0..=columns).map(|i| base + i * 2);
            let bottom = (0..=columns).rev().map(|i| base + i * 2 + 1);
            let around: Vec<u32> = top.chain(bottom).collect();
            self.feather(&around);
        }
    }

    /// Fades the vertices `around` a convex shape, in order, to nothing a
    /// pixel outside it, keeping their texture coordinates.
    fn feather(&mut self, around: &[u32]) {
        let at: Vec<[f32; 2]> = around.iter().map(|&i| self.vertices[i as usize].position).collect();
        let count = at.len();
        let doubled: f32 = (0..count).map(|i| at[i][0] * at[(i + 1) % count][1] - at[(i + 1) % count][0] * at[i][1]).sum();
        let turn = if doubled < 0.0 { -1.0 } else { 1.0 };
        // The unit normal out of the edge from `a` to `b`.
        let normal = |a: [f32; 2], b: [f32; 2]| {
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let length = (dx * dx + dy * dy).sqrt();
            if length < 0.001 { [0.0, 0.0] } else { [turn * dy / length, -turn * dx / length] }
        };
        let outer = self.vertices.len() as u32;
        for i in 0..count {
            let before = normal(at[(i + count - 1) % count], at[i]);
            let after = normal(at[i], at[(i + 1) % count]);
            let (nx, ny) = (before[0] + after[0], before[1] + after[1]);
            // Far enough out that both edges are a pixel wide.
            let reach = 2.0 / (nx * nx + ny * ny).max(1.0);
            let mut vertex = self.vertices[around[i] as usize];
            vertex.position = [at[i][0] + nx * reach, at[i][1] + ny * reach];
            vertex.color = Color { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }.premultiplied();
            self.vertices.push(vertex);
        }
        for i in 0..count {
            let j = (i + 1) % count;
            self.triangles.push([around[i], outer + i as u32, outer + j as u32]);
            self.triangles.push([around[i], outer + j as u32, around[j]]);
        }
    }

    /// Draws the reflection of what `draw` draws: flipped about the line
    /// `axis`, `strength` opaque there and gone `depth` below it.
    /// Whether what is being drawn is a reflection.
    pub fn is_mirrored(&self) -> bool {
        self.mirror.is_some()
    }

    pub fn mirrored(&mut self, axis: f32, depth: f32, strength: f32, draw: impl FnOnce(&mut Self)) {
        self.mirror = Some(Mirror { axis, depth, strength });
        // The far side of a turned card reflects from a little higher up.
        let limits = Rect::new(-2000.0, axis - depth * 0.5, 6000.0, depth * 1.5);
        // Things gathered share their draws, which a clip of each one's own
        // would undo. It only trims what has already faded to nothing.
        if self.gathered.is_some() {
            draw(self);
        } else {
            self.clipped(limits, draw);
        }
        self.mirror = None;
    }

    /// Text drawn by `draw` is `scale` times the size of its face.
    pub fn sized(&mut self, scale: f32, draw: impl FnOnce(&mut Self)) {
        let outer = self.text_scale;
        self.text_scale = outer * scale;
        draw(self);
        self.text_scale = outer;
    }

    /// A surface through a grid of colored points, row by row.
    pub fn mesh(&mut self, rows: &[Vec<([f32; 2], Color)>]) {
        let base = self.vertices.len() as u32;
        let columns = rows.first().map_or(0, Vec::len) as u32;
        for row in rows {
            for &([x, y], color) in row {
                self.vertex(x, y, 0.0, 0.0, color);
            }
        }
        for j in 0..(rows.len() as u32).saturating_sub(1) {
            for i in 0..columns.saturating_sub(1) {
                let a = base + j * columns + i;
                self.triangles.push([a, a + 1, a + columns + 1]);
                self.triangles.push([a, a + columns + 1, a + columns]);
            }
        }
        self.flush(None);
    }

    /// A rounded rectangle shaded from top to bottom through `stops`, each a
    /// height from 0 to 1 and its color, in order and covering both ends.
    pub fn bands(&mut self, rect: Rect, radius: f32, stops: &[(f32, Color)]) {
        let rect = self.snapped(rect);
        let corner_steps = self.steps(radius);
        let radius = radius.min(rect.w / 2.0).min(rect.h / 2.0).max(0.0);
        let color_at = |t: f32| {
            let after = stops.iter().position(|&(at, _)| at >= t).unwrap_or(stops.len() - 1);
            let (a, b) = (stops[after.saturating_sub(1)], stops[after]);
            a.1.mix(b.1, ((t - a.0) / (b.0 - a.0).max(0.0001)).clamp(0.0, 1.0))
        };
        let mut heights: Vec<f32> = stops.iter().map(|&(t, _)| rect.y + rect.h * t).collect();
        for step in 0..=corner_steps {
            let offset = radius * step as f32 / corner_steps as f32;
            heights.push(rect.y + offset);
            heights.push(rect.bottom() - offset);
        }
        heights.sort_by(f32::total_cmp);
        let rows: Vec<Vec<([f32; 2], Color)>> = heights
            .into_iter()
            .map(|y| {
                let into = (rect.y + radius - y).max(y - (rect.bottom() - radius)).clamp(0.0, radius);
                let inset = radius - (radius * radius - into * into).max(0.0).sqrt();
                let color = color_at((y - rect.y) / rect.h.max(1.0));
                vec![([rect.x + inset, y], color), ([rect.right() - inset, y], color)]
            })
            .collect();
        self.mesh(&rows);
    }

    /// An icon stretched over `rect` and tinted from `top` to `bottom`;
    /// `flipped` turns it upside down.
    pub fn icon_in(&mut self, icon: Icon, rect: Rect, top: Color, bottom: Color, flipped: bool) {
        let [u0, v0, u1, v1] = self.assets.icon_uv(icon);
        let uv = if flipped { [u0, v1, u1, v0] } else { [u0, v0, u1, v1] };
        let texture = self.assets.icons(rect.w.max(rect.h) * self.scale);
        self.image_part(rect, texture, uv, top, bottom);
    }

    pub fn rect(&mut self, rect: Rect, color: Color) {
        self.grid(rect, [0.0; 4], 1, |_, _| color);
        self.flush(None);
    }

    pub fn gradient_v(&mut self, rect: Rect, top: Color, bottom: Color) {
        self.grid(rect, [0.0; 4], 1, |_, y| if y <= rect.y { top } else { bottom });
        self.flush(None);
    }

    pub fn gradient_h(&mut self, rect: Rect, left: Color, right: Color) {
        let width = rect.w.max(1.0);
        self.grid(rect, [0.0; 4], 1, |x, _| left.mix(right, (x - rect.x) / width));
        self.flush(None);
    }

    /// The outline of a rounded rectangle with the outward normal of each
    /// point, clockwise from the top left corner.
    fn outline_in(rect: Rect, radius: f32, steps: usize) -> Vec<([f32; 2], [f32; 2])> {
        Self::outline_corners(rect, [radius; 4], steps)
    }

    /// As `outline_in`, with a radius for each corner, clockwise from the top
    /// left one. A square corner is a single point.
    fn outline_corners(rect: Rect, radii: [f32; 4], steps: usize) -> Vec<([f32; 2], [f32; 2])> {
        let [a, b, c, d] = radii.map(|radius| radius.min(rect.w / 2.0).min(rect.h / 2.0).max(0.0));
        let corners = [
            (rect.x + a, rect.y + a, a, 2usize),
            (rect.right() - b, rect.y + b, b, 3),
            (rect.right() - c, rect.bottom() - c, c, 0),
            (rect.x + d, rect.bottom() - d, d, 1),
        ];
        let mut points = Vec::with_capacity(4 * (steps + 1));
        for (cx, cy, radius, quadrant) in corners {
            let steps = if radius > 0.0 { steps } else { 0 };
            for step in 0..=steps {
                let part = if steps == 0 { 0.5 } else { step as f32 / steps as f32 };
                let angle = (quadrant as f32 + part) * core::f32::consts::FRAC_PI_2;
                let (sin, cos) = angle.sin_cos();
                points.push(([cx + cos * radius, cy + sin * radius], [cos, sin]));
            }
        }
        points
    }

    /// Fills the outline and fades it to nothing over `fringe` pixels
    /// outward.
    fn fill_outline(&mut self, rect: Rect, radius: f32, fringe: f32, color: impl Fn(f32, f32) -> Color) {
        let rect = self.snapped(rect);
        let inset = fringe.min(1.0) / 2.0;
        let points = Self::outline_in(rect.inset(inset), radius - inset, self.steps(radius));
        let count = points.len() as u32;
        let center = self.vertex(rect.cx(), rect.cy(), 0.0, 0.0, color(rect.cx(), rect.cy()));
        let inner = center + 1;
        for (p, _) in &points {
            self.vertex(p[0], p[1], 0.0, 0.0, color(p[0], p[1]));
        }
        let outer = inner + count;
        for (p, n) in &points {
            let (x, y) = (p[0] + n[0] * fringe, p[1] + n[1] * fringe);
            self.vertex(x, y, 0.0, 0.0, color(p[0], p[1]).alpha(0.0));
        }
        for i in 0..count {
            let j = (i + 1) % count;
            self.triangles.push([center, inner + i, inner + j]);
            self.triangles.push([inner + i, outer + i, outer + j]);
            self.triangles.push([inner + i, outer + j, inner + j]);
        }
        self.flush(None);
    }

    pub fn round_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        self.fill_outline(rect, radius, self.pixel(), |_, _| color);
    }

    pub fn round_gradient(&mut self, rect: Rect, radius: f32, top: Color, bottom: Color) {
        let height = rect.h.max(1.0);
        self.fill_outline(rect, radius, self.pixel(), |_, y| top.mix(bottom, ((y - rect.y) / height).clamp(0.0, 1.0)));
    }

    /// A rounded rectangle shaded from top to bottom, its edge smooth at any
    /// turn.
    pub fn smooth_round(&mut self, rect: Rect, radius: f32, top: Color, bottom: Color) {
        self.smooth_corners(rect, [radius; 4], top, bottom);
    }

    /// `smooth_round` with a radius for each corner, clockwise from the top
    /// left one.
    pub fn smooth_corners(&mut self, rect: Rect, radii: [f32; 4], top: Color, bottom: Color) {
        let rect = self.snapped(rect);
        let height = rect.h.max(1.0);
        let color = |y: f32| top.mix(bottom, ((y - rect.y) / height).clamp(0.0, 1.0));
        let center = self.vertex(rect.cx(), rect.cy(), 0.0, 0.0, color(rect.cy()));
        let steps = self.steps(radii.into_iter().fold(0.0, f32::max));
        let (inner, half) = self.under_feather(rect);
        let points = Self::outline_corners(inner, radii.map(|radius| radius - half), steps);
        let around: Vec<u32> = points.iter().map(|&([x, y], _)| self.vertex(x, y, 0.0, 0.0, color(y))).collect();
        for i in 0..around.len() {
            self.triangles.push([center, around[i], around[(i + 1) % around.len()]]);
        }
        self.feather(&around);
        self.flush(None);
    }

    /// A soft shadow of `rect` that spreads `blur` pixels.
    pub fn shadow(&mut self, rect: Rect, radius: f32, blur: f32, alpha: f32) {
        // How far in the solid middle starts: less for a thin shape, which
        // would otherwise be turned inside out and drawn hard-edged.
        let inset = (blur / 3.0).min(rect.w / 3.0).min(rect.h / 3.0);
        self.fill_outline(rect.inset(inset), radius + inset, inset + blur * 2.0 / 3.0, |_, _| Color::BLACK.alpha(alpha));
    }

    /// The border of a rounded rectangle, `width` pixels wide.
    pub fn round_frame(&mut self, rect: Rect, radius: f32, width: f32, color: Color) {
        // How far the fade goes outside and inside each edge: on whole pixels
        // it lies across the edge, so that the line is as sharp as it can be.
        let (rect, width, out, within) = if self.snaps() {
            let width = (width * self.scale).round().max(1.0) / self.scale;
            (self.snapped(rect), width, self.pixel() / 2.0, self.pixel() / 2.0)
        } else {
            (rect, width, 0.6, 0.0)
        };
        let steps = self.steps(radius);
        let outer = Self::outline_in(rect, radius, steps);
        let inner = Self::outline_in(rect.inset(width), (radius - width).max(0.0), steps);
        let count = outer.len() as u32;
        let base = self.vertices.len() as u32;
        for ((o, n), (i, _)) in outer.iter().zip(&inner) {
            let at = |p: &[f32; 2], by: f32| [p[0] + n[0] * by, p[1] + n[1] * by];
            for ([x, y], colour) in [(at(o, out), color.alpha(0.0)), (at(o, -within), color), (at(i, within), color), (at(i, -out), color.alpha(0.0))] {
                self.vertex(x, y, 0.0, 0.0, colour);
            }
        }
        for i in 0..count {
            let (a, b) = (base + i * 4, base + ((i + 1) % count) * 4);
            for ring in 0..3 {
                self.triangles.push([a + ring, b + ring, b + ring + 1]);
                self.triangles.push([a + ring, b + ring + 1, a + ring + 1]);
            }
        }
        self.flush(None);
    }

    /// A filled circle.
    pub fn circle(&mut self, cx: f32, cy: f32, r: f32, color: Color) {
        self.round_rect(Rect::centered(cx, cy, r * 2.0, r * 2.0), r, color);
    }

    /// A filled convex polygon with a one pixel soft edge.
    /// Four corners, clockwise, shading from one corner's colour to another's.
    pub fn quad(&mut self, points: [[f32; 2]; 4], colors: [Color; 4]) {
        let base = self.vertices.len() as u32;
        for (p, color) in points.into_iter().zip(colors) {
            self.vertex(p[0], p[1], 0.0, 0.0, color);
        }
        self.triangles.push([base, base + 1, base + 2]);
        self.triangles.push([base, base + 2, base + 3]);
        if self.soft && !self.smoothed {
            self.feather(&[base, base + 1, base + 2, base + 3]);
        }
        self.flush(None);
    }

    /// Four corners anywhere on the box `card` is of, placed as `Card::shows`
    /// takes them.
    pub fn solid(&mut self, card: Card, corners: [[f32; 3]; 4], colors: [Color; 4]) {
        let outer = self.card;
        let base = self.vertices.len() as u32;
        for ([x, y, back], color) in corners.into_iter().zip(colors) {
            self.card = Some(Card { face: BoxFace::At(back), ..card });
            self.vertex(card.cx + x, y, 0.0, 0.0, color);
        }
        self.card = outer;
        self.triangles.push([base, base + 1, base + 2]);
        self.triangles.push([base, base + 2, base + 3]);
        if self.soft && !self.smoothed {
            self.feather(&[base, base + 1, base + 2, base + 3]);
        }
        self.flush(None);
    }

    /// A band between two edges, shading across: each step is a point on one
    /// edge, the point facing it on the other, and their colours.
    pub fn band(&mut self, steps: &[([f32; 2], [f32; 2], Color, Color)]) {
        let base = self.vertices.len() as u32;
        for &(one, other, colour, faded) in steps {
            self.vertex(one[0], one[1], 0.0, 0.0, colour);
            self.vertex(other[0], other[1], 0.0, 0.0, faded);
        }
        let columns = steps.len().saturating_sub(1) as u32;
        for i in 0..columns {
            let a = base + i * 2;
            self.triangles.push([a, a + 2, a + 3]);
            self.triangles.push([a, a + 3, a + 1]);
        }
        if self.soft && !self.smoothed {
            let ones = (0..=columns).map(|i| base + i * 2);
            let others = (0..=columns).rev().map(|i| base + i * 2 + 1);
            let around: Vec<u32> = ones.chain(others).collect();
            self.feather(&around);
        }
        self.flush(None);
    }

    pub fn polygon(&mut self, points: &[[f32; 2]], color: Color) {
        if points.len() < 3 {
            return;
        }
        let n = points.len() as f32;
        let center = points.iter().fold([0.0, 0.0], |c, p| [c[0] + p[0] / n, c[1] + p[1] / n]);
        let c = self.vertex(center[0], center[1], 0.0, 0.0, color);
        let fade = self.pixel();
        for p in points {
            let (dx, dy) = (p[0] - center[0], p[1] - center[1]);
            let length = (dx * dx + dy * dy).sqrt().max(0.001);
            self.vertex(p[0], p[1], 0.0, 0.0, color);
            self.vertex(p[0] + dx / length * fade, p[1] + dy / length * fade, 0.0, 0.0, color.alpha(0.0));
        }
        let count = points.len() as u32;
        for i in 0..count {
            let (a, b) = (c + 1 + i * 2, c + 1 + ((i + 1) % count) * 2);
            self.triangles.push([c, a, b]);
            self.triangles.push([a, a + 1, b + 1]);
            self.triangles.push([a, b + 1, b]);
        }
        self.flush(None);
    }

    /// The part `uv` of `texture` (left, top, right, bottom) over `rect` with
    /// its corners rounded off and its edge smooth.
    pub fn rounded_image(&mut self, rect: Rect, radius: f32, texture: TextureId, uv: [f32; 4], tint: Color) {
        let rect = self.snapped(rect);
        let at = |x: f32, y: f32| [uv[0] + (uv[2] - uv[0]) * (x - rect.x) / rect.w, uv[1] + (uv[3] - uv[1]) * (y - rect.y) / rect.h];
        let [u, v] = at(rect.cx(), rect.cy());
        let center = self.vertex(rect.cx(), rect.cy(), u, v, tint);
        let steps = self.steps(radius);
        // MSAA needs no feather, and so nothing cut off for one.
        let (inner, half) = if self.smoothed { (rect, 0.0) } else { self.under_feather(rect) };
        let around: Vec<u32> = Self::outline_corners(inner, [radius - half; 4], steps)
            .iter()
            .map(|&([x, y], _)| {
                let [u, v] = at(x, y);
                self.vertex(x, y, u, v, tint)
            })
            .collect();
        for i in 0..around.len() {
            self.triangles.push([center, around[i], around[(i + 1) % around.len()]]);
        }
        if !self.smoothed {
            self.feather(&around);
        }
        self.flush(Some(texture));
    }

    /// A ring from `hole` out to `radius`, smooth outside: a disc. With a
    /// texture, the part `uv` of it (left, top, right, bottom) is printed on
    /// the disc, turned by `angle`.
    pub fn disc(&mut self, [cx, cy]: [f32; 2], radius: f32, hole: f32, texture: Option<TextureId>, uv: [f32; 4], angle: f32, tint: Color) {
        let count = (self.steps(radius) * 4).max(40);
        let (uc, vc) = ((uv[0] + uv[2]) / 2.0, (uv[1] + uv[3]) / 2.0);
        let (du, dv) = ((uv[2] - uv[0]) / 2.0, (uv[3] - uv[1]) / 2.0);
        let (turn_sin, turn_cos) = angle.sin_cos();
        let mut outer = Vec::with_capacity(count);
        let mut inner = Vec::with_capacity(count);
        for i in 0..count {
            let (sin, cos) = (i as f32 / count as f32 * std::f32::consts::TAU).sin_cos();
            // Where on the print this direction is, before it was turned.
            let (px, py) = (cos * turn_cos + sin * turn_sin, sin * turn_cos - cos * turn_sin);
            for (ring, distance) in [(&mut outer, radius), (&mut inner, hole)] {
                let part = distance / radius;
                ring.push(self.vertex(cx + cos * distance, cy + sin * distance, uc + px * du * part, vc + py * dv * part, tint));
            }
        }
        for i in 0..count {
            let j = (i + 1) % count;
            self.triangles.push([inner[i], outer[i], outer[j]]);
            self.triangles.push([inner[i], outer[j], inner[j]]);
        }
        if !self.smoothed {
            self.feather(&outer);
        }
        self.flush(texture);
    }

    /// `texture` over `rect`, multiplied by `tint`.
    pub fn image(&mut self, rect: Rect, texture: TextureId, tint: Color) {
        self.image_part(rect, texture, [0.0, 0.0, 1.0, 1.0], tint, tint);
    }

    /// Part of `texture` with a vertical tint gradient.
    pub fn image_part(&mut self, rect: Rect, texture: TextureId, uv: [f32; 4], top: Color, bottom: Color) {
        self.grid(rect, uv, 1, |_, y| if y <= rect.y { top } else { bottom });
        self.flush(Some(texture));
    }

    /// `texture` stretched in perspective onto four corners, clockwise from
    /// its top left, its far side being the shorter.
    pub fn stretched(&mut self, corners: [[f32; 2]; 4], texture: TextureId, top: Color, bottom: Color) {
        self.stretched_part(corners, texture, [0.0, 0.0, 1.0, 1.0], top, bottom);
    }

    /// As [`Self::stretched`], with the part `uv` of the texture (left, top,
    /// right, bottom).
    pub fn stretched_part(&mut self, corners: [[f32; 2]; 4], texture: TextureId, uv: [f32; 4], top: Color, bottom: Color) {
        let [tl, tr, ..] = corners;
        // Long enough to be cut into as many strips as the perspective needs.
        let from = Rect::new(0.0, 0.0, length(tr[0] - tl[0], tr[1] - tl[1]).max(1.0), 1.0);
        let outer = (self.warp.replace(Warp::new(from, corners)), std::mem::replace(&mut self.soft, false));
        self.image_part(from, texture, uv, top, bottom);
        (self.warp, self.soft) = outer;
    }

    /// A line a pixel wide from `a` to `b`, fading to nothing either side, so
    /// that many of them close together do not ripple.
    pub fn hairline(&mut self, mut a: [f32; 2], mut b: [f32; 2], color: Color) {
        if self.snaps() {
            for axis in [0, 1] {
                if a[axis] == b[axis] {
                    let row = (self.origin[axis] + a[axis] * self.scale).floor() + 0.5;
                    a[axis] = (row - self.origin[axis]) / self.scale;
                    b[axis] = a[axis];
                }
            }
        }
        let length = length(b[0] - a[0], b[1] - a[1]).max(0.001);
        let pixel = 1.0 / self.scale.max(0.001);
        let out = [(a[1] - b[1]) / length * pixel, (b[0] - a[0]) / length * pixel];
        let clear = color.alpha(0.0);
        let soft = std::mem::replace(&mut self.soft, false);
        for side in [-1.0, 1.0] {
            let off = |p: [f32; 2]| [p[0] + out[0] * side, p[1] + out[1] * side];
            self.quad([a, b, off(b), off(a)], [color, color, clear, clear]);
        }
        self.soft = soft;
    }

    pub fn icon(&mut self, icon: Icon, cx: f32, cy: f32, size: f32, color: Color) {
        let uv = self.assets.icon_uv(icon);
        self.grid(Rect::centered(cx, cy, size, size), uv, 1, |_, _| color);
        self.flush(Some(self.assets.icons(size * self.scale)));
    }

    /// A soft round spot of light, `w` by `h`.
    pub fn glow(&mut self, cx: f32, cy: f32, w: f32, h: f32, color: Color) {
        let uv = self.assets.icon_uv(Icon::Glow);
        self.grid(Rect::centered(cx, cy, w, h), uv, 1, |_, _| color);
        self.flush(Some(self.assets.icons(w.max(h) * self.scale)));
    }

    pub fn measure(&self, face: Face, text: &str) -> f32 {
        self.assets.measure(face, text, self.text_scale)
    }

    /// Whether what is drawn lies flat on the screen, where lettering is put
    /// on whole pixels to stay sharp. On a case, which moves by parts of a
    /// pixel, that would make it jiggle.
    fn still(&self) -> bool {
        self.card.is_none() && self.warp.is_none() && self.turn.is_none()
    }

    /// Draws one line with its top at `y` and returns its width.
    pub fn text(&mut self, x: f32, y: f32, face: Face, color: Color, text: &str) -> f32 {
        let (font, unit) = self.assets.lettering(face, self.text_scale);
        let baseline = y + self.assets.face(face).ascent * self.text_scale;
        // A glyph that is a texel to a pixel, or all but, is put on whole
        // pixels and drawn exactly so.
        let exact = self.still() && (unit * self.scale - 1.0).abs() < 0.02;
        let size = if exact { self.pixel() } else { unit };
        let (atlas_w, atlas_h) = self.assets.font_atlas_size();
        let mut pen = x;
        // Letters have soft edges of their own.
        let soft = std::mem::replace(&mut self.soft, false);
        let placed = std::mem::replace(&mut self.placed, true);
        for ch in text.chars() {
            let glyph = font.glyph(ch);
            if glyph.w > 0 {
                let (mut left, mut top) = (pen + glyph.xoff as f32 * unit, baseline + glyph.yoff as f32 * unit);
                if exact {
                    let whole = |at: f32, origin: f32| ((origin + at * self.scale + 0.5).floor() - origin) / self.scale;
                    (left, top) = (whole(left, self.origin[0]), whole(top, self.origin[1]));
                }
                let rect = Rect::new(left, top, glyph.w as f32 * size, glyph.h as f32 * size);
                let uv = [
                    glyph.x as f32 / atlas_w,
                    glyph.y as f32 / atlas_h,
                    (glyph.x + glyph.w as u16) as f32 / atlas_w,
                    (glyph.y + glyph.h as u16) as f32 / atlas_h,
                ];
                self.grid(rect, uv, 1, |_, _| color);
            }
            pen += glyph.advance * unit;
        }
        self.soft = soft;
        self.placed = placed;
        self.flush(Some(self.assets.font_texture));
        pen - x
    }

    /// One letter with the middle of its shape at (`cx`, `cy`), for a badge
    /// round it: a line of text is centred by its box, which sits a letter low.
    pub fn letter(&mut self, cx: f32, cy: f32, face: Face, color: Color, letter: char) {
        let (font, unit) = self.assets.lettering(face, self.text_scale);
        let glyph = font.glyph(letter);
        let ascent = self.assets.face(face).ascent * self.text_scale;
        let x = cx - (glyph.xoff as f32 + glyph.w as f32 / 2.0) * unit;
        let y = cy - ascent - (glyph.yoff as f32 + glyph.h as f32 / 2.0) * unit;
        self.text(x, y, face, color, letter.encode_utf8(&mut [0; 4]));
    }

    /// Where a line's top goes for the middle of its capitals to be at `cy`.
    /// Its box has more above the letters than below, so centring that sits
    /// words low.
    pub fn top_for(&self, face: Face, cy: f32) -> f32 {
        let (font, unit) = self.assets.lettering(face, self.text_scale);
        let capital = font.glyph('H');
        cy - self.assets.face(face).ascent * self.text_scale - (capital.yoff as f32 + capital.h as f32 / 2.0) * unit
    }

    /// One line with the middle of its letters at `cy`, from `x`.
    pub fn text_mid(&mut self, x: f32, cy: f32, face: Face, color: Color, text: &str) -> f32 {
        self.text(x, self.top_for(face, cy), face, color, text)
    }

    /// The same, about `cx`.
    pub fn text_mid_center(&mut self, cx: f32, cy: f32, face: Face, color: Color, text: &str) {
        self.text_center(cx, self.top_for(face, cy), face, color, text);
    }

    /// The same, ending at `right`.
    pub fn text_mid_right(&mut self, right: f32, cy: f32, face: Face, color: Color, text: &str) -> f32 {
        self.text_right(right, self.top_for(face, cy), face, color, text)
    }

    pub fn text_center(&mut self, cx: f32, y: f32, face: Face, color: Color, text: &str) {
        let width = self.measure(face, text);
        let x = cx - width / 2.0;
        // Lettering sized to what it is on moves and grows with that.
        let flat = self.still() && self.text_scale == 1.0;
        self.text(if flat { x.floor() } else { x }, y, face, color, text);
    }

    pub fn text_right(&mut self, right: f32, y: f32, face: Face, color: Color, text: &str) -> f32 {
        let width = self.measure(face, text);
        self.text((right - width).floor(), y, face, color, text);
        width
    }

    /// Text shortened with an ellipsis to fit `max` pixels.
    pub fn fit(&self, face: Face, text: &str, max: f32) -> String {
        if self.measure(face, text) <= max {
            return text.to_string();
        }
        let ellipsis = self.measure(face, "…");
        let mut out = String::new();
        let mut width = 0.0;
        for ch in text.chars() {
            let mut buffer = [0; 4];
            width += self.measure(face, ch.encode_utf8(&mut buffer));
            if width + ellipsis > max {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }

    /// Drawn text with a dark offset copy behind it, for text on pictures.
    pub fn text_shadowed(&mut self, x: f32, y: f32, face: Face, color: Color, text: &str) -> f32 {
        self.text(x + 1.0, y + 2.0, face, Color::BLACK.alpha(0.35 * color.a), text);
        self.text(x, y, face, color, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gathered_things_share_draws_and_keep_their_own_order() {
        // Told apart by their clips, as a texture cannot be made here.
        let state = |left| DrawState { clip: Some(ClipRect { left, top: 0, right: 9, bottom: 9 }), ..DrawState::default() };
        let mut gathered = Gathered::default();
        let corner = Vertex { position: [0.0; 2], uv: [0.0; 2], color: Color::WHITE.premultiplied() };
        // Two things of a plate, then a picture of their own, then a shadow.
        for picture in [1, 2, 1] {
            gathered.from = 0;
            for draw in [0, picture, 3] {
                gathered.add(state(draw), &[corner; 3], &[[0, 1, 2]]);
            }
        }
        let order: Vec<_> = gathered.batches.iter().map(|batch| batch.state.clip.unwrap().left).collect();
        assert_eq!(order[0], 0);
        assert_eq!(order[3], 3);
        assert_eq!(order.len(), 4);
        // Indices stay with their own vertices.
        assert_eq!(gathered.batches[0].triangles, [[0, 1, 2], [3, 4, 5], [6, 7, 8]]);
    }
}
