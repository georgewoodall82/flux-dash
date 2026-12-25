//! The profile's avatar, drawn once into a picture from what the console's
//! avatar system loads.
//!
//! That is two buffers and the addresses they are at. The first ("assets")
//! holds the skeleton and, for each of the avatar's models, its textures,
//! colours and draw calls. The second ("gpu") holds the vertices, indices and
//! texels. The preview reads them from files: `assets.bin`, `gpu.bin` and,
//! for the addresses, `info.txt`.
//!
//! The models come in a bind pose with the arms out, so they are posed here
//! and then rasterized on the CPU. That takes a moment once and nothing
//! afterwards.

use std::collections::HashMap;
use std::fs;
use std::num::NonZeroU32;
use std::path::Path;

use xbox360_draw::draw::Rgba8;
use xbox360_draw::image::Image;

use crate::xenos::tiled_index;

/// Samples along each side of a pixel.
const SAMPLES: usize = 3;
/// UV layers a vertex can carry.
const LAYERS: usize = 6;
/// The component mask of the bare body, which lies under the clothes.
const BODY: u32 = 0x02;
/// How far the body is drawn in, so it does not show through the clothes.
const UNDER_CLOTHES: f32 = 0.004;
/// Turn of the whole figure, in degrees.
const YAW: f32 = -14.0;
/// Distance of the camera, in metres. Far, so the perspective stays mild.
const DISTANCE: f32 = 4.0;

/// Which joints of the avatar skeleton are turned out of the bind pose, about
/// which world axis, and by how many degrees. Every avatar has the same
/// skeleton. Positive x is the figure's left.
const POSE: [(usize, Axis, f32); 6] = [
    (20, Axis::Z, -74.0),
    (22, Axis::Z, 74.0),
    (25, Axis::Z, -5.0),
    (28, Axis::Z, 5.0),
    (25, Axis::X, -9.0),
    (28, Axis::X, -9.0),
];

#[derive(Clone, Copy)]
enum Axis {
    X,
    Y,
    Z,
}

type Vec3 = [f32; 3];
type Matrix = [[f32; 3]; 3];

const IDENTITY: Matrix = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, s: f32) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(a: Vec3) -> Vec3 {
    let length = dot(a, a).sqrt();
    if length > 1e-12 { scale(a, 1.0 / length) } else { [0.0, 0.0, 1.0] }
}

fn mix(a: Vec3, b: Vec3, t: f32) -> Vec3 {
    add(a, scale(sub(b, a), t))
}

fn turn(m: &Matrix, v: Vec3) -> Vec3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let column = |j: usize| [b[0][j], b[1][j], b[2][j]];
    std::array::from_fn(|i| std::array::from_fn(|j| dot(a[i], column(j))))
}

fn rotation(axis: Axis, degrees: f32) -> Matrix {
    let (s, c) = degrees.to_radians().sin_cos();
    match axis {
        Axis::X => [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]],
        Axis::Y => [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
        Axis::Z => [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]],
    }
}

/// The loaded buffers. Every read is checked, so that a file that is cut
/// short or laid out differently gives no picture instead of a crash.
pub struct Export<'a> {
    pub assets: &'a [u8],
    pub assets_base: u32,
    pub gpu: &'a [u8],
    pub gpu_base: u32,
}

fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 31);
    let mantissa = f32::from(bits & 1023);
    sign * match exponent {
        0 => mantissa * (1.0 / 16_777_216.0),
        31 => 0.0,
        _ => (1.0 + mantissa / 1024.0) * f32::from_bits(((exponent - 15 + 127) as u32) << 23),
    }
}

impl Export<'_> {
    fn word(&self, at: usize) -> Option<u32> {
        bytes(self.assets, at).map(u32::from_be_bytes)
    }

    fn float(&self, at: usize) -> Option<f32> {
        self.word(at).map(f32::from_bits).filter(|v| v.is_finite())
    }

    fn vec3(&self, at: usize) -> Option<Vec3> {
        Some([self.float(at)?, self.float(at + 4)?, self.float(at + 8)?])
    }

    /// The pointer at `at`, as an offset into the assets.
    fn pointer(&self, at: usize) -> Option<usize> {
        let offset = self.word(at)?.checked_sub(self.assets_base)? as usize;
        (offset < self.assets.len()).then_some(offset)
    }

    /// The pointer at `at`, as an offset into the graphics memory.
    fn gpu_pointer(&self, at: usize) -> Option<usize> {
        let offset = self.word(at)?.checked_sub(self.gpu_base)? as usize;
        (offset < self.gpu.len()).then_some(offset)
    }
}

/// A texture, decoded to straight RGBA.
struct Texels {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 4]>,
}

/// The colours of the four palette entries of a DXT colour block.
fn palette(c0: u16, c1: u16, opaque: bool) -> [[u8; 4]; 4] {
    let expand = |c: u16| {
        let (r, g, b) = ((c >> 11) as u32, ((c >> 5) & 63) as u32, (c & 31) as u32);
        [(r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2)]
    };
    let (a, b) = (expand(c0), expand(c1));
    let blend = |wa: u32, wb: u32| {
        let c: [u8; 3] = std::array::from_fn(|i| ((wa * a[i] + wb * b[i]) / (wa + wb)) as u8);
        [c[0], c[1], c[2], 255]
    };
    if c0 > c1 || opaque {
        [blend(1, 0), blend(0, 1), blend(2, 1), blend(1, 2)]
    } else {
        [blend(1, 0), blend(0, 1), blend(1, 1), [0; 4]]
    }
}

impl Texels {
    /// Decodes a DXT1, DXT3 or DXT5 texture at `data` in the graphics memory.
    fn decode(gpu: &[u8], data: usize, format: u32, width: u32, height: u32) -> Option<Self> {
        let kind = format & 0x3F;
        let block_bytes: u32 = match kind {
            18 => 8,
            19 | 20 => 16,
            _ => return None,
        };
        if !(1..=1024).contains(&width) || !(1..=1024).contains(&height) {
            return None;
        }
        let (blocks_w, blocks_h) = (width.div_ceil(4), height.div_ceil(4));
        let (width, height) = (width as usize, height as usize);
        let mut pixels = vec![[0; 4]; width * height];
        for by in 0..blocks_h {
            for bx in 0..blocks_w {
                let index = if format & crate::xenos::TILED != 0 {
                    tiled_index(bx, by, blocks_w, block_bytes)
                } else {
                    by * blocks_w.next_multiple_of(32) + bx
                };
                let at = data + (index * block_bytes) as usize;
                let mut block = [0u8; 16];
                let size = block_bytes as usize;
                block[..size].copy_from_slice(gpu.get(at..at + size)?);
                // Texture data is stored in big-endian words of 16 bits.
                for pair in block[..size].chunks_exact_mut(2) {
                    pair.swap(0, 1);
                }
                let colour = &block[size - 8..size];
                let c0 = u16::from_le_bytes([colour[0], colour[1]]);
                let c1 = u16::from_le_bytes([colour[2], colour[3]]);
                let bits = u32::from_le_bytes([colour[4], colour[5], colour[6], colour[7]]);
                let colours = palette(c0, c1, kind != 18);
                let alphas = u64::from_le_bytes(block[..8].try_into().expect("eight bytes"));
                let (a0, a1) = (u32::from(block[0]), u32::from(block[1]));
                for i in 0..16 {
                    let (x, y) = (bx as usize * 4 + i % 4, by as usize * 4 + i / 4);
                    if x >= width || y >= height {
                        continue;
                    }
                    let mut pixel = colours[((bits >> (2 * i)) & 3) as usize];
                    if kind == 19 {
                        pixel[3] = ((alphas >> (4 * i)) & 15) as u8 * 17;
                    } else if kind == 20 {
                        let code = ((alphas >> (16 + 3 * i)) & 7) as u32;
                        pixel[3] = match code {
                            0 => a0,
                            1 => a1,
                            _ if a0 > a1 => ((8 - code) * a0 + (code - 1) * a1) / 7,
                            6 => 0,
                            7 => 255,
                            _ => ((6 - code) * a0 + (code - 1) * a1) / 5,
                        } as u8;
                    }
                    pixels[y * width + x] = pixel;
                }
            }
        }
        Some(Self { width, height, pixels })
    }

    /// Bilinear sample, clamped to the edges. Channels from 0 to 1.
    fn sample(&self, uv: [f32; 2]) -> [f32; 4] {
        let x = (uv[0] * self.width as f32 - 0.5).clamp(0.0, (self.width - 1) as f32);
        let y = (uv[1] * self.height as f32 - 0.5).clamp(0.0, (self.height - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.width - 1), (y0 + 1).min(self.height - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| self.pixels[y * self.width + x];
        let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
        std::array::from_fn(|i| {
            let top = f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * fx;
            let bottom = f32::from(c[i]) + (f32::from(d[i]) - f32::from(c[i])) * fx;
            (top + (bottom - top) * fy) / 255.0
        })
    }
}

/// How one model is coloured.
struct Material {
    textures: Vec<Option<Texels>>,
    /// Colours by their number in the file.
    colours: [Vec3; 32],
    /// What each texture is for: its number, the texture and its UV layer.
    layers: Vec<(u32, usize, usize)>,
}

impl Material {
    fn colour(&self, uv: &[[f32; 2]; LAYERS]) -> Vec3 {
        let sample = |texture: usize, layer: usize| {
            self.textures.get(texture)?.as_ref().map(|t| t.sample(uv[layer]))
        };
        // The head is skin with the face drawn over it; its textures say
        // which colour goes where, one channel each.
        let head = self.layers.iter().any(|&(kind, ..)| kind >= 5);
        let mut colour = if head { self.colours[0x0D] } else { [0.5; 3] };
        for &(kind, texture, layer) in &self.layers {
            let Some(t) = sample(texture, layer) else {
                continue;
            };
            let rgb = [t[0], t[1], t[2]];
            match kind {
                // The texture as it is.
                1 => colour = rgb,
                // Parts in the colours the owner chose.
                2 => {
                    for (i, &amount) in rgb.iter().enumerate() {
                        colour = mix(colour, self.colours[0x16 + i], amount * t[3]);
                    }
                }
                // A print.
                3 => colour = mix(colour, rgb, t[3]),
                // Eyebrows.
                7 => colour = mix(colour, scale(self.colours[0x11], t[0]), t[3]),
                // Eyes: iris, lid and white.
                9 => {
                    let iris = scale(self.colours[0x10], t[0]);
                    let lid = scale(self.colours[0x12], t[1]);
                    colour = mix(colour, add(add(iris, lid), [t[2]; 3]), t[3]);
                }
                // Mouth: lips, teeth and the line between.
                12 => {
                    let lips = scale(self.colours[0x0F], t[0] + t[2] * 0.9);
                    colour = mix(colour, add(lips, [t[1]; 3]), t[3]);
                }
                _ => {}
            }
        }
        colour
    }
}

#[derive(Clone, Copy)]
struct Vertex {
    position: Vec3,
    uv: [[f32; 2]; LAYERS],
    /// Darkening painted into the model.
    occlusion: f32,
}

struct Model {
    mask: u32,
    material: Material,
    vertices: Vec<Vertex>,
    triangles: Vec<[usize; 3]>,
}

struct Joint {
    turn: Matrix,
    /// Where it is in the bind pose and in the pose.
    bind: Vec3,
    posed: Vec3,
    scale: Vec3,
}

fn skeleton(data: &Export) -> Option<Vec<Joint>> {
    let count = data.word(0x20)? as usize;
    let records = data.pointer(0x24)?;
    if count > 256 {
        return None;
    }
    let mut joints: Vec<Joint> = Vec::with_capacity(count);
    for i in 0..count {
        let at = records + i * 0x60;
        let parent = data.word(at)? as usize;
        let bind = data.vec3(at + 16)?;
        let mut own = IDENTITY;
        for &(joint, axis, degrees) in &POSE {
            if joint == i {
                own = multiply(&rotation(axis, degrees), &own);
            }
        }
        // Parents come before their children.
        let (turned, posed) = match joints.get(parent) {
            Some(p) => (multiply(&own, &p.turn), add(p.posed, turn(&p.turn, sub(bind, p.bind)))),
            None => (own, bind),
        };
        joints.push(Joint { turn: turned, bind, posed, scale: data.vec3(at + 80)? });
    }
    Some(joints)
}

fn material(data: &Export, record: usize) -> Option<Material> {
    let count = data.word(record + 24)? as usize;
    let table = data.pointer(record + 28)?;
    let textures = (0..count.min(16))
        .map(|i| {
            let at = table + i * 0x2C;
            let (format, width, height) = (data.word(at)?, data.word(at + 4)?, data.word(at + 8)?);
            Texels::decode(data.gpu, data.gpu_pointer(at + 36)?, format, width, height)
        })
        .collect();
    let mut colours = [[0.5; 3]; 32];
    let mut layers = Vec::new();
    // Records of six words: colours are kind 3, textures kind 1.
    let mut at = data.pointer(record + 44)? + 4;
    for _ in 0..32 {
        let id = data.word(at + 4)?;
        match data.word(at)? {
            3 => {
                if let Some(colour) = colours.get_mut(id as usize) {
                    *colour = data.vec3(at + 8)?;
                }
            }
            1 => {
                let which = data.word(at + 8)?;
                let (texture, layer) = ((which >> 16) as usize, (which & 0xFFFF) as usize);
                if layer < LAYERS {
                    layers.push((id, texture, layer));
                }
            }
            _ => break,
        }
        at += 24;
    }
    Some(Material { textures, colours, layers })
}

/// The model at `record`, moved into the pose.
fn model(data: &Export, record: usize, mask: u32, joints: &[Joint]) -> Option<Model> {
    let material = material(data, record)?;
    let draws = data.word(record + 20)? as usize;
    let params = data.pointer(record + 44)?;
    let (mut vertices, mut triangles) = (Vec::new(), Vec::new());
    for draw in 0..draws.min(8) {
        let at = params + 0x1E4 + draw * 0x200;
        let (faces, count) = (data.word(at)? as usize, data.word(at + 4)? as usize);
        let (layers, stride) = (data.word(at + 8)? as usize, data.word(at + 12)? as usize);
        if layers > LAYERS || stride != 28 + 4 * layers || count > 0x1_0000 || faces > 0x2_0000 {
            return None;
        }
        let points = data.gpu_pointer(at + 20)?;
        let indices = data.gpu_pointer(at + 24)?;
        let first = vertices.len();
        for i in 0..count {
            let v = data.gpu.get(points + i * stride..points + (i + 1) * stride)?;
            let float = |o: usize| bytes(v, o).map(|b| f32::from_bits(u32::from_be_bytes(b)));
            let bind = [float(0)?, float(4)?, float(8)?];
            if !bind.iter().all(|c| c.is_finite()) {
                return None;
            }
            // Up to four joints pull on a vertex.
            let (mut position, mut total) = ([0.0; 3], 0.0);
            for k in 0..4 {
                let weight = f32::from(v[16 + k]);
                let Some(joint) = joints.get(usize::from(v[20 + k])).filter(|_| weight > 0.0) else {
                    continue;
                };
                let local = sub(bind, joint.bind);
                let local = [local[0] * joint.scale[0], local[1] * joint.scale[1], local[2] * joint.scale[2]];
                position = add(position, scale(add(joint.posed, turn(&joint.turn, local)), weight));
                total += weight;
            }
            let position = if total > 0.0 { scale(position, 1.0 / total) } else { bind };
            let mut uv = [[0.0; 2]; LAYERS];
            for (k, uv) in uv.iter_mut().enumerate().take(layers) {
                let pair = |o: usize| bytes(v, o).map(|b| half(u16::from_be_bytes(b)));
                *uv = [pair(28 + 4 * k)?, pair(30 + 4 * k)?];
            }
            vertices.push(Vertex { position, uv, occlusion: f32::from(v[25]) / 255.0 });
        }
        for i in 0..faces {
            let mut triangle = [0; 3];
            for (k, corner) in triangle.iter_mut().enumerate() {
                let index = usize::from(u16::from_be_bytes(bytes(data.gpu, indices + (i * 3 + k) * 2)?));
                if index >= count {
                    return None;
                }
                *corner = first + index;
            }
            triangles.push(triangle);
        }
    }
    Some(Model { mask, material, vertices, triangles })
}

/// Smooth normals, shared by all vertices at the same place so that seams do
/// not show.
fn normals(model: &Model) -> Vec<Vec3> {
    let key = |p: Vec3| p.map(|c| (c * 20_000.0).round() as i32);
    let mut sums: HashMap<[i32; 3], Vec3> = HashMap::new();
    for t in &model.triangles {
        let [a, b, c] = t.map(|i| model.vertices[i].position);
        let face = cross(sub(b, a), sub(c, a));
        for p in [a, b, c] {
            let sum = sums.entry(key(p)).or_insert([0.0; 3]);
            // Halves that are mirror images wind the other way.
            *sum = if dot(*sum, face) < 0.0 { sub(*sum, face) } else { add(*sum, face) };
        }
    }
    model.vertices.iter().map(|v| normalize(sums.get(&key(v.position)).copied().unwrap_or([0.0; 3]))).collect()
}

/// A vertex on screen: x, y, and one over its distance.
#[derive(Clone, Copy)]
struct Point {
    x: f32,
    y: f32,
    near: f32,
    normal: Vec3,
}

struct Canvas {
    width: usize,
    height: usize,
    depth: Vec<f32>,
    colour: Vec<[u8; 4]>,
}

impl Canvas {
    fn triangle(&mut self, points: [Point; 3], vertices: [&Vertex; 3], material: &Material) {
        let [a, b, c] = points;
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area.abs() < 1e-6 {
            return;
        }
        let low = |p: f32, q: f32, r: f32| p.min(q).min(r).floor().max(0.0) as usize;
        let high = |p: f32, q: f32, r: f32, limit: usize| (p.max(q).max(r).ceil().max(0.0) as usize).min(limit);
        for y in low(a.y, b.y, c.y)..high(a.y, b.y, c.y, self.height) {
            for x in low(a.x, b.x, c.x)..high(a.x, b.x, c.x, self.width) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let edge = |p: Point, q: Point| ((q.x - p.x) * (py - p.y) - (q.y - p.y) * (px - p.x)) / area;
                let w = [edge(b, c), edge(c, a), edge(a, b)];
                if w.iter().any(|&w| w < -1e-5) {
                    continue;
                }
                let near = w[0] * a.near + w[1] * b.near + w[2] * c.near;
                let at = y * self.width + x;
                if near <= self.depth[at] {
                    continue;
                }
                // Weights that are right in perspective.
                let w = [w[0] * a.near / near, w[1] * b.near / near, w[2] * c.near / near];
                let blend = |p: f32, q: f32, r: f32| w[0] * p + w[1] * q + w[2] * r;
                let uv: [[f32; 2]; LAYERS] = std::array::from_fn(|k| {
                    std::array::from_fn(|i| blend(vertices[0].uv[k][i], vertices[1].uv[k][i], vertices[2].uv[k][i]))
                });
                let mut normal =
                    normalize(std::array::from_fn(|i| blend(a.normal[i], b.normal[i], c.normal[i])));
                if normal[2] < 0.0 {
                    normal = scale(normal, -1.0);
                }
                let occlusion = blend(vertices[0].occlusion, vertices[1].occlusion, vertices[2].occlusion);
                // A lamp up and to the left, light from all round, and a
                // bright edge as the console gives its avatars.
                let lamp = dot(normal, normalize([-0.45, 0.55, 0.70])).max(0.0);
                let light = (0.56 + 0.52 * lamp) * (0.72 + 0.28 * occlusion);
                let rim = (1.0 - normal[2]).powi(3) * 0.22;
                let colour = material.colour(&uv).map(|c| ((c * light + rim).clamp(0.0, 1.0) * 255.0) as u8);
                self.depth[at] = near;
                self.colour[at] = [colour[0], colour[1], colour[2], 255];
            }
        }
    }

    /// Averages the samples into an image of premultiplied pixels.
    fn resolve(&self) -> Option<Image> {
        let (width, height) = (self.width / SAMPLES, self.height / SAMPLES);
        let mut pixels = Vec::with_capacity(width * height);
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0u32; 4];
                for sy in 0..SAMPLES {
                    for sx in 0..SAMPLES {
                        let sample = self.colour[(y * SAMPLES + sy) * self.width + x * SAMPLES + sx];
                        for (total, channel) in sum.iter_mut().zip(sample) {
                            *total += u32::from(channel);
                        }
                    }
                }
                let [r, g, b, a] = sum.map(|total| (total / (SAMPLES * SAMPLES) as u32) as u8);
                pixels.push(Rgba8::new(r, g, b, a));
            }
        }
        Image::new(NonZeroU32::new(width as u32)?, NonZeroU32::new(height as u32)?, pixels).ok()
    }
}

/// The avatar standing, `height` pixels tall, on a clear background.
pub fn render(data: &Export, height: u32) -> Option<Image> {
    let joints = skeleton(data)?;
    let count = data.word(0x08)? as usize;
    let components = data.pointer(0x0C)?;
    let records = data.pointer(0x10)?;
    let yaw = rotation(Axis::Y, YAW);
    let mut models = Vec::new();
    for i in 0..count.min(16) {
        let mask = data.word(components + i * 0x20)?;
        let mut model = model(data, records + i * 0x34, mask, &joints)?;
        for v in &mut model.vertices {
            v.position = turn(&yaw, v.position);
        }
        models.push(model);
    }

    let all = || models.iter().flat_map(|m| m.vertices.iter().map(|v| v.position));
    let middle = all().map(|p| p[1]).fold(0.0f32, f32::max) * 0.55;
    // The view from the camera, before it is scaled to the picture.
    let project = |p: Vec3| {
        let near = 1.0 / (DISTANCE - p[2]).max(0.1);
        (p[0] * near, (middle - p[1]) * near, near)
    };
    let mut bounds = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in all() {
        let (x, y, _) = project(p);
        bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
    }
    let [left, top, right, bottom] = bounds;
    if !(right > left && bottom > top) || !(16..=1024).contains(&height) {
        return None;
    }
    let margin = SAMPLES as f32;
    let high = height as usize * SAMPLES;
    let zoom = (high as f32 - 2.0 * margin) / (bottom - top);
    let wide = (((right - left) * zoom + 2.0 * margin).ceil() as usize).next_multiple_of(SAMPLES);
    if wide > 2 * high {
        return None;
    }
    let mut canvas = Canvas { width: wide, height: high, depth: vec![0.0; wide * high], colour: vec![[0; 4]; wide * high] };
    for model in &models {
        let normals = normals(model);
        let points: Vec<Point> = model
            .vertices
            .iter()
            .zip(&normals)
            .map(|(v, &normal)| {
                // Normals may face either way; turn them outwards from the
                // figure's own axis before drawing the body in.
                let out = if dot(normal, [v.position[0], 0.0, v.position[2]]) < 0.0 { scale(normal, -1.0) } else { normal };
                let position = if model.mask == BODY { sub(v.position, scale(out, UNDER_CLOTHES)) } else { v.position };
                let (x, y, near) = project(position);
                Point { x: (x - left) * zoom + margin, y: (y - top) * zoom + margin, near, normal }
            })
            .collect();
        for &t in &model.triangles {
            canvas.triangle(t.map(|i| points[i]), t.map(|i| &model.vertices[i]), &model.material);
        }
    }
    canvas.resolve()
}

/// `name=0xADDRESS size` in `info.txt`.
fn address(info: &str, name: &str) -> Option<u32> {
    let value = info.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix("=0x"))?;
    u32::from_str_radix(value.split_whitespace().next()?, 16).ok()
}

/// Draws the avatar exported to `folder`. `None` when there is no export, or
/// one that cannot be read.
pub fn load(folder: &Path, height: u32) -> Option<Image> {
    let read = |name: &str| {
        let path = folder.join(name);
        (fs::metadata(&path).ok()?.len() <= 16 << 20).then(|| fs::read(path).ok())?
    };
    let info = String::from_utf8(read("info.txt")?).ok()?;
    let (assets, gpu) = (read("assets.bin")?, read("gpu.bin")?);
    let export = Export {
        assets: &assets,
        assets_base: address(&info, "result")?,
        gpu: &gpu,
        gpu_base: address(&info, "gpu")?,
    };
    render(&export, height)
}

/// Changes when an older cached picture no longer shows what `render` draws.
const CACHE_MAGIC: &[u8; 8] = b"FLUXAV01";

/// A drawn avatar as a file, so the next start need not draw it again. `key`
/// says which avatar it is.
pub fn to_cache(key: &[u8], image: &Image) -> Vec<u8> {
    let sizes = [key.len() as u32, image.width().get(), image.height().get()];
    let mut file = CACHE_MAGIC.to_vec();
    file.extend(sizes.iter().flat_map(|n| n.to_be_bytes()));
    file.extend_from_slice(key);
    file.extend(image.pixels().iter().flat_map(|p| p.0.to_be_bytes()));
    file
}

/// The picture in `file`, if it is of the avatar `key` and `height` tall.
pub fn from_cache(file: &[u8], key: &[u8], height: u32) -> Option<Image> {
    let rest = file.strip_prefix(CACHE_MAGIC)?;
    let size = |at| bytes(rest, at).map(u32::from_be_bytes);
    let (length, width) = (size(0)? as usize, size(4)?);
    if size(8)? != height || width > 2 * height {
        return None;
    }
    let rest = rest.get(12..)?;
    if rest.get(..length)? != key {
        return None;
    }
    let pixels = &rest[length..];
    if pixels.len() != width as usize * height as usize * 4 {
        return None;
    }
    let pixels = pixels.chunks_exact(4).map(|p| Rgba8(u32::from_be_bytes([p[0], p[1], p[2], p[3]]))).collect();
    Image::new(NonZeroU32::new(width)?, NonZeroU32::new(height)?, pixels).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_gives_the_addresses() {
        let info = "result=0xffcdf000 31616\ngpu=0xfe59f000 868352";
        assert_eq!(address(info, "result"), Some(0xffcd_f000));
        assert_eq!(address(info, "gpu"), Some(0xfe59_f000));
        assert_eq!(address(info, "other"), None);
    }

    #[test]
    fn half_floats() {
        assert_eq!(half(0x3C00), 1.0);
        assert_eq!(half(0x3800), 0.5);
        assert_eq!(half(0xC000), -2.0);
        assert_eq!(half(0), 0.0);
    }

    #[test]
    fn a_cached_picture_comes_back_only_for_its_own_avatar() {
        let pixels = vec![Rgba8(1), Rgba8(2), Rgba8(3), Rgba8(4), Rgba8(5), Rgba8(6)];
        let image = Image::new(NonZeroU32::new(2).unwrap(), NonZeroU32::new(3).unwrap(), pixels).unwrap();
        let file = to_cache(b"mine", &image);
        assert_eq!(from_cache(&file, b"mine", 3).unwrap().pixels(), image.pixels());
        assert!(from_cache(&file, b"other", 3).is_none());
        assert!(from_cache(&file, b"mine", 4).is_none());
        assert!(from_cache(&file[..file.len() - 1], b"mine", 3).is_none());
        assert!(from_cache(&file[..10], b"mine", 3).is_none());
    }

    #[test]
    fn a_broken_export_gives_no_picture() {
        for length in [0usize, 0x20, 0x40, 0x2000] {
            let junk = vec![0xAB; length];
            let export = Export { assets: &junk, assets_base: 0, gpu: &junk, gpu_base: 0 };
            assert!(render(&export, 300).is_none());
        }
    }
}
