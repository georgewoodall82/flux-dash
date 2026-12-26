//! Pictures of the plastic at the top of a case standing on a shelf, worked out
//! when the dashboard starts: its rounded shape is in the shading, and its
//! edges are soft, which flat pieces of one colour cannot do. Each comes in a
//! few sizes, so that one is near the size it is drawn at.

use std::num::NonZeroU32;

use xbox360_draw::draw::{Rgba8, TextureId};
use xbox360_draw::image::Image;
use xbox360_draw::texture::TextureStore;

use crate::canvas::Color;
use crate::library::Category;
use crate::theme::shelf_colours;

/// Widths across a case, in texels, the widest first.
const LEVELS: [usize; 4] = [32, 16, 8, 4];
/// Texels along a top.
const ALONG: usize = 64;
/// How much longer and wider than the plastic a picture is, its last row or
/// column being clear: a top's far end, so that it has a soft edge.
pub const TOP_MARGIN: f32 = ALONG as f32 / (ALONG - 1) as f32;
/// A case seen from above, in millimetres: how long and how thick, and the
/// radii of its corners along and across.
const LENGTH: f32 = 135.0;
const THICK: f32 = 14.0;
const CORNER: [f32; 2] = [3.5, 3.0];

const CATEGORIES: [Category; 5] = Category::ALL;

pub struct CaseArt {
    tops: [[TextureId; LEVELS.len()]; CATEGORIES.len()],
    caps: [[TextureId; LEVELS.len()]; CATEGORIES.len()],
}

/// The size to draw with where a case is `pixels` thick on screen.
fn level(pixels: f32) -> usize {
    LEVELS.iter().rposition(|&width| width as f32 >= pixels).unwrap_or(0)
}

fn category(of: Category) -> usize {
    CATEGORIES.iter().position(|&c| c == of).unwrap_or(0)
}

/// Between the stops of `profile`, each a place and its value, in order.
fn along<const N: usize>(profile: [(f32, f32); N], at: f32) -> f32 {
    let after = profile.iter().position(|&(place, _)| place >= at).unwrap_or(N - 1).max(1);
    let ((a, from), (b, to)) = (profile[after - 1], profile[after]);
    from + (to - from) * ((at - a) / (b - a).max(0.0001)).clamp(0.0, 1.0)
}

/// Whether a point is inside a rectangle from 0 to `size` whose corners have
/// the radii `radius`.
fn inside(p: [f32; 2], size: [f32; 2], radius: [f32; 2]) -> bool {
    if p[0] < 0.0 || p[1] < 0.0 || p[0] > size[0] || p[1] > size[1] {
        return false;
    }
    let into = [0, 1].map(|i| (radius[i] - p[i].min(size[i] - p[i])).max(0.0) / radius[i].max(0.001));
    into[0] * into[0] + into[1] * into[1] <= 1.0
}

/// A picture `width` by `height` of what `point` gives at each place, each from
/// 0 to 1 across and down, or nothing outside the shape.
fn picture(store: &mut dyn TextureStore, width: usize, height: usize, point: impl Fn(f32, f32) -> Option<Color>) -> TextureId {
    const FINE: usize = 4;
    let mut pixels = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let mut sum = [0.0f32; 4];
            for j in 0..FINE {
                for i in 0..FINE {
                    let u = (x as f32 + (i as f32 + 0.5) / FINE as f32) / width as f32;
                    let v = (y as f32 + (j as f32 + 0.5) / FINE as f32) / height as f32;
                    if let Some(c) = point(u, v) {
                        for (total, part) in sum.iter_mut().zip([c.r, c.g, c.b, 1.0]) {
                            *total += part;
                        }
                    }
                }
            }
            let [r, g, b, a] = sum.map(|v| (v / (FINE * FINE) as f32 * 255.0 + 0.5) as u8);
            pixels.push(Rgba8::new(r, g, b, a));
        }
    }
    let size = |v: usize| NonZeroU32::new(v as u32).expect("a size of the case art");
    let image = Image::new(size(width), size(height), pixels).expect("the case art layout");
    store.create_texture(image).expect("memory for the case art")
}

/// The top of a case: along it from the spine's end, and across it. A broad
/// dark face, rising to a rounded ridge where the light catches near one side,
/// and falling away to the parting from the next.
fn top(store: &mut dyn TextureStore, of: Category, width: usize) -> TextureId {
    let [deep, high, _] = shelf_colours(of);
    picture(store, ALONG, width, |u, v| {
        let at = [u * TOP_MARGIN * LENGTH, v * THICK];
        // Rounded at the far end; the near one runs into the cap.
        let corner = if at[0] < LENGTH / 2.0 { [0.0, 0.0] } else { CORNER };
        if !inside(at, [LENGTH, THICK], corner) {
            return None;
        }
        // How far from the dark of the face to the light of the ridge.
        let lift = along([(0.0, -0.02), (0.07, 0.10), (0.16, 0.0), (0.42, 0.04), (0.58, 0.22), (0.70, 0.72), (0.77, 1.0), (0.85, 0.66), (0.93, 0.15), (1.0, -0.04)], v);
        let colour = if lift < 0.0 { deep.mix(Color::BLACK, -lift) } else { deep.mix(high, lift) };
        // A little more light towards the spine, and on the far end's edge.
        let near = 1.0 - (at[0] / LENGTH).min(1.0);
        let far = ((at[0] - (LENGTH - 3.0)) / 3.0).clamp(0.0, 1.0);
        Some(colour.mix(Color::WHITE, 0.07 * near * near).mix(high, 0.45 * far))
    })
}

/// The rounded end of the top over the spine: across it, and down from the fold
/// to the paper.
fn cap(store: &mut dyn TextureStore, of: Category, width: usize) -> TextureId {
    let [deep, high, cap] = shelf_colours(of);
    let height = (width / 2).max(4);
    picture(store, width, height, |u, v| {
        // The geometry rounds it, so it is painted to its corners. It starts
        // near the tone of the top and catches the light part of the way
        // round: a dark to light step along the join shows as teeth.
        let fold = along([(0.0, 0.35), (0.34, 1.0), (0.64, 0.22), (1.0, 0.0)], v);
        let lid = along([(0.0, 0.75), (0.30, 0.0), (1.0, 0.0)], v);
        let side = along([(0.0, 0.55), (0.18, 0.08), (0.30, 0.0), (0.72, 0.0), (0.86, 0.11), (1.0, 0.66)], u);
        Some(cap.mix(high.mix(Color::WHITE, 0.20), fold).mix(deep.mix(high, 0.40), lid).mix(deep, side))
    })
}

impl CaseArt {
    pub fn new(store: &mut dyn TextureStore) -> Self {
        Self {
            tops: CATEGORIES.map(|of| LEVELS.map(|width| top(store, of, width))),
            caps: CATEGORIES.map(|of| LEVELS.map(|width| cap(store, of, width))),
        }
    }

    /// The top of a case of this kind, `pixels` thick on screen.
    pub fn top(&self, of: Category, pixels: f32) -> TextureId {
        self.tops[category(of)][level(pixels)]
    }

    /// The end of the top over the spine, `pixels` wide on screen.
    pub fn cap(&self, of: Category, pixels: f32) -> TextureId {
        self.caps[category(of)][level(pixels)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_is_no_smaller_than_what_it_is_drawn_at() {
        assert_eq!([2.0, 4.0, 5.0, 16.0, 17.0, 90.0].map(|p| LEVELS[level(p)]), [4, 4, 8, 16, 32, 32]);
    }
}
