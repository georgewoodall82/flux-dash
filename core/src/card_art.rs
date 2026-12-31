//! Pictures for the cards of the NXE theme, read from the `icons` folder
//! beside the dashboard. They are FreeStyle Dash 3's. A card without one draws
//! its own icon.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use xbox360_draw::texture::TextureStore;

use crate::art::Picture;

const NAMES: [&str; 18] = [
    "AvatarSilhouette", "About", "Dvd", "Emulators", "FSDPlugIn", "Favs", "FileManager", "Homebrew", "KaiBuddy", "Nand",
    "RecentlyPlayed", "Settings", "Skins", "System", "XBLA", "Xbox1", "Xbox360", "XlinkKai",
];
/// Larger files are not read: an icon is never this big.
const MAX_FILE: u64 = 1 << 20;

#[derive(Default)]
pub struct CardArt {
    pictures: HashMap<&'static str, Picture>,
}

impl CardArt {
    /// Reads whichever of the pictures `folder` has.
    pub fn load(folder: &Path, store: &mut dyn TextureStore) -> Self {
        let pictures = NAMES
            .iter()
            .filter_map(|&name| {
                let path = folder.join(format!("{name}.png"));
                (fs::metadata(&path).ok()?.len() <= MAX_FILE).then_some(())?;
                let image = xbox360_image::decode(&fs::read(path).ok()?).ok()?;
                let (width, height) = (image.width().get() as f32, image.height().get() as f32);
                let texture = store.create_texture(image).ok()?;
                Some((name, Picture::new(texture, width, height)))
            })
            .collect();
        Self { pictures }
    }

    /// Whether none of them was there to read.
    pub fn is_empty(&self) -> bool {
        self.pictures.is_empty()
    }

    pub fn get(&self, name: &str) -> Option<Picture> {
        self.pictures.get(name).copied()
    }

    /// Gives the textures back.
    pub fn release(&mut self, store: &mut dyn TextureStore) {
        for (_, picture) in self.pictures.drain() {
            let _ = store.destroy_texture(picture.texture);
        }
    }
}
