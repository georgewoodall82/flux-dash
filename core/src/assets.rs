//! The fonts and icons baked by `tools/gen_assets.py`.

use std::num::NonZeroU32;

use xbox360_draw::draw::{Rgba8, TextureId};
use xbox360_draw::image::Image;
use xbox360_draw::texture::TextureStore;

use crate::case_art::CaseArt;

static FONTS: &[u8] = include_bytes!("../assets/fonts.bin");
static ICONS: &[u8] = include_bytes!("../assets/icons.bin");

/// A font weight and the size it is drawn at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// Light, 30 px.
    Light,
    /// Light, 56 px.
    Display,
    /// Regular, 17 px.
    Small,
    /// Regular, 22 px.
    Body,
    /// Semibold, 17 px.
    Label,
    /// Semibold, 26 px.
    Heading,
    /// Semibold, 44 px.
    Title,
    /// Bold, 60 px.
    Hero,
}

/// Index into the baked faces, in `gen_assets.py` order.
fn face_index(face: Face) -> usize {
    match face {
        Face::Light => 0,
        Face::Display => 1,
        Face::Small => 2,
        Face::Body => 3,
        Face::Label => 4,
        Face::Heading => 5,
        Face::Title => 6,
        Face::Hero => 7,
    }
}

/// The icons, in `gen_assets.py` order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Disc,
    Gamepad,
    Arcade,
    Classic,
    Homebrew,
    Emulator,
    Folder,
    File,
    Gear,
    Info,
    Power,
    Home,
    Star,
    Palette,
    Monitor,
    Thermometer,
    Hdd,
    Usb,
    Person,
    Eject,
    Refresh,
    Network,
    Clock,
    Play,
    Grid,
    Trash,
    Glow,
    Bokeh,
    Rings,
    TrayDisc,
    Ring,
    Target,
    Dot,
    Silhouette,
    OrbMark,
    /// A bolt, for trainers' cheats.
    Cheat,
}

#[derive(Clone, Copy, Default)]
pub struct Glyph {
    code: u32,
    pub x: u16,
    pub y: u16,
    pub w: u8,
    pub h: u8,
    pub xoff: i8,
    pub yoff: i8,
    pub advance: f32,
}

pub struct Font {
    pub ascent: i16,
    pub line_height: i16,
    size: u8,
    glyphs: Vec<Glyph>,
}

impl Font {
    /// The glyph of `ch`, or of `?` for a character that was not baked.
    pub fn glyph(&self, ch: char) -> Glyph {
        let find = |code: u32| self.glyphs.binary_search_by_key(&code, |g| g.code).ok();
        find(ch as u32).or_else(|| find(u32::from(b'?'))).map_or_else(Glyph::default, |i| self.glyphs[i])
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> &'a [u8] {
        let (head, tail) = self.0.split_at(count);
        self.0 = tail;
        head
    }

    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }

    fn u16(&mut self) -> u16 {
        u16::from_le_bytes([self.u8(), self.u8()])
    }

    fn u32(&mut self) -> u32 {
        u32::from(self.u16()) | u32::from(self.u16()) << 16
    }
}

/// White texels of the given coverage, premultiplied.
fn coverage_texture(store: &mut dyn TextureStore, width: u16, height: u16, coverage: &[u8]) -> TextureId {
    let pixels = coverage.iter().map(|&a| Rgba8::new(a, a, a, a)).collect();
    let size = |v: u16| NonZeroU32::new(u32::from(v)).expect("baked atlas is not empty");
    let image = Image::new(size(width), size(height), pixels).expect("baked atlas layout");
    store.create_texture(image).expect("memory for the asset atlases")
}

pub struct Assets {
    fonts: Vec<Font>,
    font_atlas: (u16, u16),
    font_coverage: &'static [u8],
    icon_coverage: &'static [u8],
    icon_atlas: (u16, u16),
    icon_cell: u16,
    pub font_texture: TextureId,
    pub icon_texture: TextureId,
    pub cases: CaseArt,
}

impl Assets {
    pub fn new(store: &mut dyn TextureStore) -> Self {
        let mut reader = Reader(FONTS);
        assert_eq!(reader.take(4), b"FNT1", "fonts.bin was not made by gen_assets.py");
        let font_atlas = (reader.u16(), reader.u16());
        let fonts = (0..reader.u16())
            .map(|_| {
                let _weight = reader.u8();
                let size = reader.u8();
                let ascent = reader.u16() as i16;
                let line_height = reader.u16() as i16;
                let glyphs = reader.u16();
                let mut glyphs: Vec<Glyph> = (0..glyphs)
                    .map(|_| Glyph {
                        code: reader.u32(),
                        x: reader.u16(),
                        y: reader.u16(),
                        w: reader.u8(),
                        h: reader.u8(),
                        xoff: reader.u8() as i8,
                        yoff: reader.u8() as i8,
                        advance: f32::from(reader.u16()) / 64.0,
                    })
                    .collect();
                glyphs.sort_by_key(|g| g.code);
                Font { ascent, line_height, size, glyphs }
            })
            .collect();
        let font_coverage = reader.0;
        let font_texture = coverage_texture(store, font_atlas.0, font_atlas.1, font_coverage);

        let mut reader = Reader(ICONS);
        assert_eq!(reader.take(4), b"ICN1", "icons.bin was not made by gen_assets.py");
        let icon_atlas = (reader.u16(), reader.u16());
        let icon_cell = reader.u16();
        let _count = reader.u16();
        let icon_coverage = reader.0;
        let icon_texture = coverage_texture(store, icon_atlas.0, icon_atlas.1, icon_coverage);

        let cases = CaseArt::new(store);

        Self { fonts, font_atlas, font_coverage, icon_coverage, icon_atlas, icon_cell, font_texture, icon_texture, cases }
    }

    pub fn face(&self, face: Face) -> &Font {
        &self.fonts[face_index(face)]
    }

    /// Faces are drawn at their baked size.
    pub fn scale(&self, _face: Face) -> f32 {
        1.0
    }

    pub fn line_height(&self, face: Face) -> f32 {
        f32::from(self.face(face).line_height)
    }

    pub fn size(&self, face: Face) -> f32 {
        f32::from(self.face(face).size)
    }

    pub fn measure(&self, face: Face, text: &str) -> f32 {
        let font = self.face(face);
        text.chars().map(|ch| font.glyph(ch).advance).sum::<f32>() * self.scale(face)
    }

    pub fn font_atlas_size(&self) -> (f32, f32) {
        (f32::from(self.font_atlas.0), f32::from(self.font_atlas.1))
    }

    fn icon_origin(&self, icon: Icon) -> (u16, u16) {
        let columns = self.icon_atlas.0 / self.icon_cell;
        let index = icon as u16;
        ((index % columns) * self.icon_cell, (index / columns) * self.icon_cell)
    }

    pub fn icon_uv(&self, icon: Icon) -> [f32; 4] {
        let (x, y) = self.icon_origin(icon);
        let (w, h) = (f32::from(self.icon_atlas.0), f32::from(self.icon_atlas.1));
        let cell = f32::from(self.icon_cell);
        [f32::from(x) / w, f32::from(y) / h, (f32::from(x) + cell) / w, (f32::from(y) + cell) / h]
    }

    /// Coverage of a glyph, for composing pictures on the CPU.
    pub fn glyph_coverage(&self, glyph: Glyph, x: u8, y: u8) -> u8 {
        let index = (usize::from(glyph.y) + usize::from(y)) * usize::from(self.font_atlas.0) + usize::from(glyph.x) + usize::from(x);
        self.font_coverage[index]
    }

    /// Coverage of `icon` at (`u`, `v`) in 0..1, for composing pictures on
    /// the CPU.
    pub fn icon_coverage(&self, icon: Icon, u: f32, v: f32) -> u8 {
        let (x, y) = self.icon_origin(icon);
        let cell = f32::from(self.icon_cell);
        let at = |origin: u16, t: f32| usize::from(origin) + (t.clamp(0.0, 0.999) * cell) as usize;
        self.icon_coverage[at(y, v) * usize::from(self.icon_atlas.0) + at(x, u)]
    }
}
