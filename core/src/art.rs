//! Cover pictures: decoded once, scaled down, compressed and saved, and read
//! back from then on. Drawn small, a picture loads only its smaller copies.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Instant, UNIX_EPOCH};
use std::num::NonZeroU32;

use xbox360_draw::draw::{Rgba8, TextureId};
use xbox360_draw::dxt::Dxt1;
use xbox360_draw::image::{AlphaMode, Image};
use xbox360_draw::texture::TextureStore;

use crate::details::Details;
use crate::library::Game;

/// Covers kept at once: more than any list shows. Compressed, one takes a
/// quarter of a megabyte whole and a fraction of that in small copies.
const CAPACITY: usize = 192;
/// Covers asked for before any is on screen.
const PREFETCHED: usize = CAPACITY - 32;
/// Threads loading at once.
pub const LOADERS: usize = 2;
/// Pictures each has waiting, so that none waits for the next frame.
const QUEUED: usize = 3;
/// Pictures uploaded in one frame at most.
const TAKEN_A_FRAME: usize = 8;
/// The largest a kept cover is: a whole wrap this size has a front as tall as
/// the largest one drawn.
const MAX_WIDTH: u32 = 720;
const MAX_HEIGHT: u32 = 480;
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
}

impl Picture {
    /// A picture drawn from the one texture at any size.
    pub fn new(texture: TextureId, width: f32, height: f32) -> Self {
        Self { texture, width, height, smaller: [None; 2], tint: NO_TINT }
    }

    /// The texture to draw when the whole picture would cover `width` by
    /// `height` pixels of the screen: one near that size, since a much larger
    /// one comes out jagged.
    pub fn sized(&self, width: f32, height: f32) -> TextureId {
        // How many texels fall on a pixel, between across and down.
        let ratio = (self.width / width.max(1.0) * (self.height / height.max(1.0))).sqrt();
        let level = if ratio > 2.8 { 2 } else if ratio > 1.5 { 1 } else { 0 };
        self.smaller[..level].iter().rev().find_map(|&texture| texture).unwrap_or(self.texture)
    }

    fn destroy(self, store: &mut dyn TextureStore) {
        for texture in [Some(self.texture), self.smaller[0], self.smaller[1]].into_iter().flatten() {
            let _ = store.destroy_texture(texture);
        }
    }
}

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

/// Smaller pictures than this are never drawn small enough to need a copy.
const SMALLEST_LEVELLED: u32 = 200;
/// What the sides of a compressed picture are multiples of, so that those of
/// its quarter are still whole blocks.
const SIDE: u32 = 16;

/// Box filter to `w` by `h`.
fn resized(image: &Image, w: u32, h: u32) -> Image {
    let (width, height) = (image.width().get(), image.height().get());
    let source = image.pixels();
    // The source pixels that pixel `at` of `out` along a side of `from` covers.
    let span = |at: u32, out: u32, from: u32| at * from / out..((at + 1) * from).div_ceil(out).min(from);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            let mut count = 0;
            for sy in span(y, h, height) {
                for sx in span(x, w, width) {
                    let p = source[(sy * width + sx) as usize];
                    for (total, channel) in sum.iter_mut().zip([p.red(), p.green(), p.blue(), p.alpha()]) {
                        *total += u32::from(channel);
                    }
                    count += 1;
                }
            }
            let [r, g, b, a] = sum.map(|total| (total / count.max(1)) as u8);
            pixels.push(Rgba8::new(r, g, b, a));
        }
    }
    let size = |v| NonZeroU32::new(v).expect("at least one");
    let shrunk = match image.alpha_mode() {
        AlphaMode::Straight => Image::new_straight(size(w), size(h), pixels),
        AlphaMode::Premultiplied => Image::new(size(w), size(h), pixels),
    };
    shrunk.expect("layout of a shrunk image")
}

/// The picture with copies at half and a quarter of its size, compressed
/// where it can be.
fn levels(image: Image) -> Levels {
    let (width, height) = (image.width().get(), image.height().get());
    let mut smaller = Vec::new();
    if height >= SMALLEST_LEVELLED {
        let half = resized(&image, (width / 2).max(1), (height / 2).max(1));
        let quarter = resized(&half, (width / 4).max(1), (height / 4).max(1));
        if let (Some(full), Some(half), Some(quarter)) = (Dxt1::compress(&image), Dxt1::compress(&half), Dxt1::compress(&quarter)) {
            let (full, half, quarter) = (Pixels::Packed(full), Pixels::Packed(half), Pixels::Packed(quarter));
            return Levels { width, height, tint: tint(&quarter), full: Some(full), smaller: vec![half, quarter] };
        }
        smaller = vec![Pixels::Plain(half), Pixels::Plain(quarter)];
    }
    let full = Pixels::Plain(image);
    Levels { width, height, tint: tint(smaller.last().unwrap_or(&full)), full: Some(full), smaller }
}

// A saved cover is a header, then the blocks of the half, the quarter and the
// whole, so that the smaller copies are read without the rest.
const MAGIC: &[u8; 4] = b"FXT1";
const HEADER: usize = 20;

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

fn save(path: &Path, (length, time): (u32, u64), levels: &Levels) {
    let (Some(Pixels::Packed(full)), [Pixels::Packed(half), Pixels::Packed(quarter)]) = (&levels.full, &levels.smaller[..]) else {
        return;
    };
    let mut bytes = Vec::with_capacity(HEADER + block_bytes(levels.width, levels.height) * 3 / 2);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(&time.to_be_bytes());
    bytes.extend_from_slice(&(levels.width as u16).to_be_bytes());
    bytes.extend_from_slice(&(levels.height as u16).to_be_bytes());
    for picture in [half, quarter, full] {
        bytes.extend(picture.words().iter().flat_map(|word| word.to_be_bytes()));
    }
    // A cover that cannot be saved is prepared again next time.
    if let Some(folder) = path.parent() {
        let _ = fs::create_dir_all(folder);
    }
    let _ = fs::write(path, bytes);
}

/// The size of the cover saved at `path`, and the file to read on, if it was
/// made from a file with this stamp and is all there.
fn open_saved(path: &Path, (length, time): (u32, u64), limit: [u32; 2]) -> Option<(fs::File, u32, u32)> {
    let mut file = fs::File::open(path).ok()?;
    let mut header = [0; HEADER];
    file.read_exact(&mut header).ok()?;
    let side = |at: usize| u32::from(u16::from_be_bytes([header[at], header[at + 1]]));
    let (width, height) = (side(16), side(18));
    let whole = HEADER + block_bytes(width, height) + block_bytes(width / 2, height / 2) + block_bytes(width / 4, height / 4);
    let made_from = header[..4] == *MAGIC && header[4..8] == length.to_be_bytes() && header[8..16] == time.to_be_bytes();
    (made_from && width <= limit[0] + SIDE && height <= limit[1] + SIDE && file.metadata().ok()?.len() == whole as u64).then_some((file, width, height))
}

fn read_saved(path: &Path, stamp: (u32, u64), want_full: bool, limit: [u32; 2]) -> Option<Levels> {
    let (mut file, width, height) = open_saved(path, stamp, limit)?;
    let mut read = |width: u32, height: u32| {
        let mut bytes = vec![0; block_bytes(width, height)];
        file.read_exact(&mut bytes).ok()?;
        let words = bytes.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
        Dxt1::new(NonZeroU32::new(width)?, NonZeroU32::new(height)?, words).map(Pixels::Packed)
    };
    let half = read(width / 2, height / 2)?;
    let quarter = read(width / 4, height / 4)?;
    let full = if want_full { Some(read(width, height)?) } else { None };
    Some(Levels { width, height, full, tint: tint(&quarter), smaller: vec![half, quarter] })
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
    Loaded(String, Option<Levels>),
    /// Whether it had to be prepared.
    Prepared(bool),
}

fn decode(bytes: &[u8], limit: [u32; 2]) -> Option<Levels> {
    xbox360_image::decode(bytes).ok().map(|image| levels(shrink(image, limit)))
}

fn load(source: Source, cache: Option<&Path>, want_full: bool, limit: [u32; 2]) -> Option<Levels> {
    let mut levels = match source {
        Source::File(path) => {
            let stamp = stamp(&path)?;
            let saved = cache.map(|cache| saved_path(cache, &path, limit));
            if let Some(levels) = saved.as_deref().and_then(|saved| read_saved(saved, stamp, want_full, limit)) {
                return Some(levels);
            }
            let levels = decode(&fs::read(path).ok()?, limit)?;
            if let Some(saved) = saved {
                save(&saved, stamp, &levels);
            }
            levels
        }
        Source::Bytes(bytes) => decode(&bytes, limit)?,
    };
    // A picture that fills the screen is never drawn small.
    if limit == WIDE_LIMIT && levels.full.is_some() {
        levels.smaller.clear();
    }
    // Without copies to show instead, the whole is what there is.
    if !want_full && !levels.smaller.is_empty() {
        levels.full = None;
    }
    Some(levels)
}

/// Saves the cover at `path` ready for loading. True if it was not already.
fn prepare(path: &Path, cache: &Path, limit: [u32; 2]) -> bool {
    let Some(stamp) = stamp(path) else {
        return false;
    };
    let saved = saved_path(cache, path, limit);
    if open_saved(&saved, stamp, limit).is_some() {
        return false;
    }
    let Some(levels) = fs::read(path).ok().and_then(|bytes| decode(&bytes, limit)) else {
        return false;
    };
    save(&saved, stamp, &levels);
    true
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
                    if answer.send(run(job, cache.as_deref())).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { jobs, done, pictures: 0, preparing: false })
    }
}

fn run(job: Job, cache: Option<&Path>) -> Done {
    match job {
        Job::Load { key, source, full, limit } => Done::Loaded(key, source.and_then(|source| load(source, cache, full, limit))),
        Job::Prepare(path, limit) => Done::Prepared(cache.is_some_and(|cache| prepare(&path, cache, limit))),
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
        let large = width > MAX_WIDTH as f32 / 1.5 || height > MAX_HEIGHT as f32 / 1.5;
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
                }
                answers.push(done);
            }
        }
        for done in answers {
            match done {
                Done::Loaded(key, levels) => changed |= self.take(key, levels, store),
                Done::Prepared(made) => self.prepared += usize::from(made),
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
            && let Job::Load { key, source, full, limit } = self.job(key, index, games)
        {
            let levels = source.and_then(|source| load(source, self.cache.as_deref(), full, limit));
            changed |= self.take(key, levels, store);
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
        let Some(Levels { width, height, full, smaller, tint }) = levels else {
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
            Some((texture, smaller)) => Entry::Ready { picture: Picture { texture, width: width as f32, height: height as f32, smaller, tint }, used: self.frame, full: whole, asked: false, stale: false },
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

    /// Forgets the picture of one game, whose cover has changed.
    pub fn forget(&mut self, key: &str, store: &mut dyn TextureStore) {
        if let Some(Entry::Ready { picture, .. }) = self.entries.remove(key) {
            picture.destroy(store);
        }
        self.queue.retain(|(queued, _)| queued != key);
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
    fn a_saved_cover_is_read_back_whole_or_small_until_its_file_changes() {
        let folder = std::env::temp_dir().join(format!("flux-art-{}", std::process::id()));
        let pixels = vec![Rgba8::new(200, 100, 50, 255); 900 * 600];
        let image = Image::new(NonZeroU32::new(900).unwrap(), NonZeroU32::new(600).unwrap(), pixels).unwrap();
        let made = levels(shrink(image, LIMIT));
        // As near as the compression keeps it.
        assert!(made.tint.iter().zip([200u8, 100, 50]).all(|(&got, was)| got.abs_diff(was) <= 8), "{:?}", made.tint);
        assert_eq!((made.width, made.height), (720, 480));
        let saved = saved_path(&folder, Path::new("Covers/A game.jpg"), LIMIT);
        save(&saved, (1000, 5), &made);
        let size = |pixels: &Pixels| match pixels {
            Pixels::Packed(picture) => (picture.width().get(), picture.height().get()),
            Pixels::Plain(_) => (0, 0),
        };
        let small = read_saved(&saved, (1000, 5), false, LIMIT).unwrap();
        assert!(small.full.is_none());
        assert_eq!(small.smaller.iter().map(size).collect::<Vec<_>>(), [(360, 240), (180, 120)]);
        assert_eq!(read_saved(&saved, (1000, 5), true, LIMIT).unwrap().full.as_ref().map(size), Some((720, 480)));
        assert!(read_saved(&saved, (1001, 5), true, LIMIT).is_none());
        let _ = fs::remove_dir_all(folder);
    }
}
