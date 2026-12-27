//! Procedural paper: its relief, grain and fibres, laid over the page and everything drawn on it.

use crate::{Image, Svg};
use base64::Engine as _;
use image::ImageEncoder;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rand::{Rng, SeedableRng};
use rand_pcg::Pcg32;
use rayon::prelude::*;
use rnote_frame::{Command, Texture};
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename = "paper")]
pub enum Paper {
    #[default]
    #[serde(rename = "none")]
    None,
    #[serde(rename = "cold_press")]
    ColdPress,
    #[serde(rename = "hot_press")]
    HotPress,
    #[serde(rename = "recycled")]
    Recycled,
}

/// The side of the tile in pixels. Has to stay a power of two.
const PIXELS: usize = 1024;

/// Hollows hardly change dark paint and highlights hardly change light paint, so that bare paper
/// shows its relief and painted areas show their fibres.
const HOLLOW: [f32; 3] = [0.25, 0.2, 0.14];
const HIGHLIGHT: [f32; 3] = [0.99, 0.97, 0.93];

/// Number of the hairs that painted areas are covered with.
const FELT: usize = 90_000;

/// How much of each part there is, as opacity.
struct Recipe {
    seed: u64,
    /// Bumps with light from the top left.
    relief: f32,
    /// Fine grain of the bare paper.
    grain: f32,
    /// Upright streaks in the paint.
    streaks: f32,
    /// Contrast of the net of hairs in black paint.
    net: f32,
    /// Number of hairs and specks and how much they stand out.
    fibres: (usize, f32),
    /// The longest hairs in pixels.
    fibre_length: f32,
    /// Share of the fibres that are darker than the paper.
    dark_fibres: f32,
}

impl Paper {
    /// The side of the tile in document units.
    pub const TILE_SIZE: f64 = 512.0;

    /// The tile, generated once. `None` without paper.
    ///
    /// Its channels are the opacities of hollows and highlights, 255 being 0.5, and the hairs in dark
    /// paint, 128 being none.
    pub fn tile(self) -> Option<&'static Texture> {
        static TILES: [OnceLock<Texture>; 3] = [const { OnceLock::new() }; 3];
        let (tile, recipe) = match self {
            Self::None => return None,
            Self::ColdPress => (
                &TILES[0],
                Recipe {
                    seed: 1,
                    relief: 0.05,
                    grain: 0.04,
                    streaks: 0.085,
                    net: 0.135,
                    fibres: (4000, 0.3),
                    fibre_length: 9.0,
                    dark_fibres: 0.04,
                },
            ),
            Self::HotPress => (
                &TILES[1],
                Recipe {
                    seed: 2,
                    relief: 0.014,
                    grain: 0.035,
                    streaks: 0.055,
                    net: 0.075,
                    fibres: (1500, 0.2),
                    fibre_length: 5.0,
                    dark_fibres: 0.15,
                },
            ),
            Self::Recycled => (
                &TILES[2],
                Recipe {
                    seed: 3,
                    relief: 0.03,
                    grain: 0.035,
                    streaks: 0.06,
                    net: 0.1,
                    fibres: (3600, 0.32),
                    fibre_length: 42.0,
                    dark_fibres: 0.5,
                },
            ),
        };
        Some(tile.get_or_init(|| Texture::mipmapped(PIXELS as u32, recipe.pixels())))
    }
}

impl Recipe {
    /// Only uses arithmetic that is exact by standard, so every machine gets the same paper.
    fn pixels(&self) -> Vec<u8> {
        let [mut fine, mut coarse, mut grain, mut felt, mut net] = [const { vec![] }; 5];
        std::thread::scope(|s| {
            s.spawn(|| fine = smooth_noise(self.seed, 1));
            s.spawn(|| coarse = smooth_noise(self.seed + 1000, 2));
            s.spawn(|| grain = smooth_noise(self.seed + 2000, 0));
            s.spawn(|| net = hairs(self.seed + 5000, FELT, 12.0, 0.0));
            felt = hairs(self.seed + 3000, FELT, 12.0, 0.0);
        });
        let (count, _) = self.fibres;
        let fibres = hairs(self.seed + 4000, count, self.fibre_length, self.dark_fibres);

        let mut pixels = Vec::with_capacity(PIXELS * PIXELS * 4 * 4 / 3 + 4);
        for y in 0..PIXELS {
            for x in 0..PIXELS {
                let i = y * PIXELS + x;
                let slope = |height: &[f32]| {
                    height[wrapped(x + 1, y + 1)] - height[wrapped(x + PIXELS - 1, y + PIXELS - 1)]
                };
                let relief = 0.62 * slope(&fine) + 0.15 * slope(&coarse);
                let bare = self.relief * relief + self.grain * grain[i];
                let painted = self.streaks
                    * (2.2 * felt[i] - 0.7 + 0.3 * grain[i] + 0.4 * fine[i] + 0.35 * coarse[i]);
                let fibre = self.fibres.1 * fibres[i];
                let hollow = (0.7 * (self.relief + self.grain) - bare).max(0.0) + (-fibre).max(0.0);
                let highlight = (self.streaks + painted).max(0.0) + fibre.max(0.0);
                let net = 0.5 + self.net * (1.8 * net[i] - 0.45 + 0.5 * grain[i] + 0.7 * fine[i]);
                // Casting to `u8` clamps.
                pixels
                    .extend([2.0 * hollow, 2.0 * highlight, net].map(|v| (255.0 * v + 0.5) as u8));
                pixels.push(255);
            }
        }
        pixels
    }
}

/// Bent hairs and specks, mostly upright, positive for light and negative for dark ones.
fn hairs(seed: u64, count: usize, longest: f32, dark: f32) -> Vec<f32> {
    let mut map = vec![0.0f32; PIXELS * PIXELS];
    let mut rng = Pcg32::seed_from_u64(seed);
    let mut random = |min: f32, max: f32| min + (max - min) * unit(&mut rng);
    // One fibre per cell of a jittered grid: clusters would make the tile recognizable.
    let columns = (count as f32).sqrt() as usize;
    let cell = PIXELS as f32 / columns as f32;
    for i in 0..columns * columns {
        let mut x = ((i % columns) as f32 + random(0.0, 1.0)) * cell;
        let mut y = ((i / columns) as f32 + random(0.0, 1.0)) * cell;
        let (mut dx, mut dy) = (random(-0.35, 0.35), 1.0 - random(0.0, 1.0));
        let bend = random(-0.025, 0.025);
        // Few are long or stand out.
        let length = 1.0 + longest * random(0.0, 1.0) * random(0.0, 1.0);
        let sign = if random(0.0, 1.0) < dark { -1.0 } else { 1.0 };
        let opacity = sign * random(0.1, 1.0) * random(0.3, 1.0);
        for _ in 0..length as usize {
            let norm = (dx * dx + dy * dy).sqrt().max(0.001);
            (dx, dy) = (dx / norm, dy / norm);
            (dx, dy) = (dx - bend * dy, dy + bend * dx);
            (x, y) = (x + dx, y + dy);
            splat(&mut map, x, y, opacity);
        }
    }
    map
}

fn unit(rng: &mut Pcg32) -> f32 {
    (rng.next_u32() >> 8) as f32 / (1 << 24) as f32
}

fn wrapped(x: usize, y: usize) -> usize {
    y % PIXELS * PIXELS + x % PIXELS
}

/// Spreads a point over the four pixels around it.
fn splat(map: &mut [f32], x: f32, y: f32, value: f32) {
    let (x, y) = (x + PIXELS as f32, y + PIXELS as f32);
    let (left, top) = (x as usize, y as usize);
    let (fx, fy) = (x - left as f32, y - top as f32);
    for (column, row, weight) in [
        (0, 0, (1.0 - fx) * (1.0 - fy)),
        (1, 0, fx * (1.0 - fy)),
        (0, 1, (1.0 - fx) * fy),
        (1, 1, fx * fy),
    ] {
        map[wrapped(left + column, top + row)] += value * weight;
    }
}

/// Noise without a border and with a variance of one, smoothed by `radius` box blurs in each direction.
fn smooth_noise(seed: u64, radius: usize) -> Vec<f32> {
    let mut rng = Pcg32::seed_from_u64(seed);
    let mut noise: Vec<f32> = (0..PIXELS * PIXELS).map(|_| unit(&mut rng) - 0.5).collect();
    if radius > 0 {
        blur_rows(&mut noise, radius);
        noise = (0..PIXELS * PIXELS)
            .map(|i| noise[i % PIXELS * PIXELS + i / PIXELS])
            .collect();
        blur_rows(&mut noise, radius);
    }
    let variance = noise.iter().map(|v| v * v).sum::<f32>() / noise.len() as f32;
    let scale = 1.0 / variance.sqrt();
    noise.iter_mut().for_each(|v| *v *= scale);
    noise
}

fn blur_rows(field: &mut [f32], radius: usize) {
    let scale = 1.0 / (2 * radius + 1) as f32;
    let mut source = [0.0; PIXELS];
    for row in field.chunks_exact_mut(PIXELS) {
        for _ in 0..radius {
            source.copy_from_slice(row);
            let at = |x: usize| source[x % PIXELS];
            let mut sum: f32 = (0..=2 * radius).map(|x| at(x + PIXELS - radius)).sum();
            for (x, value) in row.iter_mut().enumerate() {
                *value = sum * scale;
                sum += at(x + radius + 1) - at(x + PIXELS - radius);
            }
        }
    }
}

/// Lays paper over a color, components from 0 to 1. `tile` is a pixel of the tile.
///
/// The canvas does the same in its shader.
pub fn on_paper(color: [f32; 3], tile: [f32; 3], strength: f32) -> [f32; 3] {
    let [hollow, highlight, net] = tile;
    let (hollow, highlight) = (0.5 * hollow * strength, 0.5 * highlight * strength);
    let luma = 0.299 * color[0] + 0.587 * color[1] + 0.114 * color[2];
    let dark = (1.0 - 3.3 * luma).max(0.0);
    let net = (net - 0.5) * dark * strength;
    std::array::from_fn(|c| {
        color[c] * (1.0 - hollow - highlight) + hollow * HOLLOW[c] + highlight * HIGHLIGHT[c] + net
    })
}

/// The paper of a document with its strength applied.
#[derive(Debug, Clone, Copy)]
pub struct PaperLayer {
    pub paper: Paper,
    pub tile: &'static Texture,
    pub strength: f32,
}

impl PaperLayer {
    pub(crate) fn command(&self, bounds: Aabb, transform: kurbo::Affine) -> Command {
        use rnote_compose::ext::AabbExt;
        Command::Paper {
            texture: self.tile.clone(),
            tile: Paper::TILE_SIZE,
            strength: self.strength,
            rect: bounds.to_kurbo_rect(),
            transform,
        }
    }

    /// Lays the paper over an image like the canvas does.
    ///
    /// `origin` is the position of the image in the document, `scale` its pixels per document unit.
    pub(crate) fn draw_on_image(&self, image: &mut Image, origin: Vector2, scale: f64) {
        let level = (PIXELS as f64 / Paper::TILE_SIZE / scale)
            .log2()
            .clamp(0.0, f64::from(self.tile.mip_levels - 1));
        let levels = [level.floor(), level.ceil()].map(|level| self.tile.level(level as u32));
        let blend = level.fract() as f32;
        let mut pixels = image.data.to_vec();
        pixels
            .par_chunks_exact_mut(image.pixel_width.max(1) as usize * 4)
            .enumerate()
            .for_each(|(y, row)| {
                let v = ((origin.y + (y as f64 + 0.5) / scale) / Paper::TILE_SIZE).rem_euclid(1.0);
                for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
                    let u =
                        ((origin.x + (x as f64 + 0.5) / scale) / Paper::TILE_SIZE).rem_euclid(1.0);
                    let [near, far] = levels.map(|(side, _, pixels)| sample(pixels, side, u, v));
                    let tile = [0, 1, 2].map(|c| (near[c] + (far[c] - near[c]) * blend) / 255.0);
                    let color = [0, 1, 2].map(|c| f32::from(pixel[c]) / 255.0);
                    let paper = on_paper(color, tile, self.strength);
                    // Casting to `u8` clamps.
                    pixel[..3].copy_from_slice(&paper.map(|v| (255.0 * v + 0.5) as u8));
                }
            });
        image.data = pixels.into();
    }

    /// Lays the paper over an Svg as one small image that is repeated by a pattern.
    ///
    /// Without the hairs in dark paint, as files can not blend by luminance.
    pub(crate) fn draw_on_svg(&self, svg: &mut Svg, origin: Vector2) -> anyhow::Result<()> {
        let id = rnote_compose::utils::svg_random_id_prefix() + "_paper";
        let (x, y) = (-origin.x, -origin.y);
        let size = Paper::TILE_SIZE;
        let (min, extents) = (svg.bounds.mins, svg.bounds.extents());
        svg.svg_data.push_str(&format!(
            "\n<defs><pattern id=\"{id}\" patternUnits=\"userSpaceOnUse\" x=\"{x}\" y=\"{y}\" width=\"{size}\" height=\"{size}\">\
            <image width=\"{size}\" height=\"{size}\" preserveAspectRatio=\"none\" href=\"data:image/png;base64,{}\"/></pattern></defs>\
            <rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"url(#{id})\" fill-opacity=\"{}\"/>",
            self.compact_png()?,
            min.x, min.y, extents.x, extents.y, self.strength,
        ));
        Ok(())
    }

    /// The tile in base64 at one pixel per document unit, in few enough shades to compress well.
    fn compact_png(&self) -> anyhow::Result<&'static str> {
        static PNGS: [OnceLock<String>; 4] = [const { OnceLock::new() }; 4];
        let cached = &PNGS[self.paper as usize];
        if let Some(png) = cached.get() {
            return Ok(png);
        }
        const STEP: f32 = 4.0;
        let (width, height, pixels) = self
            .tile
            .level((PIXELS as f64 / Paper::TILE_SIZE).log2() as u32);
        let pixels: Vec<u8> = pixels
            .chunks_exact(4)
            .flat_map(|p| {
                let [hollow, highlight] =
                    [p[0], p[1]].map(|share| (0.5 * f32::from(share) / STEP).round() * STEP);
                let alpha = hollow + highlight;
                let color = |c: usize| {
                    let color = hollow * HOLLOW[c] + highlight * HIGHLIGHT[c];
                    (255.0 * color / alpha.max(1.0)) as u8
                };
                [color(0), color(1), color(2), alpha as u8]
            })
            .collect();
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new_with_quality(
            &mut png,
            image::codecs::png::CompressionType::Best,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)?;
        Ok(cached.get_or_init(|| base64::engine::general_purpose::STANDARD.encode(png)))
    }
}

/// Bilinear sample of a repeating square level at `u`, `v` in `0.0..1.0`.
fn sample(pixels: &[u8], side: u32, u: f64, v: f64) -> [f32; 4] {
    let side = side as usize;
    let position = |t: f64| {
        let t = t * side as f64 - 0.5 + side as f64;
        (t as usize, t.fract() as f32)
    };
    let ((x, fx), (y, fy)) = (position(u), position(v));
    let at = |x: usize, y: usize| &pixels[(y % side * side + x % side) * 4..][..4];
    let corners = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
    std::array::from_fn(|c| {
        let [a, b, d, e] = corners.map(|p| f32::from(p[c]));
        let (top, bottom) = (a + (b - a) * fx, d + (e - d) * fx);
        top + (bottom - top) * fy
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Background;
    use crate::engine::strokecontent::StrokeContent;

    const PAPERS: [Paper; 3] = [Paper::ColdPress, Paper::HotPress, Paper::Recycled];

    fn page(paper: Paper, strength: f64) -> StrokeContent {
        let background = Background {
            color: rnote_compose::Color::new(0.5, 0.5, 0.5, 1.0),
            paper,
            paper_strength: strength,
            ..Default::default()
        };
        // Neither starts at the origin nor fits into one tile.
        let bounds = Aabb::new(Vector2::new(-333.0, 471.0), Vector2::new(267.0, 1071.0));
        StrokeContent::default()
            .with_bounds(bounds)
            .with_background(background)
    }

    fn difference(a: &[u8], b: &[u8]) -> f64 {
        assert_eq!(a.len(), b.len());
        let sum: u64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        sum as f64 / a.len() as f64
    }

    #[test]
    fn tiles_continue_across_their_borders() {
        for paper in PAPERS {
            for level in [0, 2] {
                let (side, _, pixels) = paper.tile().unwrap().level(level);
                let side = side as usize;
                let row = |y: usize| &pixels[y % side * side * 4..][..side * 4];
                let column = |x: usize| -> Vec<u8> {
                    (0..side)
                        .flat_map(|y| pixels[(y * side + x % side) * 4..][..4].to_vec())
                        .collect()
                };
                let inside = (1..side - 1)
                    .step_by(side / 16)
                    .map(|i| difference(row(i), row(i + 1)))
                    .fold(0.0, f64::max);
                assert!(difference(row(side - 1), row(side)) < 1.3 * inside);
                assert!(difference(&column(side - 1), &column(side)) < 1.3 * inside);
            }
        }
    }

    #[test]
    fn images_and_svgs_show_the_same_paper() {
        for paper in PAPERS {
            let page = page(paper, 1.0);
            let image = page.gen_image_on_paper(true, false, false, 0.0, 1.0);
            let svg = page.gen_svg_on_paper(true, false, false, 0.0);
            let svg_image = svg.unwrap().unwrap().gen_image(1.0).unwrap();
            let plain = page.gen_svg(true, false, false, 0.0).unwrap().unwrap();
            let (image, plain) = (image.unwrap().unwrap(), plain.gen_image(1.0).unwrap());
            let shown = difference(&image.data, &plain.data);
            let error = difference(&image.data, &svg_image.data);
            assert!(error < 0.25 * shown, "{paper:?}: {error} of {shown}");
        }
    }

    #[test]
    fn nothing_changes_without_paper() {
        let plain = |content: &StrokeContent, draw_background, optimize_printing| {
            let args = (draw_background, false, optimize_printing, 0.0);
            let svg = content.gen_svg(args.0, args.1, args.2, args.3).unwrap();
            let image = content
                .gen_image_on_paper(args.0, args.1, args.2, args.3, 1.0)
                .unwrap();
            image.unwrap().data == svg.unwrap().gen_image(1.0).unwrap().data
        };
        assert!(plain(&page(Paper::None, 1.0), true, false));
        assert!(plain(&page(Paper::ColdPress, 0.0), true, false));
        assert!(plain(&page(Paper::ColdPress, f64::NAN), true, false));
        assert!(plain(&page(Paper::ColdPress, 1.0), false, false));
        assert!(plain(&page(Paper::ColdPress, 1.0), true, true));
        assert!(!plain(&page(Paper::ColdPress, 1.0), true, false));
    }

    #[test]
    fn older_documents_have_no_paper() {
        let mut json = serde_json::to_value(Background::default()).unwrap();
        json.as_object_mut()
            .unwrap()
            .retain(|key, _| !key.starts_with("paper"));
        let background: Background = serde_json::from_value(json).unwrap();
        assert!(background.paper_layer().is_none());

        let chosen = page(Paper::Recycled, 0.3).background.unwrap();
        let restored: Background =
            serde_json::from_value(serde_json::to_value(chosen).unwrap()).unwrap();
        assert_eq!(
            (restored.paper, restored.paper_strength),
            (Paper::Recycled, 0.3)
        );
    }
}
