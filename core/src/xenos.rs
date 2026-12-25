//! How the console's GPU lays textures out in memory: tiling, mip chains and
//! the packed tail that the smallest mips share.
//!
//! The avatar system composes textures but leaves their layout to the
//! program that loads it, so these have to match the rules of the SDK the
//! dashboard was built with.

/// The bit of a `D3DFORMAT` that says the texels are tiled.
pub const TILED: u32 = 0x100;

/// A level this small or smaller on either side goes into the packed tail.
const PACKED_SIDE: u32 = 16;

/// Bits per texel of each GPU texture format.
const BITS: [u8; 64] = [
    1, 1, 8, 16, 16, 16, 32, 32, 8, 8, 16, 16, 16, 32, 32, 16, 32, 32, 4, 8, 8, 64, 32, 32, 16, 32, 64, 16, 32, 64,
    16, 32, 64, 32, 64, 128, 32, 64, 128, 8, 16, 16, 32, 8, 8, 16, 16, 16, 32, 8, 32, 4, 8, 8, 32, 32, 32, 96, 4, 4,
    4, 4, 32, 32,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub bits: u32,
    pub block_w: u32,
    pub block_h: u32,
    pub tiled: bool,
}

impl Format {
    /// Reads a `D3DFORMAT`. `None` for formats too narrow to address by the
    /// byte.
    pub fn from_d3d(format: u32) -> Option<Self> {
        let gpu = format & 0x3F;
        let (block_w, block_h) = match gpu {
            18..=20 | 49 | 51..=53 | 58..=61 => (4, 4),
            11 | 12 | 40 => (2, 1),
            39 | 44 => (4, 1),
            _ => (1, 1),
        };
        let format = Self { bits: u32::from(BITS[gpu as usize]), block_w, block_h, tiled: format & TILED != 0 };
        (format.block_bytes() > 0).then_some(format)
    }

    pub fn block_bytes(self) -> u32 {
        self.bits * self.block_w * self.block_h / 8
    }
}

/// One level of a texture as it sits in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    /// Blocks that hold texels.
    pub blocks_w: u32,
    pub blocks_h: u32,
    /// Bytes from one row of blocks to the next.
    pub row_pitch: u32,
    /// Bytes the level takes, padding included.
    pub bytes: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Texture {
    pub format: Format,
    pub width: u32,
    pub height: u32,
}

/// Where a packed level is inside the tail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TailSlot {
    /// In blocks.
    pub x: u32,
    pub y: u32,
    /// What the SDK reports as the level's offset within the tail: where it
    /// would be if the tail were not tiled.
    pub linear: u32,
}

impl Texture {
    pub fn new(format: u32, width: u32, height: u32) -> Option<Self> {
        let sane = 1..=8192;
        (sane.contains(&width) && sane.contains(&height)).then_some(())?;
        Some(Self { format: Format::from_d3d(format)?, width, height })
    }

    /// Levels in a full mip chain.
    pub fn levels(&self) -> u32 {
        32 - self.width.max(self.height).leading_zeros()
    }

    /// The size a level shows.
    fn shown(&self, level: u32) -> (u32, u32) {
        let level = level.min(31);
        ((self.width >> level).max(1), (self.height >> level).max(1))
    }

    /// The size a level is stored at: mips are rounded up to powers of two.
    fn stored(&self, level: u32) -> (u32, u32) {
        if level == 0 {
            return (self.width, self.height);
        }
        let level = level.min(31);
        ((self.width.next_power_of_two() >> level).max(1), (self.height.next_power_of_two() >> level).max(1))
    }

    /// The first level that lives in the packed tail.
    pub fn first_packed(&self) -> Option<u32> {
        (0..self.levels()).find(|&level| {
            let (w, h) = (self.width.next_power_of_two() >> level, self.height.next_power_of_two() >> level);
            w.max(1).min(h.max(1)) <= PACKED_SIDE
        })
    }

    /// Lays out a level of `w` by `h` texels on its own.
    fn surface(&self, w: u32, h: u32) -> Level {
        let f = self.format;
        let (blocks_w, blocks_h) = (w.div_ceil(f.block_w), h.div_ceil(f.block_h));
        // Rows of a linear texture are whole multiples of 256 bytes too.
        let align = if f.tiled { 32 } else { (256 / f.block_bytes()).max(32) };
        let row_pitch = blocks_w.next_multiple_of(align) * f.block_bytes();
        let bytes = (row_pitch * blocks_h.next_multiple_of(32)).next_multiple_of(4096);
        Level { blocks_w, blocks_h, row_pitch, bytes }
    }

    /// The level as tiling and untiling walk it.
    pub fn level(&self, level: u32) -> Level {
        let (w, h) = self.stored(level);
        self.surface(w, h)
    }

    /// The level as the avatar system is told about it: the bytes of one row
    /// of blocks, the pitch and the number of rows.
    pub fn level_info(&self, level: u32) -> (u32, u32, u32) {
        let (w, h) = self.shown(level);
        let row_bytes = w.div_ceil(self.format.block_w) * self.format.block_bytes();
        (row_bytes, self.level(level).row_pitch, h.div_ceil(self.format.block_h))
    }

    /// The bytes a level needs at the destination of a tile or an untile.
    pub fn required_bytes(&self, level: u32) -> u32 {
        if level == 0 {
            self.level(0).bytes
        } else {
            let (_, pitch, rows) = self.level_info(level);
            pitch * rows
        }
    }

    /// Where `level` is in the tail that starts at `first`.
    pub fn tail_slot(&self, first: u32, level: u32) -> TailSlot {
        let index = level.saturating_sub(first);
        let (w, h) = (
            (self.width.next_power_of_two() >> first.min(31)).max(1),
            (self.height.next_power_of_two() >> first.min(31)).max(1),
        );
        let wide = w > h;
        let (x, y) = if index < 3 {
            let step = PACKED_SIDE >> index;
            if wide { (0, step) } else { (step, 0) }
        } else {
            let shift = (index - 2).min(31);
            if wide { (w >> shift, 0) } else { (0, h >> shift) }
        };
        let f = self.format;
        // The tail uses the pitch of its first level.
        let texel_row = self.surface(w, h).row_pitch / f.block_h;
        TailSlot { x: x / f.block_w, y: y / f.block_h, linear: f.block_w * f.bits * x / 8 + y * texel_row }
    }

    /// Where `level` (1 or more) starts, from the start of the mip chain.
    pub fn mip_offset(&self, level: u32) -> u32 {
        let level = level.max(1).min(31);
        let packed = self.first_packed();
        let whole = packed.map_or(level, |first| level.min(first));
        let before: u32 = (1..whole).map(|l| self.level(l).bytes).sum();
        match packed {
            Some(first) if level >= first => before + self.tail_slot(first, level).linear,
            _ => before,
        }
    }

    /// Bytes of the mips of a chain of `levels` (0 for a full chain), not
    /// counting level 0.
    pub fn mip_bytes(&self, levels: u32) -> u32 {
        let levels = if levels == 0 { self.levels() } else { levels.min(self.levels()) };
        match self.first_packed() {
            // Everything shares the tail where level 0 is.
            Some(0) => 0,
            packed => {
                let end = packed.map_or(levels, |first| levels.min(first));
                let whole: u32 = (1..end).map(|l| self.level(l).bytes).sum();
                let tail = packed.filter(|&first| levels > first).map_or(0, |first| self.level(first).bytes);
                whole + tail
            }
        }
    }

    /// For a level as tiling sees it: its layout, where its blocks start,
    /// and how far back from the level's own address the tail begins.
    fn placement(&self, level: u32) -> (Level, u32, u32, u32) {
        let layout = self.level(level);
        match self.first_packed() {
            Some(first) if level >= first => {
                let slot = self.tail_slot(first, level);
                (layout, slot.x, slot.y, slot.linear)
            }
            _ => (layout, 0, 0, 0),
        }
    }
}

/// The index of the block at `x`, `y` of a tiled surface `width` blocks wide.
pub fn tiled_index(x: u32, y: u32, width: u32, block_bytes: u32) -> u32 {
    let width = width.next_multiple_of(32);
    let log = (block_bytes >> 2) + ((block_bytes >> 1) >> (block_bytes >> 2));
    let outer = ((x >> 5) + (y >> 5) * (width >> 5)) << (log + 7);
    let inner = ((x & 7) + ((y & 6) << 2)) << log;
    let offset = outer + ((inner & !15) << 1) + (inner & 15) + ((y & 8) << (3 + log)) + ((y & 1) << 4);
    (((offset & !511) << 3) + ((offset & 448) << 2) + (offset & 63) + ((y & 16) << 7)
        + (((((y & 8) >> 2) + (x >> 3)) & 3) << 6))
        >> log
}

/// Writes linear rows of blocks into a tiled level.
///
/// # Safety
///
/// `source` holds the level's rows, `source_pitch` bytes apart, and
/// `destination` is the level's address inside a texture of this layout.
pub unsafe fn tile(texture: Texture, level: u32, source: *const u8, source_pitch: u32, destination: *mut u8) {
    let (layout, x0, y0, back) = texture.placement(level);
    let size = texture.format.block_bytes();
    // The tail begins before the level's own address.
    let destination = destination.wrapping_sub(back as usize);
    for y in 0..layout.blocks_h {
        for x in 0..layout.blocks_w {
            let from = (y * source_pitch + x * size) as usize;
            let to = (tiled_index(x + x0, y + y0, layout.blocks_w, size) * size) as usize;
            // SAFETY: both offsets are inside the level by the caller's
            // contract.
            unsafe { core::ptr::copy_nonoverlapping(source.add(from), destination.wrapping_add(to), size as usize) };
        }
    }
}

/// Reads a tiled level into linear rows of blocks.
///
/// # Safety
///
/// `source` is the level's address inside a texture of this layout and
/// `destination` holds the level's rows, `destination_pitch` bytes apart.
pub unsafe fn untile(texture: Texture, level: u32, source: *const u8, destination: *mut u8, destination_pitch: u32) {
    let (layout, x0, y0, back) = texture.placement(level);
    let size = texture.format.block_bytes();
    // The tail begins before the level's own address.
    let source = source.wrapping_sub(back as usize);
    for y in 0..layout.blocks_h {
        for x in 0..layout.blocks_w {
            let from = (tiled_index(x + x0, y + y0, layout.blocks_w, size) * size) as usize;
            let to = (y * destination_pitch + x * size) as usize;
            // SAFETY: both offsets are inside the level by the caller's
            // contract.
            unsafe { core::ptr::copy_nonoverlapping(source.wrapping_add(from), destination.add(to), size as usize) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DXT1: u32 = 18 | TILED;
    const DXT5: u32 = 20 | TILED;
    const ARGB: u32 = 6 | TILED;

    #[test]
    fn tiling_gives_every_block_its_own_place() {
        for size in [1u32, 2, 4, 8, 16] {
            for (w, h) in [(32, 32), (64, 32), (96, 64), (128, 96), (256, 256)] {
                // Narrow formats leave gaps, within the level's whole pages.
                let room = (w * h * size).next_multiple_of(4096) / size;
                let mut seen = vec![false; room as usize];
                for y in 0..h {
                    for x in 0..w {
                        let at = tiled_index(x, y, w, size) as usize;
                        assert!(at < seen.len() && !seen[at], "{size} bytes, {w}x{h} at {x},{y}");
                        seen[at] = true;
                    }
                }
            }
        }
    }

    #[test]
    fn a_dxt1_chain_has_the_known_sizes() {
        let t = Texture::new(DXT1, 256, 256).unwrap();
        assert_eq!(t.level(0), Level { blocks_w: 64, blocks_h: 64, row_pitch: 512, bytes: 32768 });
        assert_eq!(t.levels(), 9);
        assert_eq!(t.first_packed(), Some(4));
        // 128, 64 and 32 wide, then one tail slot.
        // Levels of 32 blocks or fewer still take 32 by 32.
        assert_eq!(t.mip_bytes(0), 4 * 8192);
        assert_eq!(t.mip_bytes(1), 0);
        assert_eq!(t.mip_offset(1), 0);
        assert_eq!(t.mip_offset(3), 2 * 8192);
    }

    #[test]
    fn small_levels_take_their_places_in_the_tail() {
        let t = Texture::new(ARGB, 16, 16).unwrap();
        let at: Vec<_> = (0..t.levels()).map(|l| t.tail_slot(0, l)).map(|s| (s.x, s.y)).collect();
        assert_eq!(at, [(16, 0), (8, 0), (4, 0), (0, 8), (0, 4)]);
    }

    #[test]
    fn every_level_survives_tiling_and_untiling() {
        for format in [DXT1, DXT5, ARGB] {
            for (w, h) in [(256, 256), (128, 64), (64, 128), (16, 16)] {
                let t = Texture::new(format, w, h).unwrap();
                let chain = t.level(0).bytes + t.mip_bytes(0);
                let mut memory = vec![0u8; chain as usize];
                let rows = |level: u32| {
                    let l = t.level(level);
                    let n = l.blocks_w * l.blocks_h * t.format.block_bytes();
                    (0..n).map(|i| (i * 31 + level * 7 + 1) as u8).collect::<Vec<u8>>()
                };
                let address = |level: u32| match (t.first_packed(), level) {
                    (Some(0), _) => t.tail_slot(0, level).linear,
                    (_, 0) => 0,
                    _ => t.level(0).bytes + t.mip_offset(level),
                };
                let pitch = |level: u32| t.level(level).blocks_w * t.format.block_bytes();
                // All levels first, so that one overwriting another shows.
                for level in 0..t.levels() {
                    let source = rows(level);
                    // SAFETY: the buffers have the sizes the layout gives.
                    unsafe { tile(t, level, source.as_ptr(), pitch(level), memory.as_mut_ptr().add(address(level) as usize)) };
                }
                for level in 0..t.levels() {
                    let mut back = vec![0u8; rows(level).len()];
                    // SAFETY: as above.
                    unsafe { untile(t, level, memory.as_ptr().add(address(level) as usize), back.as_mut_ptr(), pitch(level)) };
                    assert_eq!(back, rows(level), "format {format:#x}, {w}x{h}, level {level}");
                }
            }
        }
    }
}
