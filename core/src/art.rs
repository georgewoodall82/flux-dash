//! Cover pictures: decoded when first shown, scaled down and kept in a small
//! set of textures.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::num::NonZeroU32;

use xbox360_draw::draw::{Rgba8, TextureId};
use xbox360_draw::image::{AlphaMode, Image};
use xbox360_draw::texture::TextureStore;

use crate::library::Game;

/// Covers kept at once; more than either theme shows.
const CAPACITY: usize = 28;
/// The largest a kept cover is: a whole wrap this size has a front as tall as
/// the largest one drawn.
const MAX_WIDTH: u32 = 720;
const MAX_HEIGHT: u32 = 480;
/// Larger files are not read: a cover is never this big.
const MAX_FILE: u64 = 4 << 20;

#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub texture: TextureId,
    pub width: f32,
    pub height: f32,
    /// The texture at half and a quarter of the size.
    smaller: [Option<TextureId>; 2],
}

impl Picture {
    /// A picture drawn from the one texture at any size.
    pub fn new(texture: TextureId, width: f32, height: f32) -> Self {
        Self { texture, width, height, smaller: [None; 2] }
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

/// A picture and its smaller copies, as they are made off the drawing loop.
struct Levels {
    image: Image,
    smaller: Vec<Image>,
}

enum Entry {
    Wanted,
    Ready { picture: Picture, used: u64 },
    /// No picture, or one that cannot be decoded.
    Missing,
}

#[derive(Default)]
pub struct Art {
    entries: HashMap<String, Entry>,
    /// Keys to load, oldest first.
    queue: Vec<(String, usize)>,
    loader: Option<Loader>,
    /// What the loader's thread runs first.
    worker: Option<fn()>,
    /// Pictures taken in so far.
    loaded: usize,
    /// A picture the loader has not sent back yet.
    busy: bool,
    frame: u64,
}

/// Box filter down to fit `MAX_WIDTH` by `MAX_HEIGHT`.
fn shrink(image: Image) -> Image {
    let (width, height) = (image.width().get(), image.height().get());
    let scale = (MAX_WIDTH as f32 / width as f32).min(MAX_HEIGHT as f32 / height as f32);
    if scale >= 1.0 { image } else { scaled(&image, scale) }
}

/// Smaller pictures than this are never drawn small enough to need a copy.
const SMALLEST_LEVELLED: u32 = 200;

/// The picture with copies at half and a quarter of its size.
fn levels(image: Image) -> Levels {
    let mut smaller = Vec::new();
    if image.height().get() >= SMALLEST_LEVELLED {
        let half = scaled(&image, 0.5);
        let quarter = scaled(&half, 0.5);
        smaller = vec![half, quarter];
    }
    Levels { image, smaller }
}

/// Box filter to `scale`, less than 1, of the size.
fn scaled(image: &Image, scale: f32) -> Image {
    let (width, height) = (image.width().get(), image.height().get());
    let w = ((width as f32 * scale).round() as u32).max(1);
    let h = ((height as f32 * scale).round() as u32).max(1);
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

/// Where a picture comes from.
enum Source {
    File(PathBuf),
    Bytes(Vec<u8>),
}

fn load(source: Source) -> Option<Levels> {
    let bytes = match source {
        Source::File(path) => {
            if fs::metadata(&path).ok()?.len() > MAX_FILE {
                return None;
            }
            fs::read(path).ok()?
        }
        Source::Bytes(bytes) => bytes,
    };
    xbox360_image::decode(&bytes).ok().map(shrink).map(levels)
}

/// Reads and decodes pictures away from the drawing loop, one at a time.
struct Loader {
    jobs: Sender<(String, Source)>,
    pictures: Receiver<(String, Option<Levels>)>,
}

impl Loader {
    fn start(worker: Option<fn()>) -> Option<Self> {
        let (jobs, wanted) = mpsc::channel::<(String, Source)>();
        let (done, pictures) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                if let Some(worker) = worker {
                    worker();
                }
                for (key, source) in wanted {
                    if done.send((key, load(source))).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { jobs, pictures })
    }
}

impl Art {
    pub fn new(worker: fn()) -> Self {
        Self { worker: Some(worker), ..Self::default() }
    }

    /// Asks ahead for the pictures of the first games, so that they are there
    /// when a list of them is opened. Those on screen still come first.
    pub fn prefetch(&mut self, games: &[Game]) {
        let pictured = games.iter().enumerate().filter(|(_, game)| game.cover.is_some() || game.thumbnail.is_some());
        let mut jobs = Vec::new();
        for (index, game) in pictured.take(CAPACITY - 4) {
            let key = game.key();
            if !self.entries.contains_key(&key) {
                self.entries.insert(key.clone(), Entry::Wanted);
                jobs.push((key, index));
            }
        }
        // The queue is taken from its end.
        self.queue.extend(jobs.into_iter().rev());
    }

    pub fn loaded(&self) -> usize {
        self.loaded
    }

    /// The picture of `game` if it is loaded. Asks for it otherwise.
    pub fn get(&mut self, index: usize, game: &Game) -> Option<Picture> {
        if game.cover.is_none() && game.thumbnail.is_none() {
            return None;
        }
        let key = game.key();
        match self.entries.get_mut(&key) {
            Some(Entry::Ready { picture, used }) => {
                *used = self.frame;
                Some(*picture)
            }
            Some(Entry::Wanted) => {
                // Wanted on screen: to the end of the queue, to be next.
                if let Some(at) = self.queue.iter().position(|(queued, _)| *queued == key) {
                    let job = self.queue.remove(at);
                    self.queue.push(job);
                }
                None
            }
            Some(Entry::Missing) => None,
            None => {
                self.entries.insert(key.clone(), Entry::Wanted);
                self.queue.push((key, index));
                None
            }
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame += 1;
    }

    /// Takes in a picture that has been loaded and asks for the next, the
    /// latest wanted. True when something changed on screen.
    pub fn load_one(&mut self, games: &[Game], store: &mut dyn TextureStore) -> bool {
        let mut changed = false;
        if let Some((key, image)) = self.loader.as_ref().and_then(|loader| loader.pictures.try_recv().ok()) {
            self.busy = false;
            changed = self.take(key, image, store);
        }
        if !self.busy
            && let Some((key, index)) = self.queue.pop()
        {
            let source = games.get(index).filter(|game| game.key() == key).and_then(|game| match &game.cover {
                Some(path) => Some(Source::File(path.clone())),
                None => game.thumbnail.clone().map(Source::Bytes),
            });
            if self.loader.is_none() {
                self.loader = Loader::start(self.worker);
            }
            match (source, &self.loader) {
                (Some(source), Some(loader)) => self.busy = loader.jobs.send((key, source)).is_ok(),
                (source, _) => {
                    // Without a thread it is loaded here and now.
                    changed |= self.take(key, source.and_then(load), store);
                }
            }
        }
        changed
    }

    fn take(&mut self, key: String, image: Option<Levels>, store: &mut dyn TextureStore) -> bool {
        // Forgotten while it was being loaded.
        if !matches!(self.entries.get(&key), Some(Entry::Wanted)) {
            return false;
        }
        let Some(Levels { image, smaller }) = image else {
            self.entries.insert(key, Entry::Missing);
            return false;
        };
        self.evict(store);
        self.loaded += 1;
        let (width, height) = (image.width().get() as f32, image.height().get() as f32);
        let entry = match store.create_texture(image) {
            Ok(texture) => {
                let mut smaller = smaller.into_iter().map(|image| store.create_texture(image).ok());
                let smaller = [smaller.next().flatten(), smaller.next().flatten()];
                Entry::Ready { picture: Picture { texture, width, height, smaller }, used: self.frame }
            }
            Err(_) => Entry::Missing,
        };
        self.entries.insert(key, entry);
        true
    }

    /// Forgets the picture of one game, whose cover has changed.
    pub fn forget(&mut self, key: &str, store: &mut dyn TextureStore) {
        if let Some(Entry::Ready { picture, .. }) = self.entries.remove(key) {
            picture.destroy(store);
        }
        self.queue.retain(|(queued, _)| queued != key);
    }

    fn evict(&mut self, store: &mut dyn TextureStore) {
        let ready = self.entries.values().filter(|e| matches!(e, Entry::Ready { .. })).count();
        if ready < CAPACITY {
            return;
        }
        let oldest = self
            .entries
            .iter()
            .filter_map(|(key, entry)| match entry {
                Entry::Ready { used, picture } => Some((*used, key.clone(), *picture)),
                _ => None,
            })
            .min_by_key(|(used, ..)| *used);
        if let Some((_, key, picture)) = oldest {
            picture.destroy(store);
            self.entries.remove(&key);
        }
    }

    pub fn is_loading(&self) -> bool {
        self.busy || !self.queue.is_empty()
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
    }
}
