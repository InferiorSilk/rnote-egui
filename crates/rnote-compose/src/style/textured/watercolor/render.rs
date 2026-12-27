//! Turns the paint on the paper into images.

// Imports
use super::{CHANNELS, CellRow, PADDED, TILE, TileIndex, Wash, max, min};
use crate::ext::AabbExt;
use crate::style::textured::medium::{PaintedImage, paper, smoothstep};
use p2d::bounding_volume::BoundingVolume;
use rayon::prelude::*;
use std::array;
use std::collections::BTreeMap;

/// Pixels per document unit when no resolution is given.
const EXPORT_SCALE: f64 = 3.;
/// Tiles along the side of an exported image, enough for a page.
const EXPORT_TILES: i32 = 32;
/// Pixels that are covered less are transparent, however the paper is.
const COVERED_MIN: f32 = 0.1;

/// Pixels that are shaded at once.
const CHUNK: usize = 64;

/// Three cells next to each other and the weights of a quadratic spline over them.
struct Taps {
    first: usize,
    weights: [f32; 3],
}

/// The pigment and the covered area on a row of cells, in the width of the image.
struct Line {
    pigment: [Vec<f32>; CHANNELS],
    settled: Vec<f32>,
    covered: Vec<f32>,
}

impl Wash {
    /// The image of a tile with the given number of pixels per document unit.
    ///
    /// White is thinned with, so the image is meant to be multiplied with what is below.
    pub fn render_tile(&self, index: TileIndex, scale: f64, grain: f32) -> PaintedImage {
        let bounds = Self::tile_bounds(index);
        let size = (TILE as f64 * scale).ceil().max(1.) as usize;
        let mut image = PaintedImage {
            bounds,
            width: size as u32,
            height: size as u32,
            pixels: vec![0; size * size * 4],
        };
        let area = self.blurred(index, |row| &row.area);
        if area.iter().all(|&v| v <= COVERED_MIN) {
            return image;
        }

        let mut settled = Vec::new();
        let pigment: [Vec<f32>; CHANNELS] = array::from_fn(|channel| {
            let dry = self.blurred(index, |row| &row.settled[channel]);
            let mut pigment = self.blurred(index, |row| &row.floating[channel]);
            for (pigment, deposited) in pigment.iter_mut().zip(&dry) {
                *pigment += deposited;
            }
            if channel == CHANNELS - 1 {
                settled = dry;
            }
            pigment
        });
        if pigment[CHANNELS - 1].iter().all(|&v| v == 0.) {
            return image;
        }
        let cell = TILE as f32 / size as f32;
        let position = |pixel: usize| (pixel as f32 + 0.5) * cell;
        let taps: Vec<_> = (0..size).map(|pixel| Taps::new(position(pixel))).collect();
        let grain = 1.6 * grain;
        let paper_x: Vec<_> = (0..size)
            .map(|x| (bounds.mins.x as f32 + position(x)) / grain)
            .collect();

        let mut lines: [Line; 3] = array::from_fn(|_| Line {
            pigment: array::from_fn(|_| vec![0.; size]),
            settled: vec![0.; size],
            covered: vec![0.; size],
        });
        let mut next_line = 0;
        let mut covered = vec![0.; size];
        for (y, row) in image.pixels.chunks_mut(size * 4).enumerate() {
            let Taps { first, weights } = taps[y];
            for cell_y in next_line.max(first)..first + 3 {
                let line = &mut lines[cell_y % 3];
                let cells = cell_y * PADDED..(cell_y + 1) * PADDED;
                stretch(&mut line.covered, &area[cells.clone()], &taps);
                stretch(&mut line.settled, &settled[cells.clone()], &taps);
                for (stretched, pigment) in line.pigment.iter_mut().zip(&pigment) {
                    stretch(stretched, &pigment[cells.clone()], &taps);
                }
            }
            next_line = first + 3;
            let near = [0, 1, 2].map(|dy| &lines[(first + dy) % 3]);
            mix(&mut covered, near.map(|line| &line.covered[..]), weights);
            let is_covered = |v: &f32| *v > COVERED_MIN;
            let (Some(start), Some(last)) = (
                covered.iter().position(is_covered),
                covered.iter().rposition(is_covered),
            ) else {
                continue;
            };
            let paper_y = (bounds.mins.y as f32 + position(y)) / grain;
            for start in (start..=last).step_by(CHUNK) {
                let span = start..(start + CHUNK).min(last + 1);
                let mut pigment = [[0.; CHUNK]; CHANNELS];
                for (channel, pigment) in pigment.iter_mut().enumerate() {
                    let near = near.map(|line| &line.pigment[channel][span.clone()]);
                    mix(&mut pigment[..span.len()], near, weights);
                }
                let mut heights = [0.; CHUNK];
                let mut deposited = [0.; CHUNK];
                mix(
                    &mut deposited[..span.len()],
                    near.map(|line| &line.settled[span.clone()]),
                    weights,
                );
                for (height, &x) in heights.iter_mut().zip(&paper_x[span.clone()]) {
                    *height = paper(x, paper_y);
                }
                shade(
                    &mut row[span.start * 4..span.end * 4],
                    &pigment,
                    &deposited,
                    &covered[span],
                    &heights,
                );
            }
        }
        self.clip_cuts(index, &taps, &mut image.pixels);
        image
    }

    /// The gloss of the water on a tile. It is colorless, to be seen on paint of any color.
    pub fn render_water(&self, index: TileIndex, scale: f64) -> PaintedImage {
        let bounds = Self::tile_bounds(index);
        let size = (TILE as f64 * scale).ceil().max(1.) as usize;
        let cell = TILE as f32 / size as f32;
        let position = |pixel: usize| (pixel as f32 + 0.5) * cell;
        let taps: Vec<_> = (0..size).map(|pixel| Taps::new(position(pixel))).collect();
        let slopes: Vec<_> = (0..size)
            .map(|pixel| Taps::slope(position(pixel)))
            .collect();
        let water = self.blurred(index, |row| &row.water);
        let stretched = |taps: &[Taps]| -> Vec<Vec<f32>> {
            let line = |cells: &[f32]| {
                let mut line = vec![0.; size];
                stretch(&mut line, cells, taps);
                line
            };
            water.chunks(PADDED).map(line).collect()
        };
        let (levels, levels_across) = (stretched(&taps), stretched(&slopes));
        let [mut level, mut across, mut down] = array::from_fn(|_| vec![0.; size]);
        let mut pixels = vec![0; size * size * 4];
        for (y, row) in pixels.chunks_exact_mut(size * 4).enumerate() {
            let near = |lines: &'_ [Vec<f32>], taps: &Taps, mixed: &mut [f32]| {
                let near = [0, 1, 2].map(|dy| &lines[taps.first + dy][..]);
                mix(mixed, near, taps.weights);
            };
            near(&levels, &taps[y], &mut level);
            near(&levels_across, &taps[y], &mut across);
            near(&levels, &slopes[y], &mut down);
            for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                if level[x] > 0. {
                    let [light, dark] = gloss(level[x], across[x] + down[x]);
                    pixel[..3].fill(to_byte(light) as u8);
                    pixel[3] = to_byte(light + dark) as u8;
                }
            }
        }
        PaintedImage {
            bounds,
            width: size as u32,
            height: size as u32,
            pixels,
        }
    }

    /// The low-pass filter used for pooling pigment must not put a haze back
    /// over a thin cut. Sample the eraser without the extra 3x3 box blur.
    fn clip_cuts(&self, index: TileIndex, taps: &[Taps], pixels: &mut [u8]) {
        if !self
            .tiles
            .get(&index)
            .is_some_and(|tile| tile.rows.iter().any(|r| r.cut.is_some()))
        {
            return;
        }
        let mask = self.padded(index, 1, |row| row.cut.as_deref().unwrap_or(&[0.; TILE]));
        let size = taps.len();
        let mut lines: [Vec<f32>; 3] = array::from_fn(|_| vec![0.; size]);
        let mut next = 0;
        let mut cut = vec![0.; size];
        for (row, &Taps { first, weights }) in pixels.chunks_exact_mut(size * 4).zip(taps) {
            for y in next.max(first)..first + 3 {
                stretch(&mut lines[y % 3], &mask[y * PADDED..][..PADDED], taps);
            }
            next = first + 3;
            mix(
                &mut cut,
                [0, 1, 2].map(|dy| &lines[(first + dy) % 3][..]),
                weights,
            );
            for (pixel, &amount) in row.chunks_exact_mut(4).zip(&cut) {
                if amount > 0.25 {
                    let keep = 1. - smoothstep(0.25, 0.5, amount);
                    for v in pixel {
                        *v = (f32::from(*v) * keep).round() as u8;
                    }
                }
            }
        }
    }

    /// The values of a padded tile, blurred as the outline of the cells is jagged.
    fn blurred(&self, index: TileIndex, values: impl Fn(&CellRow) -> &[f32; TILE]) -> Vec<f32> {
        const WIDTH: usize = PADDED + 2;
        let sharp = self.padded(index, 2, values);
        let mut blurred = Vec::with_capacity(PADDED * PADDED);
        for y in 0..PADDED {
            let [above, row, below] = [0, 1, 2].map(|dy| &sharp[(y + dy) * WIDTH..][..WIDTH]);
            let sums: [f32; WIDTH] = array::from_fn(|x| above[x] + row[x] + below[x]);
            blurred.extend(sums.windows(3).map(|v| (v[0] + v[1] + v[2]) / 9.));
        }
        blurred
    }

    /// Draw everything that is on the paper.
    pub fn draw(&self, cx: &mut impl piet::RenderContext) {
        let mut parts = BTreeMap::<_, Vec<_>>::new();
        for &(x, y) in self.tiles.keys() {
            let part = (x.div_euclid(EXPORT_TILES), y.div_euclid(EXPORT_TILES));
            parts.entry(part).or_default().push((x, y));
        }
        for tiles in parts.values() {
            let image = self.render_tiles(tiles);
            if let Ok(pixels) = cx.make_image(
                image.width as usize,
                image.height as usize,
                &image.pixels,
                piet::ImageFormat::RgbaPremul,
            ) {
                cx.draw_image(
                    &pixels,
                    image.bounds.to_kurbo_rect(),
                    piet::InterpolationMode::Bilinear,
                );
            }
        }
    }

    /// Tiles in one image, as the edges of separate ones would show when it is scaled.
    fn render_tiles(&self, tiles: &[TileIndex]) -> PaintedImage {
        const SIZE: usize = TILE * EXPORT_SCALE as usize;
        let first = tiles.iter().fold((i32::MAX, i32::MAX), |first, tile| {
            (first.0.min(tile.0), first.1.min(tile.1))
        });
        let bounds = tiles
            .iter()
            .map(|&tile| Self::tile_bounds(tile))
            .fold(Self::tile_bounds(tiles[0]), |all, tile| all.merged(&tile));
        let [width, height] = (bounds.extents() * EXPORT_SCALE)
            .to_array()
            .map(|v| v as usize);
        let mut pixels = vec![0; width * height * 4];
        let images: Vec<_> = tiles
            .par_iter()
            .map(|&tile| self.render_tile(tile, EXPORT_SCALE, 1.).pixels)
            .collect();
        for (&(x, y), image) in tiles.iter().zip(&images) {
            let start = ((y - first.1) as usize * width + (x - first.0) as usize) * SIZE * 4;
            let rows = pixels[start..].chunks_mut(width * 4);
            for (row, tile_row) in rows.zip(image.chunks(SIZE * 4)) {
                row[..SIZE * 4].copy_from_slice(tile_row);
            }
        }
        PaintedImage {
            bounds,
            width: width as u32,
            height: height as u32,
            pixels,
        }
    }
}

impl Taps {
    /// For the slope of the spline instead of its value.
    fn slope(position: f32) -> Self {
        let t = position.fract() - 0.5;
        Self {
            first: position as usize,
            weights: [t - 0.5, -2. * t, t + 0.5],
        }
    }

    fn new(position: f32) -> Self {
        let t = position.fract() - 0.5;
        Self {
            first: position as usize,
            weights: [
                0.5 * (0.5 - t) * (0.5 - t),
                0.75 - t * t,
                0.5 * (0.5 + t) * (0.5 + t),
            ],
        }
    }
}

fn stretch(stretched: &mut [f32], cells: &[f32], taps: &[Taps]) {
    for (stretched, Taps { first, weights }) in stretched.iter_mut().zip(taps) {
        let near = &cells[*first..][..3];
        *stretched = near[0] * weights[0] + near[1] * weights[1] + near[2] * weights[2];
    }
}

fn mix(mixed: &mut [f32], [above, row, below]: [&[f32]; 3], weights: [f32; 3]) {
    for (((mixed, above), row), below) in mixed.iter_mut().zip(above).zip(row).zip(below) {
        *mixed = above * weights[0] + row * weights[1] + below * weights[2];
    }
}

/// A bucket deposits a dry wash. Sample it on demand so filling a page doesn't
/// require a page-sized fluid simulation or add water under later brush strokes.
pub(in super::super) struct DryWash {
    pigment: super::Pigment,
    water: f32,
}

impl DryWash {
    pub(in super::super) fn new(options: &super::TexturedOptions) -> Self {
        Self {
            pigment: super::brush_pigment(options),
            water: options.clamped_water() as f32,
        }
    }

    pub(in super::super) fn pixel(&self, x: f32, y: f32, coverage: f32) -> [u8; 4] {
        let [red, green, blue, amount] = self.pigment;
        // Same paper coordinates and broad changes of load as the wet brush.
        let load = 0.75 + 0.5 * super::noise(x / 19., y / 19., 9);
        let height = paper(x / 1.6, y / 1.6);
        let mass = amount * load * (1. + 0.38 * (0.5 - height)) / self.water.sqrt();
        color([red, green, blue], amount, mass, coverage).to_le_bytes()
    }
}

/// How much white and black there is on water with the given height and the slope towards the
/// light in the top left. Together they are at most one.
///
/// Like a drop on glass: clear, dark on the inside of the lit edge and bright on the other one.
fn gloss(level: f32, slope: f32) -> [f32; 2] {
    let wetness = 1. - exp(-2.5 * level);
    let edge = |at: f32, width: f32| max(1. - (wetness - at).abs() / width, 0.);
    let lit = (slope * 6.).clamp(-1., 1.);
    let light = edge(0.62, 0.2) * max(-lit, 0.) * 0.8 + edge(0.4, 0.14) * max(lit, 0.) * 0.9;
    let dark = edge(0.16, 0.14) * 0.45 + edge(0.7, 0.2) * max(lit, 0.) * 0.2 + 0.05 * wetness;
    let light = min(light, 1.);
    [light, min(dark, 1.) * (1. - light)]
}

#[inline]
fn color([red, green, blue]: [f32; 3], total: f32, amount: f32, coverage: f32) -> u32 {
    let alpha = (1. - exp(-1.3 * amount)) * coverage;
    // Mixed paint absorbs what each pigment absorbs. Thick layers are deeper in color.
    let depth = (0.65 + 1.4 * amount / (amount + 3.)) / max(total, 1e-8);
    let channel = |density: f32| to_byte(exp(-density * depth) * alpha);
    let rgba = channel(red) | channel(green) << 8 | channel(blue) << 16 | to_byte(alpha) << 24;
    if amount > 0.002 { rgba } else { 0 }
}

/// The premultiplied colors of pigment on paper.
fn shade(
    pixels: &mut [u8],
    pigment: &[[f32; CHUNK]; CHANNELS],
    settled: &[f32; CHUNK],
    covered: &[f32],
    heights: &[f32; CHUNK],
) {
    let mut colors = [0u32; CHUNK];
    let n = covered.len().min(CHUNK);
    let [red, green, blue, total] = pigment;
    for x in 0..n {
        let (covered, height) = (covered[x], heights[x]);
        // The simulation is coarser than the pixels, this makes the edges sharp again.
        let edge = smoothstep(0.2, 0.5, covered + (height - 0.5) * 0.1);
        // Floating pigment is still smooth. As it settles the valleys pick
        // up more pigment than the peaks, without shifting the paper grain.
        let mass = total[x] + (0.5 - height) * (0.08 * total[x] + 0.30 * settled[x]);
        let amount = mass / max(covered, 0.5) * edge;
        colors[x] = color([red[x], green[x], blue[x]], total[x], amount, 1.);
    }
    for (pixel, color) in pixels.chunks_exact_mut(4).zip(colors) {
        pixel.copy_from_slice(&color.to_le_bytes());
    }
}

/// From a number between 0 and 1. The bits of large numbers end with the rounded integer.
fn to_byte(v: f32) -> u32 {
    (min(v, 1.) * 255. + 8_388_608.).to_bits() & 0xff
}

/// Close to the exponential function for numbers that are not positive, and fast in long loops.
fn exp(v: f32) -> f32 {
    /// Adding this rounds to an integer, which the bits then end with.
    const ROUND: f32 = 12_582_912.;
    let v = max(v, -80.);
    let shifted = v * std::f32::consts::LOG2_E + ROUND;
    let rest = v - (shifted - ROUND) * std::f32::consts::LN_2;
    let power = f32::from_bits(shifted.to_bits().wrapping_add(127) << 23);
    let series = [1. / 24., 1. / 6., 0.5, 1., 1.];
    power * series.into_iter().fold(1. / 120., |sum, v| sum * rest + v)
}
