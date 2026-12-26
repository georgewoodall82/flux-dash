//! The profile's avatar, from what the console's avatar system loads, drawn
//! live by the graphics chip.
//!
//! That is two buffers and the addresses they are at. The first ("assets")
//! holds the skeleton and, for each of the avatar's models, its textures,
//! colours and draw calls. The second ("gpu") holds the vertices, indices and
//! texels. The preview reads them from files: `assets.bin`, `gpu.bin` and,
//! for the addresses, `info.txt`.
//!
//! The models come in a bind pose with the arms out, so the processor moves
//! their vertices into each pose and works out how the light falls on them.
//! The graphics chip fills the triangles, into a picture of twice the size it
//! is shown at, which smooths the edges. A model's textures are laid on one
//! after another, each made at loading into a picture that simply goes over
//! what is below it.

use std::collections::HashMap;
use std::fs;
use std::num::NonZeroU32;
use std::path::Path;

use xbox360_draw::draw::{BlendMode, Depth, DrawList, DrawState, Rgba8, SkinDraw, TextureId};
use xbox360_draw::image::Image;
use xbox360_draw::skin::{self, Lighting, SkinId, SkinVertex};
use xbox360_draw::texture::TextureStore;

use crate::art::Picture;
use crate::idle::{self, Clip, Move, Player, Pose};
use crate::xenos::tiled_index;

/// Texels of the drawn picture along each side of a shown pixel.
const SUPERSAMPLE: u32 = 2;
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
/// The shortest time between two poses: 30 a second, however fast the
/// dashboard is drawing, with some slack for frames that come early.
const POSE_SECONDS: f32 = 0.030;
/// Poses of the animation looked at to fit the picture round it.
const FRAMED_EVERY: usize = 3;

/// The pose used without the console's clips: which joints are turned out of
/// the bind pose, about which world axis, and by how many degrees. Every avatar
/// has the same skeleton. Positive x is the figure's left.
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
}

/// What one model is coloured with.
struct Material {
    textures: Vec<Option<Texels>>,
    /// Colours by their number in the file.
    colours: [Vec3; 32],
    /// What each texture is for: its number, the texture and its UV layer.
    layers: Vec<(u32, usize, usize)>,
}

#[derive(Clone, Copy)]
struct Vertex {
    /// Where it is in the bind pose.
    bind: Vec3,
    /// Up to four joints pull on it, with these weights.
    pull: [(u8, u8); 4],
    uv: [[f32; 2]; LAYERS],
    /// Darkening painted into the model.
    occlusion: f32,
}

struct Model {
    mask: u32,
    material: Material,
    vertices: Vec<Vertex>,
    triangles: Vec<[usize; 3]>,
    /// For each vertex, which of the model's places it is at.
    places: Vec<usize>,
    place_count: usize,
}

/// A joint as the avatar describes it.
struct Bone {
    parent: usize,
    /// Where it is in the bind pose.
    bind: Vec3,
    scale: Vec3,
}

/// A joint moved into a pose.
struct Joint {
    turn: Matrix,
    /// Where it is in the bind pose and in the pose.
    bind: Vec3,
    posed: Vec3,
    scale: Vec3,
}

fn skeleton(data: &Export) -> Option<Vec<Bone>> {
    let count = data.word(0x20)? as usize;
    let records = data.pointer(0x24)?;
    if count > 256 {
        return None;
    }
    (0..count)
        .map(|i| {
            let at = records + i * 0x60;
            Some(Bone { parent: data.word(at)? as usize, bind: data.vec3(at + 16)?, scale: data.vec3(at + 80)? })
        })
        .collect()
}

fn matrix([x, y, z, w]: [f32; 4]) -> Matrix {
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// The skeleton in `pose`, or in the standing pose of `POSE` without one.
fn posed(bones: &[Bone], pose: Option<&Pose>) -> Vec<Joint> {
    let mut joints: Vec<Joint> = Vec::with_capacity(bones.len());
    for (i, bone) in bones.iter().enumerate() {
        let step = pose.and_then(|pose| pose.get(i)).copied();
        let step = step.unwrap_or(Move { turn: [0.0, 0.0, 0.0, 1.0], shift: [0.0; 3], scale: [1.0; 3] });
        let mut own = matrix(step.turn);
        if pose.is_none() {
            for &(joint, axis, degrees) in &POSE {
                if joint == i {
                    own = multiply(&rotation(axis, degrees), &own);
                }
            }
        }
        // Parents come before their children.
        let (turned, at) = match joints.get(bone.parent) {
            Some(p) => {
                // A clip's turns are within the parent; those of `POSE` are
                // about the world's axes.
                let turned = if pose.is_some() { multiply(&p.turn, &own) } else { multiply(&own, &p.turn) };
                (turned, add(p.posed, turn(&p.turn, add(sub(bone.bind, p.bind), step.shift))))
            }
            None => (own, add(bone.bind, step.shift)),
        };
        let scale = std::array::from_fn(|k| bone.scale[k] * step.scale[k]);
        joints.push(Joint { turn: turned, bind: bone.bind, posed: at, scale });
    }
    joints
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

/// The model at `record`, in the bind pose.
fn model(data: &Export, record: usize, mask: u32) -> Option<Model> {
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
            let pull = std::array::from_fn(|k| (v[20 + k], v[16 + k]));
            let mut uv = [[0.0; 2]; LAYERS];
            for (k, uv) in uv.iter_mut().enumerate().take(layers) {
                let pair = |o: usize| bytes(v, o).map(|b| half(u16::from_be_bytes(b)));
                *uv = [pair(28 + 4 * k)?, pair(30 + 4 * k)?];
            }
            vertices.push(Vertex { bind, pull, uv, occlusion: f32::from(v[25]) / 255.0 });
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
    let mut seen: HashMap<[i32; 3], usize> = HashMap::new();
    let places = vertices
        .iter()
        .map(|v| {
            let next = seen.len();
            *seen.entry(v.bind.map(|c| (c * 20_000.0).round() as i32)).or_insert(next)
        })
        .collect();
    let place_count = seen.len();
    Some(Model { mask, material, vertices, triangles, places, place_count })
}

/// Where the model's vertices are with the skeleton like this.
fn skin(model: &Model, joints: &[Joint]) -> Vec<Vec3> {
    model
        .vertices
        .iter()
        .map(|v| {
            let (mut position, mut total) = ([0.0; 3], 0.0);
            for &(joint, weight) in &v.pull {
                let weight = f32::from(weight);
                let Some(joint) = joints.get(usize::from(joint)).filter(|_| weight > 0.0) else {
                    continue;
                };
                let local = sub(v.bind, joint.bind);
                let local = [local[0] * joint.scale[0], local[1] * joint.scale[1], local[2] * joint.scale[2]];
                position = add(position, scale(add(joint.posed, turn(&joint.turn, local)), weight));
                total += weight;
            }
            if total > 0.0 { scale(position, 1.0 / total) } else { v.bind }
        })
        .collect()
}

/// Smooth normals, shared by all vertices at the same place so that seams do
/// not show.
fn normals(model: &Model, positions: &[Vec3]) -> Vec<Vec3> {
    let mut sums = vec![[0.0; 3]; model.place_count];
    for t in &model.triangles {
        let [a, b, c] = t.map(|i| positions[i]);
        let face = cross(sub(b, a), sub(c, a));
        for i in t {
            let sum = &mut sums[model.places[*i]];
            // Halves that are mirror images wind the other way.
            *sum = if dot(*sum, face) < 0.0 { sub(*sum, face) } else { add(*sum, face) };
        }
    }
    model.places.iter().map(|&place| normalize(sums[place])).collect()
}

/// The colour a layer of kind `kind` puts over what is below, and how much of
/// it, for a texel of its texture. `None` for kinds that show nothing.
fn coat_texel(kind: u32, t: [f32; 4], colours: &[Vec3; 32]) -> Option<(Vec3, f32)> {
    let rgb = [t[0], t[1], t[2]];
    Some(match kind {
        // The texture as it is.
        1 => (rgb, 1.0),
        // Parts in the colours the owner chose, one channel each.
        2 => {
            let (mut sum, mut covered) = ([0.0; 3], 0.0);
            for (i, &amount) in rgb.iter().enumerate() {
                let amount = amount * t[3];
                sum = mix(sum, colours[0x16 + i], amount);
                covered += amount * (1.0 - covered);
            }
            let colour = if covered > 0.0 { scale(sum, 1.0 / covered) } else { sum };
            (colour, covered)
        }
        // A print.
        3 => (rgb, t[3]),
        // Eyebrows.
        7 => (scale(colours[0x11], t[0]), t[3]),
        // Eyes: iris, lid and white.
        9 => (add(add(scale(colours[0x10], t[0]), scale(colours[0x12], t[1])), [t[2]; 3]), t[3]),
        // Mouth: lips, teeth and the line between.
        12 => (add(scale(colours[0x0F], t[0] + t[2] * 0.9), [t[1]; 3]), t[3]),
        _ => return None,
    })
}

fn byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// The picture a layer lays on, premultiplied.
fn coat_image(kind: u32, texels: &Texels, colours: &[Vec3; 32]) -> Option<Image> {
    let pixels = texels
        .pixels
        .iter()
        .map(|p| {
            let (colour, alpha) = coat_texel(kind, p.map(|c| f32::from(c) / 255.0), colours)?;
            let [r, g, b] = colour.map(|c| byte(c.clamp(0.0, 1.0) * alpha));
            Some(Rgba8::new(r, g, b, byte(alpha)))
        })
        .collect::<Option<Vec<_>>>()?;
    Image::new(NonZeroU32::new(texels.width as u32)?, NonZeroU32::new(texels.height as u32)?, pixels).ok()
}

/// One layer of a model's surface.
struct Coat {
    model: usize,
    /// Its picture and which of the vertices' UVs place it; the bare surface
    /// has a colour instead.
    image: Option<(usize, usize)>,
    colour: Vec3,
    /// The first layer of its model, which keeps its depth.
    surface: bool,
    /// Those of the model's triangles it shows on.
    triangles: Vec<[u32; 3]>,
}

/// Whether `image` shows anything on the triangle with these UVs.
fn shows(image: &Image, uv: [[f32; 2]; 3]) -> bool {
    let (width, height) = (image.width().get() as usize, image.height().get() as usize);
    let range = |k: usize, size: usize| {
        let low = uv.iter().map(|u| u[k]).fold(f32::MAX, f32::min);
        let high = uv.iter().map(|u| u[k]).fold(f32::MIN, f32::max);
        let texel = |v: f32| (v.max(0.0) as usize).min(size - 1);
        texel(low * size as f32 - 1.0)..=texel(high * size as f32 + 1.0)
    };
    range(1, height).any(|y| range(0, width).any(|x| image.pixels()[y * width + x].alpha() > 0))
}

/// An avatar ready to be posed, and the pictures it wears.
struct Figure {
    bones: Vec<Bone>,
    models: Vec<Model>,
    /// The surfaces of all models first, then what goes over them.
    coats: Vec<Coat>,
    female: bool,
}

impl Figure {
    fn new(data: &Export) -> Option<(Self, Vec<Image>)> {
        let bones = skeleton(data)?;
        let count = data.word(0x08)? as usize;
        let components = data.pointer(0x0C)?;
        let records = data.pointer(0x10)?;
        let (mut models, mut images) = (Vec::new(), Vec::new());
        let (mut surfaces, mut layers) = (Vec::new(), Vec::new());
        let mut female = false;
        for i in 0..count.min(16) {
            let record = components + i * 0x20;
            let mask = data.word(record)?;
            // The last part of the body's id says which body it is.
            if mask == BODY {
                female = data.word(record + 8)? & 0xFFFF == 2;
            }
            let model = model(data, records + i * 0x34, mask)?;
            let all = || model.triangles.iter().map(|t| t.map(|i| i as u32)).collect::<Vec<_>>();
            let material = &model.material;
            // The head is skin with the face drawn over it.
            let head = material.layers.iter().any(|&(kind, ..)| kind >= 5);
            let first = material.layers.first().map(|&(kind, ..)| kind);
            if first != Some(1) {
                let colour = if head { material.colours[0x0D] } else { [0.5; 3] };
                surfaces.push(Coat { model: i, image: None, colour, surface: true, triangles: all() });
            }
            for (n, &(kind, texture, layer)) in material.layers.iter().enumerate() {
                let texels = material.textures.get(texture).and_then(Option::as_ref);
                let Some(image) = texels.and_then(|t| coat_image(kind, t, &material.colours)) else {
                    continue;
                };
                // A texture shown as it is needs nothing under it.
                let surface = n == 0 && kind == 1;
                let triangles: Vec<_> = model
                    .triangles
                    .iter()
                    .filter(|t| surface || shows(&image, t.map(|i| model.vertices[i].uv[layer])))
                    .map(|t| t.map(|i| i as u32))
                    .collect();
                if triangles.is_empty() {
                    continue;
                }
                let coat = Coat { model: i, image: Some((images.len(), layer)), colour: [1.0; 3], surface, triangles };
                images.push(image);
                if surface { surfaces.push(coat) } else { layers.push(coat) }
            }
            models.push(model);
        }
        surfaces.append(&mut layers);
        Some((Self { bones, models, coats: surfaces, female }, images))
    }

    /// The vertices of every model in `pose`, turned to the camera.
    fn pose(&self, pose: Option<&Pose>) -> Vec<Vec<Vec3>> {
        let joints = posed(&self.bones, pose);
        let yaw = rotation(Axis::Y, YAW);
        self.models.iter().map(|m| skin(m, &joints).into_iter().map(|p| turn(&yaw, p)).collect()).collect()
    }

    /// A framing `height` tall that holds the figure in all of `poses`.
    fn framing<'a>(&self, poses: impl IntoIterator<Item = Option<&'a Pose>>, height: u32) -> Option<Framing> {
        let mut middle = None;
        let (mut side, mut top, mut bottom) = (0.0f32, f32::MAX, f32::MIN);
        for pose in poses {
            let positions = self.pose(pose);
            let all = || positions.iter().flatten().copied();
            let middle = *middle.get_or_insert_with(|| all().map(|p| p[1]).fold(0.0f32, f32::max) * 0.55);
            for p in all() {
                let (x, y, _) = project(middle, p);
                side = side.max(x.abs());
                (top, bottom) = (top.min(y), bottom.max(y));
            }
        }
        if !(bottom > top && side > 0.0 && (16..=1024).contains(&height)) {
            return None;
        }
        // A pixel to spare on each side. The figure's own upright is the
        // middle of the picture.
        let zoom = (height - 2) as f32 / (bottom - top);
        let width = ((2.0 * side * zoom).ceil() as u32 + 2).next_multiple_of(2).min(height);
        Some(Framing { middle: middle?, top, zoom, width, height })
    }
}

/// The view from the camera: across, down and one over the distance.
fn project(middle: f32, p: Vec3) -> (f32, f32, f32) {
    let near = 1.0 / (DISTANCE - p[2]).max(0.1);
    (p[0] * near, (middle - p[1]) * near, near)
}

/// How a figure is fitted into its picture. The same for every frame of an
/// animation, so that it stands still while it moves.
struct Framing {
    /// The height the camera looks from.
    middle: f32,
    /// The highest the figure reaches, as the camera sees it.
    top: f32,
    /// Shown pixels to a unit of the camera's view.
    zoom: f32,
    width: u32,
    height: u32,
}

/// Where the joint takes a vertex from the bind pose, once the figure has
/// been turned to the camera: a turn and scale, and a shift.
fn placement(joint: Option<&Joint>, yaw: &Matrix) -> (Matrix, Vec3) {
    let Some(joint) = joint else {
        return (*yaw, [0.0; 3]);
    };
    let turned = multiply(yaw, &joint.turn);
    let matrix: Matrix = std::array::from_fn(|i| std::array::from_fn(|k| turned[i][k] * joint.scale[k]));
    (matrix, sub(turn(yaw, joint.posed), turn(&matrix, joint.bind)))
}

/// The joints of `pose` as the skin takes them: across, down and away from the
/// camera, in the pixels of the picture it is drawn into. The last one leaves
/// a vertex where it is, for those that nothing pulls on.
fn skin_pose(bones: &[Bone], framing: &Framing, pose: Option<&Pose>) -> skin::Pose {
    let yaw = rotation(Axis::Y, YAW);
    let joints = posed(bones, pose);
    let zoom = framing.zoom * SUPERSAMPLE as f32;
    let rows = joints
        .iter()
        .map(Some)
        .chain([None])
        .map(|joint| {
            let ([x, y, z], [across, up, forward]) = placement(joint, &yaw);
            [
                [x[0] * zoom, x[1] * zoom, x[2] * zoom, across * zoom],
                [-y[0] * zoom, -y[1] * zoom, -y[2] * zoom, (framing.middle - up) * zoom],
                [-z[0], -z[1], -z[2], DISTANCE - forward],
            ]
        })
        .collect();
    skin::Pose {
        joints: rows,
        center: [(framing.width * SUPERSAMPLE) as f32 / 2.0, SUPERSAMPLE as f32 - framing.top * zoom],
        near_depth: 2.0,
        normal_scale: [1.0, -1.0, -zoom],
        // A lamp up and to the left, light from all round, and the bright
        // edge the console gives its avatars.
        lighting: Lighting { direction: normalize([-0.45, 0.55, 0.70]), ambient: 0.56, diffuse: 0.52, rim: 0.22 },
    }
}

/// The joints that pull on a vertex and how hard, out of 255 between them.
/// `still` is the joint for a vertex that none does.
fn influences(pull: &[(u8, u8); 4], joints: usize, still: u8) -> ([u8; 4], [u8; 4]) {
    let held: [u32; 4] = pull.map(|(joint, weight)| if usize::from(joint) < joints { u32::from(weight) } else { 0 });
    let total: u32 = held.iter().sum();
    if total == 0 {
        return ([still; 4], [255, 0, 0, 0]);
    }
    let mut weights = held.map(|weight| (weight * 255 / total) as u8);
    // What rounding down lost goes to the strongest.
    let lost = 255 - weights.iter().map(|&w| u32::from(w)).sum::<u32>();
    if let Some(strongest) = weights.iter_mut().max() {
        *strongest += lost as u8;
    }
    (pull.map(|(joint, _)| joint), weights)
}

/// The vertices of `model` as the skin keeps them, to be given a colour and a
/// UV layer by each of its coats. The body is drawn in under the clothes.
fn skin_vertices(model: &Model, bones: &[Bone], rest: Option<&Pose>) -> Vec<SkinVertex> {
    let bind: Vec<Vec3> = model.vertices.iter().map(|v| v.bind).collect();
    let mut facing = normals(model, &bind);
    let mut positions = bind;
    if model.mask == BODY {
        // Which way is out shows in the standing pose, where the figure's own
        // upright is its middle.
        let yaw = rotation(Axis::Y, YAW);
        let joints = posed(bones, rest);
        let standing: Vec<Vec3> = skin(model, &joints).into_iter().map(|p| turn(&yaw, p)).collect();
        for ((((normal, position), there), outward), vertex) in
            facing.iter_mut().zip(&mut positions).zip(&standing).zip(normals(model, &standing)).zip(&model.vertices)
        {
            let out = if dot(outward, [there[0], 0.0, there[2]]) < 0.0 { scale(outward, -1.0) } else { outward };
            let pulled = vertex.pull.iter().fold([0.0; 3], |sum, &(joint, weight)| match joints.get(usize::from(joint)) {
                Some(joint) => add(sum, scale(turn(&placement(Some(joint), &yaw).0, *normal), f32::from(weight))),
                None => sum,
            });
            if dot(pulled, out) < 0.0 {
                *normal = scale(*normal, -1.0);
            }
            *position = sub(*position, scale(*normal, UNDER_CLOTHES));
        }
    }
    // Indices past the skeleton count for nothing.
    let still = bones.len() as u8;
    model
        .vertices
        .iter()
        .zip(positions)
        .zip(facing)
        .map(|((vertex, position), normal)| {
            let (joints, weights) = influences(&vertex.pull, bones.len(), still);
            SkinVertex { position, normal, uv: [0.0; 2], color: Rgba8::TRANSPARENT, joints, weights }
        })
        .collect()
}

/// A run of the skin's vertices drawn in one way.
#[derive(Clone, Copy)]
struct Part {
    /// Which of the pictures it wears.
    image: Option<usize>,
    depth: Depth,
    blend: BlendMode,
    first: u32,
    count: u32,
}

/// The figure's coats as one skin, three vertices to a triangle, and the parts
/// of it. The rim is added on top of each surface.
fn dress(figure: &Figure, rest: Option<&Pose>) -> (Vec<SkinVertex>, Vec<Part>) {
    let models: Vec<Vec<SkinVertex>> = figure.models.iter().map(|m| skin_vertices(m, &figure.bones, rest)).collect();
    let (mut vertices, mut parts) = (Vec::new(), Vec::new());
    let coats = figure.coats.iter().map(|coat| (coat, false));
    let rims = figure.coats.iter().filter(|coat| coat.surface).map(|coat| (coat, true));
    for (coat, rim) in coats.chain(rims) {
        let first = vertices.len() as u32;
        let layer = coat.image.map_or(0, |(_, layer)| layer);
        for &index in coat.triangles.iter().flatten() {
            let index = index as usize;
            let painted = &figure.models[coat.model].vertices[index];
            let color = if rim {
                Rgba8::TRANSPARENT
            } else {
                let [r, g, b] = coat.colour.map(|c| byte(c * (0.72 + 0.28 * painted.occlusion)));
                Rgba8::new(r, g, b, 255)
            };
            vertices.push(SkinVertex { uv: painted.uv[layer], color, ..models[coat.model][index] });
        }
        parts.push(Part {
            image: coat.image.filter(|_| !rim).map(|(image, _)| image),
            // The surfaces keep their depth; the rest is laid over them.
            depth: if coat.surface && !rim { Depth::Write } else { Depth::Test },
            blend: if rim { BlendMode::Additive } else { BlendMode::default() },
            first,
            count: vertices.len() as u32 - first,
        });
    }
    (vertices, parts)
}

/// An avatar with its animation, loaded and ready to be shown. Loading takes a
/// while, so it is done away from the drawing.
pub struct Puppet {
    bones: Vec<Bone>,
    vertices: Vec<SkinVertex>,
    parts: Vec<Part>,
    images: Vec<Image>,
    pieces: Vec<Vec<Pose>>,
    framing: Framing,
}

impl Puppet {
    /// The avatar in `data`, to be shown `height` pixels tall, moving as
    /// `clips` have it, or standing still without any.
    pub fn new(data: &Export, clips: &[Clip], height: u32) -> Option<Self> {
        let (figure, images) = Figure::new(data)?;
        // One more joint than the skeleton's is for vertices left alone.
        if figure.bones.len() >= skin::MAX_JOINTS {
            return None;
        }
        let pieces = idle::pieces(clips);
        let framing = if pieces.is_empty() {
            figure.framing([None], height)?
        } else {
            figure.framing(pieces.iter().flatten().step_by(FRAMED_EVERY).map(Some), height)?
        };
        let (vertices, parts) = dress(&figure, pieces.first().and_then(|piece| piece.first()));
        Some(Self { bones: figure.bones, vertices, parts, images, pieces, framing })
    }

    /// Whether the body is the female one, which has its own clips. `None`
    /// when `data` cannot be read.
    pub fn is_female(data: &Export) -> Option<bool> {
        Figure::new(data).map(|(figure, _)| figure.female)
    }
}

/// An avatar on show: its skin and pictures on the graphics chip and where it
/// is in its animation.
pub struct Actor {
    bones: Vec<Bone>,
    parts: Vec<Part>,
    pieces: Vec<Vec<Pose>>,
    framing: Framing,
    textures: Vec<TextureId>,
    skin: SkinId,
    /// What the figure is drawn into.
    target: TextureId,
    player: Player,
    pose: skin::Pose,
    /// Time passed since the last pose.
    waited: f32,
    /// The pose has not been drawn into the picture yet.
    undrawn: bool,
}

impl Actor {
    pub fn new(puppet: Puppet, store: &mut dyn TextureStore) -> Option<Self> {
        let Puppet { bones, vertices, parts, images, pieces, framing } = puppet;
        let size = |length: u32| NonZeroU32::new(length * SUPERSAMPLE);
        let target = store.create_scene_target(size(framing.width)?, size(framing.height)?).ok()?;
        let count = images.len();
        let textures: Vec<TextureId> = images.into_iter().map_while(|image| store.create_texture(image).ok()).collect();
        let skin = (textures.len() == count).then(|| store.create_skin(&vertices).ok()).flatten();
        let Some(skin) = skin else {
            for texture in textures.into_iter().chain([target]) {
                let _ = store.destroy_texture(texture);
            }
            return None;
        };
        let pose = skin_pose(&bones, &framing, pieces.first().and_then(|piece| piece.first()));
        let player = Player::default();
        Some(Self { bones, parts, pieces, framing, textures, skin, target, player, pose, waited: 0.0, undrawn: true })
    }

    /// The picture it is drawn into, at the size it is shown.
    pub fn picture(&self) -> Picture {
        Picture::new(self.target, self.framing.width as f32, self.framing.height as f32)
    }

    /// Moves on by `dt` seconds. True when the pose changed.
    pub fn advance(&mut self, dt: f32) -> bool {
        self.waited += dt;
        if self.waited < POSE_SECONDS {
            return false;
        }
        let waited = std::mem::take(&mut self.waited);
        let Some(pose) = self.player.advance(&self.pieces, waited) else { return false };
        self.pose = skin_pose(&self.bones, &self.framing, Some(&pose));
        self.undrawn = true;
        true
    }

    /// Draws the figure into its picture, if the pose has changed since it
    /// was last drawn: the picture keeps what is in it. The list must hold no
    /// frame commands yet.
    pub fn draw(&mut self, list: &mut DrawList) {
        if !self.undrawn || list.begin_target(self.target).is_err() {
            return;
        }
        self.undrawn = false;
        if let Ok(pose) = list.add_pose(self.pose.clone()) {
            for part in &self.parts {
                let texture = part.image.map(|image| self.textures[image]);
                let state = DrawState { texture, blend: part.blend, ..DrawState::default() };
                let draw = SkinDraw { skin: self.skin, first: part.first, count: part.count, pose };
                // The pose is in the list and the parts are whole triangles.
                let _ = list.push_skin(state, part.depth, draw);
            }
        }
        list.end_target();
    }

    pub fn release(self, store: &mut dyn TextureStore) {
        let _ = store.destroy_skin(self.skin);
        for texture in self.textures.into_iter().chain([self.target]) {
            let _ = store.destroy_texture(texture);
        }
    }
}

/// `name=0xADDRESS size` in `info.txt`.
fn address(info: &str, name: &str) -> Option<u32> {
    let value = info.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix("=0x"))?;
    u32::from_str_radix(value.split_whitespace().next()?, 16).ok()
}

/// Calls `use_it` with the avatar exported to `folder`.
pub fn with_export<T>(folder: &Path, use_it: impl FnOnce(&Export) -> T) -> Option<T> {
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
    Some(use_it(&export))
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
    fn a_broken_export_gives_no_avatar() {
        for length in [0usize, 0x20, 0x40, 0x2000] {
            let junk = vec![0xAB; length];
            let export = Export { assets: &junk, assets_base: 0, gpu: &junk, gpu_base: 0 };
            assert!(Puppet::new(&export, &[], 300).is_none());
        }
    }
}
