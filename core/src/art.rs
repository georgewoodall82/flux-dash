//! Cover pictures: decoded once, scaled down, compressed and saved, and read
//! back from then on. Drawn small, a picture loads only its smaller copies.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Instant, UNIX_EPOCH};
use std::num::NonZeroU32;

use crate::covers;
use crate::theme::WRAP_SPINE;
use xbox360_draw::draw::{Rgba8, TextureId};
use xbox360_draw::dxt::Dxt1;
use xbox360_draw::image::{AlphaMode, Image};
use xbox360_draw::texture::TextureStore;

use crate::details::Details;
use crate::drive;
use crate::library::Game;

/// Covers kept at once: more than any list shows. Compressed, one takes a
/// third of a megabyte whole and a quarter of that in small copies.
const CAPACITY: usize = 192;
/// Covers asked for before any is on screen.
const PREFETCHED: usize = CAPACITY - 32;
/// Threads loading at once.
pub const LOADERS: usize = 2;
/// Pictures each has waiting, so that none waits for the next frame.
const QUEUED: usize = 3;
/// Pictures uploaded in one frame at most.
const TAKEN_A_FRAME: usize = 8;
/// The largest a kept cover is: the size XboxUnity's whole wraps come in, so
/// that they are not resampled, which blurs their lettering.
const MAX_WIDTH: u32 = 900;
const MAX_HEIGHT: u32 = 600;
/// Marks a key that is a file's path, not a game's.
const FILE_KEY: &str = "file:";
/// The same, for a picture to be drawn as large as the screen.
const WIDE_KEY: &str = "wide:";
/// Marks a picture that is only in memory.
const HELD_KEY: &str = "held:";
/// The largest a picture is kept, unless it is to fill the screen.
const LIMIT: [u32; 2] = [MAX_WIDTH, MAX_HEIGHT];
const WIDE_LIMIT: [u32; 2] = [1024, 576];
/// Pictures that large kept at once: each takes three hundred kilobytes.
const WIDE_KEPT: usize = 12;
/// Larger files are not read: a cover is never this big.
const MAX_FILE: u64 = 4 << 20;

#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub texture: TextureId,
    pub width: f32,
    pub height: f32,
    /// The texture at half and a quarter of the size.
    smaller: [Option<TextureId>; 2],
    /// The colour that stands out most in it.
    pub tint: [u8; 3],
    /// The share of its height that a cover's banner takes at the top, or 0.
    pub banner: f32,
    /// What its front looks like, to know another picture of the same.
    look: Option<covers::Look>,
}

impl Picture {
    /// A picture drawn from the one texture at any size.
    pub fn new(texture: TextureId, width: f32, height: f32) -> Self {
        Self { texture, width, height, smaller: [None; 2], tint: NO_TINT, banner: 0.0, look: None }
    }

    /// Whether the fronts of this picture and of `other` are to all appearance
    /// the same.
    pub fn same_printing(&self, other: &Self) -> bool {
        matches!((&self.look, &other.look), (Some(mine), Some(theirs)) if covers::same_printing(mine, theirs))
    }

    /// The texture to draw when the whole picture would cover `width` by
    /// `height` pixels of the screen: one near that size, since a much larger
    /// one comes out jagged.
    pub fn sized(&self, width: f32, height: f32) -> TextureId {
        // How many texels fall on a pixel, between across and down.
        let ratio = (self.width / width.max(1.0) * (self.height / height.max(1.0))).sqrt();
        let level = if ratio > 2.8 { 2 } else if ratio > SOFTEST { 1 } else { 0 };
        self.smaller[..level].iter().rev().find_map(|&texture| texture).unwrap_or(self.texture)
    }

    /// This picture where the quarter size copy is not to be used.
    pub fn without_quarter(self) -> Self {
        Self { smaller: [self.smaller[0], None], ..self }
    }

    fn destroy(self, store: &mut dyn TextureStore) {
        for texture in [Some(self.texture), self.smaller[0], self.smaller[1]].into_iter().flatten() {
            let _ = store.destroy_texture(texture);
        }
    }
}

/// The most texels of the whole picture that fall on a pixel before the half
/// size copy is drawn instead.
const SOFTEST: f32 = 1.75;

/// A picture as it is handed to the renderer.
enum Pixels {
    Plain(Image),
    Packed(Dxt1),
}

impl Pixels {
    fn upload(self, store: &mut dyn TextureStore) -> Option<TextureId> {
        match self {
            Self::Plain(image) => store.create_texture(image),
            Self::Packed(picture) => store.create_dxt1_texture(picture),
        }
        .ok()
    }
}

/// A picture and its smaller copies, as they are made off the drawing loop.
struct Levels {
    /// The size of the whole picture, loaded or not.
    width: u32,
    height: u32,
    full: Option<Pixels>,
    /// At half and a quarter of the size.
    smaller: Vec<Pixels>,
    tint: [u8; 3],
    banner: f32,
    look: Option<covers::Look>,
}

/// What a picture with no colour to speak of gives.
const NO_TINT: [u8; 3] = [128, 128, 128];

/// The average of `colours`, the vivid and bright ones counting for far more,
/// so that a little red on a lot of grey gives red.
fn tint_of(colours: impl Iterator<Item = [u8; 3]>) -> [u8; 3] {
    let mut sum = [0u64; 3];
    let mut weights = 0;
    for colour in colours {
        let [r, g, b] = colour.map(u64::from);
        let (high, low) = (r.max(g).max(b), r.min(g).min(b));
        let vivid = (high - low) * high / 255;
        let weight = 1 + vivid * vivid / 16;
        for (total, channel) in sum.iter_mut().zip([r, g, b]) {
            *total += channel * weight;
        }
        weights += weight;
    }
    if weights == 0 {
        return NO_TINT;
    }
    sum.map(|total| (total / weights) as u8)
}

fn tint(pixels: &Pixels) -> [u8; 3] {
    match pixels {
        Pixels::Plain(image) => tint_of(image.pixels().iter().filter(|p| p.alpha() > 127).map(|p| [p.red(), p.green(), p.blue()])),
        // The two colours each block is made of say enough.
        Pixels::Packed(picture) => tint_of(picture.words().chunks_exact(4).flat_map(|block| [block[0], block[1]]).map(|c| {
            // Five, six and five bits, spread over eight.
            let channel = |bits: u32, of: u32| (bits * 255 / of) as u8;
            let c = u32::from(c);
            [channel(c >> 11, 31), channel((c >> 5) & 63, 63), channel(c & 31, 31)]
        })),
    }
}

/// What the front of a picture looks like, from a copy of it that is `width`
/// by `height` before its padding.
fn look(pixels: &Pixels, width: u32, height: u32) -> Option<covers::Look> {
    let decoded;
    let image = match pixels {
        Pixels::Plain(image) => image,
        Pixels::Packed(picture) => {
            decoded = picture.decode();
            &decoded
        }
    };
    let across = image.width().get() as usize;
    let (width, height) = ((width.min(image.width().get())) as usize, height.min(image.height().get()) as usize);
    covers::look_of(width, height, |x, y| {
        let pixel = image.pixels()[y * across + x];
        [pixel.red(), pixel.green(), pixel.blue()]
    })
}

enum Entry {
    Wanted { full: bool },
    /// `stale` while a changed file is loading to take its place.
    Ready { picture: Picture, used: u64, full: bool, asked: bool, stale: bool },
    /// No picture, or one that cannot be decoded.
    Missing,
}

#[derive(Default)]
pub struct Art {
    entries: HashMap<String, Entry>,
    /// Keys to load, the next one last.
    queue: Vec<(String, usize)>,
    /// Covers still to be saved ready for loading, when there is nothing else
    /// to do: each with its game's key, the next one last.
    prepare: Vec<(String, PathBuf)>,
    loaders: Vec<Loader>,
    /// What the loaders' threads run first.
    workers: [Option<fn()>; LOADERS],
    /// Where covers are saved ready for loading.
    cache: Option<PathBuf>,
    /// The files of pictures that are only in memory.
    held: HashMap<String, Vec<u8>>,
    /// Pictures taken in so far.
    loaded: usize,
    /// What games are about, and pictures from them.
    pub details: Details,
    /// Covers saved so far, since when, and whether that has been reported.
    prepared: usize,
    preparing: Option<Instant>,
    notes: Vec<String>,
    /// How many there have been.
    noted: usize,
    frame: u64,
}

/// Box filter down to fit `limit`, the sides rounded to multiples of `SIDE`
/// where the picture is large enough to be compressed.
fn shrink(image: Image, limit: [u32; 2]) -> Image {
    let (width, height) = (image.width().get(), image.height().get());
    let scale = (limit[0] as f32 / width as f32).min(limit[1] as f32 / height as f32).min(1.0);
    let (mut w, mut h) = ((width as f32 * scale).round() as u32, (height as f32 * scale).round() as u32);
    if h >= SMALLEST_LEVELLED {
        let round = |side: u32| ((side + SIDE / 2) / SIDE).max(1) * SIDE;
        (w, h) = (round(w), round(h));
    }
    if (w, h) == (width, height) { image } else { resized(&image, w.max(1), h.max(1)) }
}

/// Pictures narrower than this are not saved ready for loading: they take
/// little to decode, and a store front is soon replaced by a whole cover.
const SAVED_FROM: u32 = 400;
/// Lines about how long pictures took that are passed on, at most.
const NOTES: usize = 100;
/// Smaller pictures than this are never drawn small enough to need a copy.
const SMALLEST_LEVELLED: u32 = 200;
/// What the sides of a compressed picture are multiples of: a whole block.
const SIDE: u32 = 4;

/// The mean of each block of four pixels.
fn halved(source: &[Rgba8], width: usize) -> Vec<Rgba8> {
    let mut pixels = Vec::with_capacity(source.len() / 4);
    for rows in source.chunks_exact(2 * width) {
        let (top, bottom) = rows.split_at(width);
        pixels.extend(top.chunks_exact(2).zip(bottom.chunks_exact(2)).map(|(a, b)| {
            let mean = |channel: fn(&Rgba8) -> u8| ((u32::from(channel(&a[0])) + u32::from(channel(&a[1])) + u32::from(channel(&b[0])) + u32::from(channel(&b[1]))) >> 2) as u8;
            Rgba8::new(mean(|p| p.red()), mean(|p| p.green()), mean(|p| p.blue()), mean(|p| p.alpha()))
        }));
    }
    pixels
}

/// The mean of the source pixels that each pixel of a `w` by `h` copy covers.
/// Division is slow on the console, so it is done ahead: once for each place
/// along a side, and once for each number of pixels there is to average.
fn averaged(source: &[Rgba8], width: u32, height: u32, w: u32, h: u32) -> Vec<Rgba8> {
    let span = |at: u32, out: u32, from: u32| (at * from / out) as usize..((at + 1) * from).div_ceil(out).min(from) as usize;
    let across: Vec<_> = (0..w).map(|x| span(x, w, width)).collect();
    let down: Vec<_> = (0..h).map(|y| span(y, h, height)).collect();
    let longest = |spans: &[std::ops::Range<usize>]| spans.iter().map(ExactSizeIterator::len).max().unwrap_or(1);
    // 2^24 over each count: exact below 256 pixels, which is all but the
    // most extreme shrinking.
    let shares: Vec<u32> = (0..=(longest(&across) * longest(&down)) as u32).map(|count| (1u32 << 24).div_ceil(count.max(1))).collect();
    let width = width as usize;
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for rows in down {
        let block = &source[rows.start * width..rows.end * width];
        for columns in &across {
            let (mut r, mut g, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
            for row in block.chunks_exact(width) {
                for p in &row[columns.start..columns.end] {
                    r += u32::from(p.red());
                    g += u32::from(p.green());
                    b += u32::from(p.blue());
                    a += u32::from(p.alpha());
                }
            }
            let count = rows.len() * columns.len();
            let mean = |sum: u32| if count < 256 { (sum.wrapping_mul(shares[count]) >> 24) as u8 } else { (sum / count as u32) as u8 };
            pixels.push(Rgba8::new(mean(r), mean(g), mean(b), mean(a)));
        }
    }
    pixels
}

/// Box filter to `w` by `h`.
fn resized(image: &Image, w: u32, h: u32) -> Image {
    let (width, height) = (image.width().get(), image.height().get());
    let source = image.pixels();
    let pixels = if (w * 2, h * 2) == (width, height) { halved(source, width as usize) } else { averaged(source, width, height, w, h) };
    rebuilt(image, w, h, pixels)
}

/// A picture of `pixels`, with the alpha of the one they came from.
fn rebuilt(image: &Image, w: u32, h: u32, pixels: Vec<Rgba8>) -> Image {
    let size = |v| NonZeroU32::new(v).expect("at least one");
    let rebuilt = match image.alpha_mode() {
        AlphaMode::Straight => Image::new_straight(size(w), size(h), pixels),
        AlphaMode::Premultiplied => Image::new(size(w), size(h), pixels),
    };
    rebuilt.expect("layout of a resized image")
}

/// The picture with its last column and row repeated until its sides are whole
/// blocks. Copies are made so rather than resampled, which would blur them.
fn padded(image: Image) -> Image {
    let (width, height) = (image.width().get(), image.height().get());
    let (w, h) = (width.next_multiple_of(SIDE), height.next_multiple_of(SIDE));
    if (w, h) == (width, height) {
        return image;
    }
    let source = image.pixels();
    let pixels = (0..h).flat_map(|y| (0..w).map(move |x| source[(y.min(height - 1) * width + x.min(width - 1)) as usize])).collect();
    rebuilt(&image, w, h, pixels)
}

/// Between these shares of a cover's height its banner ends.
const BANNER_WITHIN: [f32; 2] = [0.06, 0.15];

/// The share of a cover's height that the banner at its top takes: Xbox 360,
/// Indie and the like all end in a straight line across the front. 0 when there
/// is none, or the picture is not shaped like a cover.
fn banner_of(image: &Image) -> f32 {
    let (width, height) = (image.width().get() as usize, image.height().get() as usize);
    let shape = width as f32 / height as f32;
    // A whole wrap has its front to the right of the spine.
    let left = if (1.3..1.7).contains(&shape) {
        (width as f32 * WRAP_SPINE[1]) as usize
    } else if (0.6..0.8).contains(&shape) {
        0
    } else {
        return 0.0;
    };
    if height < SMALLEST_LEVELLED as usize {
        return 0.0;
    }
    let pixels = image.pixels();
    // The edges of a scan are left out.
    let margin = (width - left) / 25;
    let across = left + margin..width - margin;
    // An edge may be a little soft, so the rows compared are apart.
    let reach = (height / 300).max(1);
    let [from, to] = BANNER_WITHIN.map(|share| (height as f32 * share) as usize);
    let edge = |y: usize| {
        let differing = across.clone().filter(|&x| {
            let (a, b) = (pixels[(y - reach) * width + x], pixels[(y + reach) * width + x]);
            u32::from(a.red().abs_diff(b.red())) + u32::from(a.green().abs_diff(b.green())) + u32::from(a.blue().abs_diff(b.blue())) > 48
        });
        differing.count() * 5 >= across.len() * 4
    };
    // The lowest, since a banner can have lines within it.
    (from..to).rev().find(|&y| edge(y)).map_or(0.0, |y| (y + 1) as f32 / height as f32)
}

/// The picture with copies at half and a quarter of its size, compressed
/// where it can be.
fn levels(image: Image) -> Levels {
    let (width, height) = (image.width().get(), image.height().get());
    let banner = banner_of(&image);
    let mut smaller = Vec::new();
    if height >= SMALLEST_LEVELLED {
        let half = resized(&image, (width / 2).max(1), (height / 2).max(1));
        let quarter = resized(&half, (width / 4).max(1), (height / 4).max(1));
        let (half, quarter) = (padded(half), padded(quarter));
        if let (Some(full), Some(half), Some(quarter)) = (Dxt1::compress(&image), Dxt1::compress(&half), Dxt1::compress(&quarter)) {
            let (full, half, quarter) = (Pixels::Packed(full), Pixels::Packed(half), Pixels::Packed(quarter));
            return Levels { width, height, banner, look: look(&half, width / 2, height / 2), tint: tint(&quarter), full: Some(full), smaller: vec![half, quarter] };
        }
        smaller = vec![Pixels::Plain(half), Pixels::Plain(quarter)];
    }
    let full = Pixels::Plain(image);
    Levels { width, height, banner, look: smaller.first().map_or_else(|| look(&full, width, height), |half| look(half, width / 2, height / 2)), tint: tint(smaller.last().unwrap_or(&full)), full: Some(full), smaller }
}

// A saved cover is a header, then the blocks of the half, the quarter and the
// whole, so that the smaller copies are read without the rest.
const MAGIC: &[u8; 4] = b"FXT3";
/// The magic, what it was made from, the size and the banner.
const HEADER: usize = 22;

/// The size of the copy `parts` times smaller than a compressed picture.
fn copy_size(width: u32, height: u32, parts: u32) -> (u32, u32) {
    ((width / parts).next_multiple_of(SIDE), (height / parts).next_multiple_of(SIDE))
}

/// Bytes of the blocks of a picture, 8 for every 16 pixels.
fn block_bytes(width: u32, height: u32) -> usize {
    (width / 4) as usize * (height / 4) as usize * 8
}

/// What a saved cover was made from: the length and time of the file.
fn stamp(source: &Path) -> Option<(u32, u64)> {
    let file = fs::metadata(source).ok()?;
    let time = file.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok()).map_or(0, |since| since.as_secs());
    Some((u32::try_from(file.len()).ok().filter(|&length| u64::from(length) <= MAX_FILE)?, time))
}

/// The name a cover is saved under: short enough for the console's drives.
fn saved_path(cache: &Path, source: &Path, limit: [u32; 2]) -> PathBuf {
    let hash = source.to_string_lossy().bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
    let kind = if limit == WIDE_LIMIT { "w" } else { "" };
    cache.join(format!("{hash:016x}{kind}.fxt"))
}

/// A cover to be written ready for loading.
struct Saving {
    path: PathBuf,
    /// The picture it was made from, whose stamp it takes: its length, and its
    /// time where it has one yet.
    source: PathBuf,
    length: u32,
    time: Option<u64>,
    bytes: Vec<u8>,
}

impl Saving {
    /// `None` for a picture that is not saved.
    fn new(path: PathBuf, source: PathBuf, (length, time): (u32, Option<u64>), levels: &Levels) -> Option<Self> {
        let (Some(Pixels::Packed(full)), [Pixels::Packed(half), Pixels::Packed(quarter)]) = (&levels.full, &levels.smaller[..]) else {
            return None;
        };
        if levels.width < SAVED_FROM {
            return None;
        }
        let mut bytes = Vec::with_capacity(HEADER + block_bytes(levels.width, levels.height) * 3 / 2);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&[0; 12]);
        bytes.extend_from_slice(&(levels.width as u16).to_be_bytes());
        bytes.extend_from_slice(&(levels.height as u16).to_be_bytes());
        bytes.extend_from_slice(&((levels.banner * f32::from(u16::MAX)).round() as u16).to_be_bytes());
        for picture in [half, quarter, full] {
            bytes.extend(picture.words().iter().flat_map(|word| word.to_be_bytes()));
        }
        Some(Self { path, source, length, time, bytes })
    }

    /// Writes it, if the picture it was made from is still the one there.
    fn write(mut self) {
        let Some((length, time)) = stamp(&self.source) else { return };
        if length != self.length || self.time.is_some_and(|read| read != time) {
            return;
        }
        self.bytes[4..8].copy_from_slice(&length.to_be_bytes());
        self.bytes[8..16].copy_from_slice(&time.to_be_bytes());
        let started = Instant::now();
        // A cover that cannot be saved is prepared again next time.
        if let Some(folder) = self.path.parent() {
            let _ = fs::create_dir_all(folder);
        }
        let _ = fs::write(&self.path, &self.bytes);
        drive::note(format!("picture saved: {} KB in {} ms", self.bytes.len() / 1024, started.elapsed().as_millis()));
    }

    /// Has it written in its turn, if there is room for it to wait.
    fn queue(self) {
        drive::spare(self.bytes.len(), move || self.write());
    }
}

/// The size and banner of the cover saved at `path`, and the file to read on,
/// if it was made from a file with this stamp and is all there.
fn open_saved(path: &Path, (length, time): (u32, u64), limit: [u32; 2]) -> Option<(fs::File, u32, u32, f32)> {
    let mut file = fs::File::open(path).ok()?;
    let mut header = [0; HEADER];
    file.read_exact(&mut header).ok()?;
    let side = |at: usize| u32::from(u16::from_be_bytes([header[at], header[at + 1]]));
    let (width, height) = (side(16), side(18));
    let banner = side(20) as f32 / f32::from(u16::MAX);
    let bytes = |(width, height)| block_bytes(width, height);
    let whole = HEADER + bytes((width, height)) + bytes(copy_size(width, height, 2)) + bytes(copy_size(width, height, 4));
    let made_from = header[..4] == *MAGIC && header[4..8] == length.to_be_bytes() && header[8..16] == time.to_be_bytes();
    (made_from && width <= limit[0] + SIDE && height <= limit[1] + SIDE && file.metadata().ok()?.len() == whole as u64).then_some((file, width, height, banner))
}

fn read_saved(path: &Path, stamp: (u32, u64), want_full: bool, limit: [u32; 2]) -> Option<Levels> {
    let (mut file, width, height, banner) = open_saved(path, stamp, limit)?;
    let mut read = |(width, height): (u32, u32)| {
        let mut bytes = vec![0; block_bytes(width, height)];
        file.read_exact(&mut bytes).ok()?;
        let words = bytes.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
        Dxt1::new(NonZeroU32::new(width)?, NonZeroU32::new(height)?, words).map(Pixels::Packed)
    };
    let half = read(copy_size(width, height, 2))?;
    let quarter = read(copy_size(width, height, 4))?;
    let full = if want_full { Some(read((width, height))?) } else { None };
    Some(Levels { width, height, banner, full, look: look(&half, width / 2, height / 2), tint: tint(&quarter), smaller: vec![half, quarter] })
}

/// Where a picture comes from.
enum Source {
    File(PathBuf),
    Bytes(Vec<u8>),
}

enum Job {
    /// A picture to be shown, with its whole size or only the smaller copies.
    Load { key: String, source: Option<Source>, full: bool, limit: [u32; 2] },
    /// A cover to have saved by the time it is shown.
    Prepare(PathBuf, [u32; 2]),
}

enum Done {
    /// The key, the file it was loaded from if from one, and the picture.
    Loaded(String, Option<PathBuf>, Option<Levels>),
    /// Whether it had to be prepared.
    Prepared(bool),
    /// A line about how long something took.
    Noted(String),
}

/// What came of a job, and what is left to do about it.
struct Outcome {
    done: Done,
    saving: Option<Saving>,
    note: Option<String>,
}

fn decode(bytes: &[u8], limit: [u32; 2]) -> Option<Levels> {
    xbox360_image::decode(bytes).ok().map(|image| levels(shrink(image, limit)))
}

/// Reads and decodes the file at `path`, which may still be on its way to the
/// drive, with a line on how long each part took and the stamp to save it by.
fn decode_file(path: &Path, limit: [u32; 2]) -> Option<(Levels, (u32, Option<u64>), String)> {
    let started = Instant::now();
    // From memory there is no time yet: it is taken when the copy is written.
    let (bytes, stamp) = match drive::kept(path).or_else(|| drive::waiting(path)) {
        Some(bytes) => {
            let length = u32::try_from(bytes.len()).ok()?;
            (bytes, (length, None))
        }
        None => {
            let (length, time) = stamp(path)?;
            (std::sync::Arc::new(fs::read(path).ok()?), (length, Some(time)))
        }
    };
    let read = Instant::now();
    let image = xbox360_image::decode(&bytes).ok()?;
    let decoded = Instant::now();
    let image = shrink(image, limit);
    let shrunk = Instant::now();
    let levels = levels(image);
    let ms = |from: Instant, to: Instant| (to - from).as_millis();
    let note = format!(
        "picture {}: {} KB read in {} ms, decoded {} ms, shrunk {} ms, converted {} ms",
        path.file_name().unwrap_or_default().to_string_lossy(),
        bytes.len() / 1024,
        ms(started, read),
        ms(read, decoded),
        ms(decoded, shrunk),
        ms(shrunk, Instant::now()),
    );
    Some((levels, stamp, note))
}

/// The picture, and the copy of it to save and the line about it where it
/// had to be decoded from a file.
fn load(source: Source, cache: Option<&Path>, want_full: bool, limit: [u32; 2]) -> (Option<Levels>, Option<Saving>, Option<String>) {
    let (mut levels, saving, note) = match source {
        Source::File(path) => {
            // What was just fetched is in memory: the drive is not so much
            // as asked about it, and no copy of it is saved yet.
            let saved = cache.filter(|_| drive::kept(&path).is_none()).map(|cache| saved_path(cache, &path, limit));
            // Nothing saved can have been made from a file not written yet.
            let written = saved.as_ref().filter(|_| drive::waiting(&path).is_none()).and_then(|_| stamp(&path));
            if let Some(levels) = written.and_then(|stamp| saved.as_deref().and_then(|saved| read_saved(saved, stamp, want_full, limit))) {
                return (Some(levels), None, None);
            }
            let Some((levels, stamp, note)) = decode_file(&path, limit) else {
                return (None, None, None);
            };
            let saving = saved.and_then(|saved| Saving::new(saved, path, stamp, &levels));
            (levels, saving, Some(note))
        }
        Source::Bytes(bytes) => match decode(&bytes, limit) {
            Some(levels) => (levels, None, None),
            None => return (None, None, None),
        },
    };
    // A picture that fills the screen is never drawn small.
    if limit == WIDE_LIMIT && levels.full.is_some() {
        levels.smaller.clear();
    }
    // Without copies to show instead, the whole is what there is.
    if !want_full && !levels.smaller.is_empty() {
        levels.full = None;
    }
    (Some(levels), saving, note)
}

/// Saves the cover at `path` ready for loading, if it is one to be saved and
/// has not been.
fn prepare(path: &Path, cache: &Path, limit: [u32; 2]) -> Option<(Saving, String)> {
    let saved = saved_path(cache, path, limit);
    if drive::waiting(path).is_none() && open_saved(&saved, stamp(path)?, limit).is_some() {
        return None;
    }
    let (levels, stamp, note) = decode_file(path, limit)?;
    Some((Saving::new(saved, path.to_path_buf(), stamp, &levels)?, note))
}

/// Reads and decodes pictures away from the drawing loop.
struct Loader {
    jobs: Sender<Job>,
    done: Receiver<Done>,
    /// Jobs sent and not answered.
    pictures: usize,
    preparing: bool,
}

impl Loader {
    fn start(worker: Option<fn()>, cache: Option<PathBuf>) -> Option<Self> {
        let (jobs, wanted) = mpsc::channel::<Job>();
        let (answer, done) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                if let Some(worker) = worker {
                    worker();
                }
                for job in wanted {
                    let Outcome { done, saving, note } = run(job, cache.as_deref());
                    if answer.send(done).is_err() {
                        break;
                    }
                    if let Some(note) = note {
                        let _ = answer.send(Done::Noted(note));
                    }
                    // The picture does not wait for its copy to be written.
                    if let Some(saving) = saving {
                        saving.queue();
                    }
                }
            })
            .ok()?;
        Some(Self { jobs, done, pictures: 0, preparing: false })
    }
}

fn run(job: Job, cache: Option<&Path>) -> Outcome {
    match job {
        Job::Load { key, source, full, limit } => {
            let from = match &source {
                Some(Source::File(path)) => Some(path.clone()),
                _ => None,
            };
            let (levels, saving, note) = source.map_or((None, None, None), |source| load(source, cache, full, limit));
            Outcome { done: Done::Loaded(key, from, levels), saving, note }
        }
        Job::Prepare(path, limit) => {
            let (saving, note) = cache.and_then(|cache| prepare(&path, cache, limit)).unzip();
            Outcome { done: Done::Prepared(saving.is_some()), saving, note }
        }
    }
}

impl Art {
    pub fn new(workers: [fn(); LOADERS], cache: PathBuf) -> Self {
        let details = Details::new(cache.with_file_name("Details"));
        Self { workers: workers.map(Some), cache: Some(cache), details, ..Self::default() }
    }

    /// Asks ahead for the small copies of the first games' pictures, so that
    /// they are there when a list of them is opened, and has every cover saved
    /// ready for later. Those on screen still come first.
    pub fn prefetch(&mut self, games: &[Game]) {
        let pictured = games.iter().enumerate().filter(|(_, game)| game.cover.is_some() || game.thumbnail.is_some());
        let mut jobs = Vec::new();
        for (index, game) in pictured.take(PREFETCHED) {
            let key = game.key();
            if !self.entries.contains_key(&key) {
                self.entries.insert(key.clone(), Entry::Wanted { full: false });
                jobs.push((key, index));
            }
        }
        // The queue is taken from its end.
        self.queue.extend(jobs.into_iter().rev());
        if self.cache.is_some() {
            self.prepare = games.iter().skip(PREFETCHED).filter_map(|game| Some((game.key(), game.cover.clone()?))).rev().collect();
        }
    }

    /// Has the new cover of a game saved ready for loading, rather than leave
    /// that to when it is first shown.
    pub fn prepare_cover(&mut self, key: String, path: PathBuf) {
        if self.cache.is_some() {
            self.prepare.push((key, path));
        }
    }

    /// The same for a picture that is no game's cover.
    pub fn prepare_file(&mut self, path: PathBuf) {
        self.prepare_cover(format!("{FILE_KEY}{}", path.to_string_lossy()), path);
    }

    /// The same for one to be shown with [`wide`](Self::wide).
    pub fn prepare_wide(&mut self, path: PathBuf) {
        self.prepare_cover(format!("{WIDE_KEY}{}", path.to_string_lossy()), path);
    }

    fn note(&mut self, line: String) {
        if self.noted < NOTES {
            self.noted += 1;
            self.notes.push(line);
        }
    }

    /// The lines there are to log about how long pictures took.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    pub fn loaded(&self) -> usize {
        self.loaded
    }

    /// How many covers were saved and how long that took, once, when there
    /// are no more to do.
    pub fn take_prepared(&mut self) -> Option<(usize, u128)> {
        if !self.prepare.is_empty() || self.loaders.iter().any(|loader| loader.preparing) {
            return None;
        }
        let since = self.preparing.take()?;
        let count = std::mem::take(&mut self.prepared);
        (count > 0).then(|| (count, since.elapsed().as_millis()))
    }

    /// Wanted on screen: to the end of the queue, to be next.
    fn hurry(&mut self, key: &str) {
        if let Some(at) = self.queue.iter().position(|(queued, _)| queued == key) {
            let job = self.queue.remove(at);
            self.queue.push(job);
        }
    }

    /// The picture of `game` if it is loaded, and asks for it otherwise.
    /// `width` and `height` are the pixels of screen the whole picture covers.
    pub fn get(&mut self, index: usize, game: &Game, width: f32, height: f32) -> Option<Picture> {
        if game.cover.is_none() && game.thumbnail.is_none() {
            return None;
        }
        // Past this the half-size copy would look soft.
        let large = width > MAX_WIDTH as f32 / SOFTEST || height > MAX_HEIGHT as f32 / SOFTEST;
        self.wanted(game.key(), index, large)
    }

    /// The picture in a file that is no game's cover.
    pub fn file(&mut self, path: &Path) -> Option<Picture> {
        self.wanted(format!("{FILE_KEY}{}", path.to_string_lossy()), usize::MAX, true)
    }

    /// The same, kept large enough to fill the screen.
    pub fn wide(&mut self, path: &Path) -> Option<Picture> {
        self.wanted(format!("{WIDE_KEY}{}", path.to_string_lossy()), usize::MAX, true)
    }

    /// Whether there is no more to wait for before drawing what
    /// [`wide`](Self::wide) gives: the picture is here, or never will be.
    pub fn wide_settled(&mut self, path: &Path) -> bool {
        self.wide(path).is_some() || matches!(self.entries.get(&format!("{WIDE_KEY}{}", path.to_string_lossy())), Some(Entry::Missing))
    }

    /// Keeps a picture that has no file, to be shown with [`held`](Self::held).
    pub fn hold(&mut self, name: &str, bytes: Vec<u8>) {
        self.held.insert(format!("{HELD_KEY}{name}"), bytes);
    }

    pub fn held(&mut self, name: &str) -> Option<Picture> {
        let key = format!("{HELD_KEY}{name}");
        if !self.held.contains_key(&key) {
            return None;
        }
        self.wanted(key, usize::MAX, true)
    }

    /// Lets go of all of those.
    pub fn release_held(&mut self, store: &mut dyn TextureStore) {
        if self.held.is_empty() {
            return;
        }
        for key in std::mem::take(&mut self.held).into_keys() {
            self.forget(&key, store);
        }
    }

    fn wanted(&mut self, key: String, index: usize, large: bool) -> Option<Picture> {
        match self.entries.get_mut(&key) {
            Some(Entry::Ready { picture, used, full, asked, .. }) => {
                *used = self.frame;
                let picture = *picture;
                if large && !*full {
                    if std::mem::replace(asked, true) {
                        self.hurry(&key);
                    } else {
                        self.queue.push((key, index));
                    }
                }
                Some(picture)
            }
            Some(Entry::Wanted { full }) => {
                *full |= large;
                self.hurry(&key);
                None
            }
            Some(Entry::Missing) => None,
            None => {
                self.entries.insert(key.clone(), Entry::Wanted { full: large });
                self.queue.push((key, index));
                None
            }
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Takes in the pictures that have been loaded and asks for more, the
    /// latest wanted first. True when something changed on screen.
    pub fn load_some(&mut self, games: &[Game], store: &mut dyn TextureStore) -> bool {
        if self.loaders.is_empty() {
            if self.queue.is_empty() && self.prepare.is_empty() {
                return false;
            }
            let (workers, cache) = (self.workers, self.cache.clone());
            self.loaders = workers.into_iter().filter_map(|worker| Loader::start(worker, cache.clone())).collect();
        }
        let mut changed = false;
        let mut answers = Vec::new();
        for loader in &mut self.loaders {
            while answers.len() < TAKEN_A_FRAME
                && let Ok(done) = loader.done.try_recv()
            {
                match done {
                    Done::Loaded(..) => loader.pictures -= 1,
                    Done::Prepared(_) => loader.preparing = false,
                    Done::Noted(_) => {}
                }
                answers.push(done);
            }
        }
        for done in answers {
            match done {
                Done::Loaded(key, from, levels) => changed |= self.arrived(key, from.as_deref(), levels, games, store),
                Done::Prepared(made) => self.prepared += usize::from(made),
                Done::Noted(note) => self.note(note),
            }
        }
        for at in 0..self.loaders.len() {
            while self.loaders[at].pictures < QUEUED
                && let Some((key, index)) = self.queue.pop()
            {
                let job = self.job(key, index, games);
                if self.loaders[at].jobs.send(job).is_ok() {
                    self.loaders[at].pictures += 1;
                }
            }
            if self.loaders[at].pictures == 0
                && !self.loaders[at].preparing
                && let Some((path, limit)) = self.next_to_prepare()
            {
                let loader = &mut self.loaders[at];
                self.preparing.get_or_insert_with(Instant::now);
                loader.preparing = loader.jobs.send(Job::Prepare(path, limit)).is_ok();
            }
        }
        // Without a thread it is loaded here and now.
        if self.loaders.is_empty()
            && let Some((key, index)) = self.queue.pop()
        {
            let job = self.job(key, index, games);
            let Outcome { done, saving, note } = run(job, self.cache.as_deref());
            if let Done::Loaded(key, from, levels) = done {
                changed |= self.arrived(key, from.as_deref(), levels, games, store);
            }
            if let Some(note) = note {
                self.note(note);
            }
            if let Some(saving) = saving {
                saving.queue();
            }
        }
        changed
    }

    /// The next cover to save, passing over those being loaded or here
    /// already, which loading saves.
    fn next_to_prepare(&mut self) -> Option<(PathBuf, [u32; 2])> {
        while let Some((key, path)) = self.prepare.pop() {
            if !self.entries.contains_key(&key) {
                return Some((path, if key.starts_with(WIDE_KEY) { WIDE_LIMIT } else { LIMIT }));
            }
        }
        None
    }

    fn job(&self, key: String, index: usize, games: &[Game]) -> Job {
        let wide = key.strip_prefix(WIDE_KEY);
        let limit = if wide.is_some() { WIDE_LIMIT } else { LIMIT };
        let source = match wide.or_else(|| key.strip_prefix(FILE_KEY)) {
            Some(path) => Some(Source::File(PathBuf::from(path))),
            None if key.starts_with(HELD_KEY) => self.held.get(&key).cloned().map(Source::Bytes),
            None => games.get(index).filter(|game| game.key() == key).and_then(|game| match &game.cover {
                Some(path) => Some(Source::File(path.clone())),
                None => game.thumbnail.clone().map(Source::Bytes),
            }),
        };
        // A picture already here is being asked for whole.
        let full = !matches!(self.entries.get(&key), Some(Entry::Wanted { full: false }));
        Job::Load { key, source, full, limit }
    }

    /// Takes in a game's picture unless the game has been given another since
    /// it was asked for. A load already under way when a cover is downloaded
    /// would otherwise take the cover's place.
    fn arrived(&mut self, key: String, from: Option<&Path>, levels: Option<Levels>, games: &[Game], store: &mut dyn TextureStore) -> bool {
        let special = [FILE_KEY, WIDE_KEY, HELD_KEY].iter().any(|start| key.starts_with(start));
        let at = if special { None } else { games.iter().position(|game| game.key() == key) };
        if let Some(at) = at
            && games[at].cover.as_deref() != from
        {
            // Make sure the right one is still on its way.
            if self.entries.contains_key(&key) && !self.queue.iter().any(|(queued, _)| *queued == key) {
                self.queue.push((key, at));
            }
            return false;
        }
        self.take(key, levels, store)
    }

    fn take(&mut self, key: String, levels: Option<Levels>, store: &mut dyn TextureStore) -> bool {
        // The picture this one takes the place of.
        let mut replaced = None;
        match self.entries.get(&key) {
            Some(Entry::Wanted { .. }) => {}
            Some(&Entry::Ready { picture, used, full, stale: true, .. }) => {
                // A new file that cannot be read leaves the old picture.
                if levels.is_none() {
                    self.entries.insert(key, Entry::Ready { picture, used, full, asked: false, stale: false });
                    return false;
                }
                replaced = Some(picture);
            }
            // The whole of a picture whose copies are here.
            Some(&Entry::Ready { mut picture, used, full: false, asked: true, .. }) => {
                let Some(texture) = levels.and_then(|levels| levels.full).and_then(|full| full.upload(store)) else {
                    return false;
                };
                picture.smaller[0] = Some(std::mem::replace(&mut picture.texture, texture));
                self.entries.insert(key, Entry::Ready { picture, used, full: true, asked: false, stale: false });
                return true;
            }
            // Forgotten while it was being loaded.
            _ => return false,
        }
        let Some(Levels { width, height, full, smaller, tint, banner, look }) = levels else {
            self.entries.insert(key, Entry::Missing);
            return false;
        };
        self.evict(store);
        if key.starts_with(WIDE_KEY) {
            self.evict_wide(store);
        }
        self.loaded += 1;
        let whole = full.is_some();
        let mut smaller = smaller.into_iter().map(|pixels| pixels.upload(store));
        let (half, quarter) = (smaller.next().flatten(), smaller.next().flatten());
        // The largest there is stands for the picture.
        let picture = match full {
            Some(full) => full.upload(store).map(|texture| (texture, [half, quarter])),
            None => half.map(|texture| (texture, [None, quarter])),
        };
        let entry = match picture {
            Some((texture, smaller)) => Entry::Ready { picture: Picture { texture, width: width as f32, height: height as f32, smaller, tint, banner, look }, used: self.frame, full: whole, asked: false, stale: false },
            None => Entry::Missing,
        };
        self.entries.insert(key, entry);
        if let Some(old) = replaced {
            old.destroy(store);
        }
        true
    }

    /// Loads the cover of the game at `index` again, its file having changed,
    /// with the old picture shown until the new one is here. False when there
    /// is none to show meanwhile: [`forget`](Self::forget) it then.
    pub fn refresh(&mut self, index: usize, key: &str) -> bool {
        let Some(Entry::Ready { stale, asked, .. }) = self.entries.get_mut(key) else {
            return false;
        };
        (*stale, *asked) = (true, false);
        self.queue.retain(|(queued, _)| queued != key);
        self.queue.push((key.to_string(), index));
        true
    }

    /// Forgets what is known of the picture in the file at `path`, which has
    /// been written.
    pub fn forget_file(&mut self, path: &Path, store: &mut dyn TextureStore) {
        self.forget(&format!("{FILE_KEY}{}", path.to_string_lossy()), store);
    }

    /// Forgets the picture of one game, whose cover has changed.
    pub fn forget(&mut self, key: &str, store: &mut dyn TextureStore) {
        if let Some(Entry::Ready { picture, .. }) = self.entries.remove(key) {
            picture.destroy(store);
        }
        self.queue.retain(|(queued, _)| queued != key);
    }

    /// Has the picture of the game at `old` be that of the one at `new`, which
    /// is the same game under another key.
    pub fn rename(&mut self, old: &str, new: &str) {
        if !self.entries.contains_key(new)
            && let Some(entry @ Entry::Ready { .. }) = self.entries.remove(old)
        {
            self.entries.insert(new.to_string(), entry);
        }
    }

    /// The games have moved about: those whose pictures are still to be loaded
    /// are found again among them.
    pub fn renumber(&mut self, games: &[Game]) {
        let entries = &mut self.entries;
        self.queue.retain_mut(|(key, index)| {
            if *index == usize::MAX {
                return true;
            }
            match games.iter().position(|game| game.key() == *key) {
                Some(at) => {
                    *index = at;
                    true
                }
                None => {
                    if matches!(entries.get(key), Some(Entry::Wanted { .. })) {
                        entries.remove(key);
                    }
                    false
                }
            }
        });
    }

    /// Makes room for one more, by forgetting the picture longest unseen. One
    /// on screen is never forgotten, or it would be loaded over and over.
    fn evict(&mut self, store: &mut dyn TextureStore) {
        let ready = self.entries.values().filter(|e| matches!(e, Entry::Ready { .. })).count();
        if ready < CAPACITY {
            return;
        }
        let oldest = self
            .entries
            .iter()
            .filter_map(|(key, entry)| match entry {
                Entry::Ready { used, picture, .. } if *used < self.frame => Some((*used, key, *picture)),
                _ => None,
            })
            .min_by_key(|(used, ..)| *used)
            .map(|(_, key, picture)| (key.clone(), picture));
        if let Some((key, picture)) = oldest {
            picture.destroy(store);
            self.entries.remove(&key);
        }
    }

    /// The same among the pictures that fill the screen, which are large.
    fn evict_wide(&mut self, store: &mut dyn TextureStore) {
        let wide = || self.entries.iter().filter(|(key, _)| key.starts_with(WIDE_KEY));
        if wide().filter(|(_, entry)| matches!(entry, Entry::Ready { .. })).count() < WIDE_KEPT {
            return;
        }
        let oldest = wide()
            .filter_map(|(key, entry)| match entry {
                Entry::Ready { used, picture, .. } if *used < self.frame => Some((*used, key, *picture)),
                _ => None,
            })
            .min_by_key(|(used, ..)| *used)
            .map(|(_, key, picture)| (key.clone(), picture));
        if let Some((key, picture)) = oldest {
            picture.destroy(store);
            self.entries.remove(&key);
        }
    }

    pub fn is_loading(&self) -> bool {
        !self.queue.is_empty() || self.loaders.iter().any(|loader| loader.pictures > 0)
    }

    /// Forgets every picture, after a new scan.
    pub fn clear(&mut self, store: &mut dyn TextureStore) {
        for entry in self.entries.values() {
            if let Entry::Ready { picture, .. } = entry {
                picture.destroy(store);
            }
        }
        self.entries.clear();
        self.queue.clear();
        self.prepare.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture just fetched is shown without the drive being asked for it.
    #[test]
    fn a_picture_just_fetched_is_loaded_from_memory() {
        let folder = std::env::temp_dir().join(format!("flux-fetched-{}", std::process::id()));
        let path = folder.join("58550EA6.jpg");
        let png: &[u8] = &[137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 8, 8, 2, 0, 0, 0, 75, 109, 41, 220, 0, 0, 0, 17, 73, 68, 65, 84, 120, 218, 99, 80, 104, 56, 128, 21, 49, 12, 45, 9, 0, 58, 198, 88, 1, 255, 173, 207, 200, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130];
        drive::keep(path.clone(), png.to_vec());
        drive::settle();
        // Gone from the drive, it can only have come from memory.
        fs::remove_file(&path).unwrap();
        let (levels, saving, _) = load(Source::File(path), Some(&folder), true, LIMIT);
        assert_eq!(levels.map(|levels| (levels.width, levels.height)), Some((8, 8)));
        assert!(saving.is_none());
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn a_changed_cover_keeps_the_old_picture_until_the_new_one_is_here() {
        let made = |side: u32| {
            let size = NonZeroU32::new(side).unwrap();
            levels(Image::new(size, size, vec![Rgba8::new(9, 9, 9, 255); (side * side) as usize]).unwrap())
        };
        let mut store = xbox360_raster::SoftwareRenderer::new();
        let mut art = Art::default();
        art.entries.insert("game".into(), Entry::Wanted { full: true });
        art.take("game".into(), Some(made(64)), &mut store);
        let width = |art: &mut Art| art.wanted("game".into(), 0, true).map(|picture| picture.width);

        assert!(art.refresh(0, "game"));
        assert_eq!(width(&mut art), Some(64.0));
        // A new file that cannot be read changes nothing.
        assert!(!art.take("game".into(), None, &mut store));
        assert_eq!(width(&mut art), Some(64.0));

        assert!(art.refresh(0, "game"));
        assert!(art.take("game".into(), Some(made(32)), &mut store));
        assert_eq!(width(&mut art), Some(32.0));
        // Nothing to show meanwhile, so it is for the caller to forget.
        assert!(!art.refresh(0, "another"));
    }

    #[test]
    fn a_cover_is_not_lost_to_the_icon_that_was_loading_when_it_came() {
        use crate::library::Category;
        use crate::platform::LaunchKind;

        let made = |side: u32| {
            let size = NonZeroU32::new(side).unwrap();
            levels(Image::new(size, size, vec![Rgba8::new(9, 9, 9, 255); (side * side) as usize]).unwrap())
        };
        let cover = PathBuf::from("Covers/58550EA6.jpg");
        let game = Game { name: "Climb".into(), path: "climb".into(), kind: LaunchKind::Package, category: Category::Arcade, title_id: None, cover: Some(cover.clone()), thumbnail: Some(Vec::new()), volume: "Hard drive".into(), discs: Vec::new(), coming: None };
        let (games, key) = ([game.clone()], game.key());
        let mut store = xbox360_raster::SoftwareRenderer::new();
        let mut art = Art::default();
        art.entries.insert(key.clone(), Entry::Wanted { full: true });
        // The icon, asked for before the cover was here.
        assert!(!art.arrived(key.clone(), None, Some(made(64)), &games, &mut store));
        assert_eq!(art.queue, [(key.clone(), 0)]);
        assert!(art.arrived(key.clone(), Some(&cover), Some(made(32)), &games, &mut store));
        assert_eq!(art.wanted(key, 0, true).map(|picture| picture.width), Some(32.0));
    }

    #[test]
    fn a_cover_s_banner_ends_at_the_lowest_line_across_its_top() {
        let cover = |width: u32, height: u32, colour: &dyn Fn(u32, u32) -> u8| {
            let pixels = (0..width * height).map(|at| colour(at % width, at / width)).map(|v| Rgba8::new(v, v, v, 255)).collect();
            Image::new(NonZeroU32::new(width).unwrap(), NonZeroU32::new(height).unwrap(), pixels).unwrap()
        };
        // White, a green strip from 10% and the art from 12%.
        let banner = |_, y: u32| if y < 60 { 250 } else if y < 72 { 120 } else { 10 };
        for (width, height) in [(424, 600), (900, 600)] {
            let got = banner_of(&cover(width, height, &banner));
            assert!((0.12..0.13).contains(&got), "{width}x{height}: {got}");
        }
        // A line that stops half way across is part of the art, as is one
        // well down the cover.
        assert_eq!(banner_of(&cover(424, 600, &|x, y| if x < 200 && y < 72 { 250 } else { 10 })), 0.0);
        assert_eq!(banner_of(&cover(424, 600, &|_, y| if y < 150 { 250 } else { 10 })), 0.0);
        assert_eq!(banner_of(&cover(600, 600, &banner)), 0.0, "not shaped like a cover");
    }

    #[test]
    fn shrinking_averages_the_pixels_covered() {
        let pixels = (0..900u32 * 600).map(|at| Rgba8::new((at % 251) as u8, (at / 900 % 241) as u8, (at * 7 % 256) as u8, 255)).collect();
        let image = Image::new(NonZeroU32::new(900).unwrap(), NonZeroU32::new(600).unwrap(), pixels).unwrap();
        for (w, h) in [(720, 480), (450, 300), (224, 304), (7, 5)] {
            let got = resized(&image, w, h);
            let span = |at: u32, out: u32, from: u32| at * from / out..((at + 1) * from).div_ceil(out).min(from);
            for (at, pixel) in got.pixels().iter().enumerate() {
                let (x, y) = (at as u32 % w, at as u32 / w);
                let covered: Vec<&Rgba8> = span(y, h, 600).flat_map(|sy| span(x, w, 900).map(move |sx| (sy * 900 + sx) as usize)).map(|at| &image.pixels()[at]).collect();
                let mean = |channel: fn(&Rgba8) -> u8| (covered.iter().map(|&p| u32::from(channel(p))).sum::<u32>() / covered.len() as u32) as u8;
                assert_eq!([pixel.red(), pixel.green(), pixel.blue()], [mean(|p| p.red()), mean(|p| p.green()), mean(|p| p.blue())], "{w}x{h} at {x},{y}");
            }
        }
    }

    #[test]
    fn a_saved_cover_is_read_back_whole_or_small_until_its_file_changes() {
        let folder = std::env::temp_dir().join(format!("flux-art-{}", std::process::id()));
        let pixels = vec![Rgba8::new(200, 100, 50, 255); 900 * 600];
        let image = Image::new(NonZeroU32::new(900).unwrap(), NonZeroU32::new(600).unwrap(), pixels).unwrap();
        let made = levels(shrink(image, LIMIT));
        // As near as the compression keeps it.
        assert!(made.tint.iter().zip([200u8, 100, 50]).all(|(&got, was)| got.abs_diff(was) <= 8), "{:?}", made.tint);
        assert_eq!((made.width, made.height), (900, 600), "a whole wrap is kept as it is");
        let saved = saved_path(&folder, Path::new("Covers/A game.jpg"), LIMIT);
        // The stamp comes from the file it was made from.
        fs::create_dir_all(&folder).unwrap();
        let source = folder.join("source");
        fs::write(&source, [0; 1000]).unwrap();
        let time = stamp(&source).unwrap().1;
        Saving::new(saved.clone(), source.clone(), (999, None), &made).unwrap().write();
        assert!(!saved.exists(), "made from another file");
        Saving::new(saved.clone(), source, (1000, None), &made).unwrap().write();
        let size = |pixels: &Pixels| match pixels {
            Pixels::Packed(picture) => (picture.width().get(), picture.height().get()),
            Pixels::Plain(_) => (0, 0),
        };
        let small = read_saved(&saved, (1000, time), false, LIMIT).unwrap();
        assert!(small.full.is_none());
        assert_eq!(small.smaller.iter().map(size).collect::<Vec<_>>(), [(452, 300), (228, 152)]);
        assert_eq!(read_saved(&saved, (1000, time), true, LIMIT).unwrap().full.as_ref().map(size), Some((900, 600)));
        // The banner found is kept with it.
        let mut marked = levels(Image::new(NonZeroU32::new(900).unwrap(), NonZeroU32::new(600).unwrap(), vec![Rgba8::new(9, 9, 9, 255); 900 * 600]).unwrap());
        marked.banner = 0.125;
        Saving::new(saved.clone(), folder.join("source"), (1000, None), &marked).unwrap().write();
        assert!((read_saved(&saved, (1000, time), false, LIMIT).unwrap().banner - 0.125).abs() < 0.001);
        assert!(read_saved(&saved, (1001, time), true, LIMIT).is_none());
        let _ = fs::remove_dir_all(folder);
    }
}
