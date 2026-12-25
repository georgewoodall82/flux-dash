//! Cover pictures: decoded when first shown, scaled down and kept in a small
//! set of textures.

use std::collections::HashMap;
use std::fs;
use std::num::NonZeroU32;

use xbox360_draw::draw::{Rgba8, TextureId};
use xbox360_draw::image::{AlphaMode, Image};
use xbox360_draw::texture::TextureStore;

use crate::library::Game;

/// Covers kept at once; more than either theme shows.
const CAPACITY: usize = 40;
/// Longest side of a kept cover.
const MAX_SIDE: u32 = 384;
/// Larger files are not read: a cover is never this big.
const MAX_FILE: u64 = 4 << 20;

#[derive(Clone, Copy, Debug)]
pub struct Picture {
    pub texture: TextureId,
    pub width: f32,
    pub height: f32,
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
    frame: u64,
}

/// Box filter down to at most `MAX_SIDE`.
fn shrink(image: Image) -> Image {
    let (width, height) = (image.width().get(), image.height().get());
    let factor = width.max(height).div_ceil(MAX_SIDE);
    if factor <= 1 {
        return image;
    }
    let (w, h) = ((width / factor).max(1), (height / factor).max(1));
    let source = image.pixels();
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0u32; 4];
            let mut count = 0;
            for sy in y * factor..((y + 1) * factor).min(height) {
                for sx in x * factor..((x + 1) * factor).min(width) {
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

fn load(game: &Game) -> Option<Image> {
    let bytes = match &game.cover {
        Some(path) => {
            if fs::metadata(path).ok()?.len() > MAX_FILE {
                return None;
            }
            fs::read(path).ok()?
        }
        None => game.thumbnail.clone()?,
    };
    xbox360_image::decode(&bytes).ok().map(shrink)
}

impl Art {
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
            Some(Entry::Wanted | Entry::Missing) => None,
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

    /// Loads one wanted picture, the latest asked for. True when something
    /// changed on screen.
    pub fn load_one(&mut self, games: &[Game], store: &mut dyn TextureStore) -> bool {
        let Some((key, index)) = self.queue.pop() else {
            return false;
        };
        let image = games.get(index).filter(|g| g.key() == key).and_then(load);
        let Some(image) = image else {
            self.entries.insert(key, Entry::Missing);
            return false;
        };
        self.evict(store);
        let (width, height) = (image.width().get() as f32, image.height().get() as f32);
        let entry = match store.create_texture(image) {
            Ok(texture) => Entry::Ready { picture: Picture { texture, width, height }, used: self.frame },
            Err(_) => Entry::Missing,
        };
        self.entries.insert(key, entry);
        true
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
                Entry::Ready { used, picture } => Some((*used, key.clone(), picture.texture)),
                _ => None,
            })
            .min_by_key(|(used, ..)| *used);
        if let Some((_, key, texture)) = oldest {
            let _ = store.destroy_texture(texture);
            self.entries.remove(&key);
        }
    }

    pub fn is_loading(&self) -> bool {
        !self.queue.is_empty()
    }

    /// Forgets every picture, after a new scan.
    pub fn clear(&mut self, store: &mut dyn TextureStore) {
        for entry in self.entries.values() {
            if let Entry::Ready { picture, .. } = entry {
                let _ = store.destroy_texture(picture.texture);
            }
        }
        self.entries.clear();
        self.queue.clear();
    }
}
