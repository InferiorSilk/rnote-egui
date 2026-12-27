// Imports
use super::{TexturedOptions, pattern, watercolor::DryWash};
use crate::ext::{AabbExt, Vector2Ext};
use crate::penpath::{Element, Segment};
use crate::shapes::Shapeable;
use crate::{Color, PenPath};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What a textured stroke is drawn with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename = "medium", rename_all = "snake_case")]
pub enum Medium {
    /// Dots scattered over the stroke.
    #[default]
    Dots,
    /// Hard graphite.
    Pencil,
    /// Soft, dark graphite.
    SoftPencil,
    /// Waxy pigment.
    ColoredPencil,
    /// Burnt wood.
    Charcoal,
    /// Dusty and coarse.
    Chalk,
    /// Thick wax.
    Crayon,
    /// A felt tip that slowly runs dry.
    Felt,
    /// A bristle brush with little paint.
    DryBrush,
    /// Diluted paint pooling at the edges.
    Watercolor,
    /// A soft mist.
    Airbrush,
    /// Coarse droplets.
    Spray,
    /// The dots of a printing screen.
    Halftone,
    /// Opaque, matte paint.
    Gouache,
    /// Fine irregular specks.
    Grain,
    /// Ink that runs dry on rough paper.
    DryInk,
    /// Soft, buttery sticks of oil and pigment.
    Pastel,
}

/// How the color pressed on becomes visible.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Texture {
    /// It sticks to the relief of the paper.
    Paper,
    Halftone,
    Grain,
    /// An even coat, bitten by the paper from its edges.
    Coat {
        /// Depth in document units up to which the paper can bite.
        depth: f32,
        /// How deep it bites at most with full pressure.
        bite: f32,
        /// How much less than the depth is left without any pressure.
        dryness: f32,
    },
}

/// How a medium leaves its mark. All values except the sizes are between 0 and 1.
struct Mark {
    texture: Texture,
    /// Part of the radius covered evenly, the rest fades out.
    hardness: f32,
    /// How much the paper relief decides where color sticks.
    grain: f32,
    /// Size of the paper relief in document units.
    grain_size: f32,
    /// Width of the transition between bare and covered paper.
    softness: f32,
    opacity: f32,
    /// Color left without any pressure.
    light_touch: f32,
    /// Strength of the bristle marks along the stroke.
    bristles: f32,
    /// Slow changes of the color along the stroke.
    unevenness: f32,
    /// How much passing over the same spot again within a stroke adds.
    build_up: f32,
    /// How much lighter and darker the color gets with the paper relief.
    relief: f32,
}

impl Medium {
    /// Whether bare paper shows through the color where that is not wanted at times.
    pub fn has_gaps(self) -> bool {
        !matches!(
            self,
            Self::Dots | Self::Watercolor | Self::Airbrush | Self::Halftone | Self::Gouache
        )
    }

    fn mark(self) -> Mark {
        let mark = |hardness, grain, grain_size, softness, opacity, light_touch| Mark {
            texture: Texture::Paper,
            hardness,
            grain,
            grain_size,
            softness,
            opacity,
            light_touch,
            bristles: 0.,
            unevenness: 0.,
            build_up: 0.8,
            relief: 0.,
        };
        match self {
            // The first two are painted in other ways.
            Self::Dots | Self::Watercolor | Self::Pencil => Mark {
                unevenness: 0.15,
                ..mark(0.35, 0.8, 0.9, 0.35, 0.85, 0.4)
            },
            Self::SoftPencil => Mark {
                unevenness: 0.2,
                ..mark(0.25, 0.9, 1.2, 0.3, 0.92, 0.3)
            },
            Self::ColoredPencil => Mark {
                unevenness: 0.1,
                ..mark(0.5, 0.75, 1.1, 0.5, 0.8, 0.45)
            },
            Self::Charcoal => Mark {
                bristles: 0.25,
                unevenness: 0.35,
                ..mark(0.4, 0.95, 1.4, 0.22, 0.88, 0.3)
            },
            Self::Chalk => Mark {
                unevenness: 0.25,
                ..mark(0.7, 1., 1.3, 0.2, 0.92, 0.38)
            },
            Self::Crayon => Mark {
                bristles: 0.3,
                unevenness: 0.3,
                relief: 0.06,
                ..mark(0.8, 1., 1.15, 0.07, 1., 0.4)
            },
            Self::Felt => Mark {
                bristles: 0.2,
                unevenness: 0.15,
                ..mark(0.88, 0.15, 0.8, 0.5, 0.92, 0.85)
            },
            Self::DryBrush => Mark {
                bristles: 0.85,
                unevenness: 0.3,
                ..mark(0.85, 0.95, 1.2, 0.2, 0.95, 0.4)
            },
            Self::Airbrush => Mark {
                build_up: 0.,
                ..mark(0., 0., 1., 1., 0.7, 0.2)
            },
            Self::Spray => mark(0., 1., 0.8, 0.12, 0.95, 0.2),
            Self::Halftone => Mark {
                texture: Texture::Halftone,
                // A single screen stays registered even at crossings and closed joins.
                build_up: 0.,
                ..mark(0.92, 0., 1., 1., 1., 0.15)
            },
            Self::Gouache => Mark {
                texture: Texture::Coat {
                    depth: 1.6,
                    bite: 0.6,
                    dryness: 0.,
                },
                build_up: 0.,
                relief: 0.02,
                ..mark(1., 0., 2., 0., 1., 1.)
            },
            Self::Grain => Mark {
                texture: Texture::Grain,
                unevenness: 0.35,
                ..mark(0., 0., 0.8, 1., 1., 0.1)
            },
            Self::DryInk => Mark {
                texture: Texture::Coat {
                    depth: 1.6,
                    bite: 1.2,
                    dryness: 1.3,
                },
                build_up: 0.,
                ..mark(1., 0., 1.1, 0., 1., 1.)
            },
            Self::Pastel => Mark {
                bristles: 0.4,
                unevenness: 0.15,
                relief: 0.07,
                ..mark(0.6, 1., 1.5, 0.14, 1., 0.5)
            },
        }
    }
}

/// What the tip left on one pixel.
#[derive(Debug, Clone, Copy, Default)]
struct Deposit {
    /// Color pressed on by earlier passes over the same spot.
    earlier: f32,
    /// Color of the current pass.
    current: f32,
    /// Distance along the path at which the tip was last here.
    distance: f32,
}

/// A point the tip moves through.
#[derive(Debug, Clone, Copy)]
struct Sample {
    pos: Vector2,
    pressure: f64,
    /// Radius of the tip in pixels.
    radius: f32,
    /// Distance from the start of the path.
    distance: f64,
}

/// Where a pixel lies under the moving tip.
pub(super) struct Contact {
    /// Distance from the middle relative to the radius.
    offset: f32,
    /// Like the offset, but only across the stroke and negative on one side.
    side: f32,
    /// Position between the two samples, from 0 to 1.
    along: f32,
}

type TileIndex = (i32, i32);

/// Edge length of the tiles in pixels.
const TILE: i32 = 128;
/// Number of tiles along the edge of the images a finished stroke is drawn with.
const IMAGE_TILES: i32 = 8;
/// The grain needs this many pixels per document unit to not look blurry in vector exports.
const SCALE_MIN: f64 = 2.;
/// With fewer, exports look less filled than the zoomed in canvas, as strokes get thinner.
const EXPORT_SCALE_MIN: f64 = 4.;
/// More pixels would only be needed for strokes and areas far larger than a page.
const EXPORT_PIXELS_MAX: f64 = (1 << 24) as f64;

#[derive(Debug, Clone)]
struct Tile {
    deposits: Vec<Deposit>,
    /// The pixels as of the last call of [MediumPainter::take_changed], empty before.
    pixels: Vec<u8>,
    changed: Option<Area>,
}

impl Tile {
    fn new() -> Self {
        Self {
            deposits: vec![Deposit::default(); (TILE * TILE) as usize],
            pixels: vec![],
            changed: None,
        }
    }

    fn mark_changed(&mut self, area: Area) {
        self.changed = Some(match self.changed {
            Some(changed) => changed.merged(area),
            None => area,
        });
    }
}

/// A rectangle of pixels within a tile, without those at `maxs`.
#[derive(Debug, Clone, Copy)]
struct Area {
    mins: (i32, i32),
    maxs: (i32, i32),
}

impl Area {
    fn pixel(i: usize) -> Self {
        let (x, y) = (i as i32 % TILE, i as i32 / TILE);
        Self {
            mins: (x, y),
            maxs: (x + 1, y + 1),
        }
    }

    fn merged(self, other: Self) -> Self {
        Self {
            mins: (self.mins.0.min(other.mins.0), self.mins.1.min(other.mins.1)),
            maxs: (self.maxs.0.max(other.maxs.0), self.maxs.1.max(other.maxs.1)),
        }
    }
}

/// A part of a painted stroke.
#[derive(Debug)]
pub struct PaintedImage {
    /// Bounds in document coordinates.
    pub bounds: Aabb,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// Premultiplied RGBA.
    pub pixels: Vec<u8>,
}

/// Computes for every pixel how much color the tip presses into the relief of the paper.
/// The relief is fixed to the document, so that strokes on top of each other share it.
///
/// Strokes can grow at the end without painting the rest again.
#[derive(Debug, Clone)]
pub struct MediumPainter {
    options: TexturedOptions,
    /// The document position of the first pixel.
    origin: Vector2,
    /// Pixels per document unit.
    scale: f64,
    /// Tiles outside of it are left out.
    region: Option<Aabb>,
    tiles: BTreeMap<TileIndex, Tile>,
    last: Sample,
    direction: Option<Vector2>,
    /// What was below the round end of the stroke, which goes away when the stroke continues.
    below_end: Vec<(TileIndex, usize, Deposit)>,
}

impl MediumPainter {
    /// Start painting with images of at least `image_scale` pixels per document unit.
    pub fn new(
        start: Element,
        options: &TexturedOptions,
        origin: Vector2,
        image_scale: f64,
        region: Option<Aabb>,
    ) -> Self {
        Self::with_scale(
            start,
            options,
            origin,
            painting_scale(options.medium, image_scale),
            region,
        )
    }

    fn with_scale(
        start: Element,
        options: &TexturedOptions,
        origin: Vector2,
        scale: f64,
        region: Option<Aabb>,
    ) -> Self {
        let mut painter = Self {
            options: options.clone(),
            origin,
            scale,
            region,
            tiles: BTreeMap::new(),
            last: Sample {
                pos: start.pos,
                pressure: start.pressure,
                radius: 0.,
                distance: 0.,
            },
            direction: None,
            below_end: vec![],
        };
        painter.last = painter.sample(start.pos, start.pressure, options.start_distance);
        painter.paint_end();
        painter
    }

    /// Paint a whole stroke for an export, with more pixels first for its edges to be exact.
    pub fn export(
        path: &PenPath,
        options: &TexturedOptions,
        origin: Vector2,
        scale: f64,
        region: Option<Aabb>,
    ) -> Option<PaintedImage> {
        let mut painter = Self::with_scale(path.start, options, origin, scale * 2., region);
        painter.append(&path.segments);
        painter.halved_image()
    }

    /// Continue the stroke.
    pub fn append(&mut self, segments: &[Segment]) {
        for (index, i, deposit) in std::mem::take(&mut self.below_end).into_iter().rev() {
            if let Some(tile) = self.tiles.get_mut(&index) {
                tile.deposits[i] = deposit;
                tile.mark_changed(Area::pixel(i));
            }
        }
        for seg in segments {
            let start = Element::new(self.last.pos, self.last.pressure);
            let end = seg.end();
            let points = tip_positions(start, seg, self.options.stroke_width);
            let n = points.len() as f64;
            for (i, pos) in points.into_iter().enumerate() {
                let t = (i + 1) as f64 / n;
                self.line_to(pos, start.pressure + (end.pressure - start.pressure) * t);
            }
        }
        self.paint_end();
    }

    /// The tiles that changed since the last call, with their position in the grid of all tiles.
    pub fn take_changed(&mut self) -> Vec<((i32, i32), PaintedImage)> {
        let mut tiles = std::mem::take(&mut self.tiles);
        let shading = Shading::for_stroke(&self.options, self.origin, self.scale);
        let changed = tiles
            .iter_mut()
            .filter_map(|(&index, tile)| {
                let area = tile.changed.take()?;
                tile.pixels.resize((TILE * TILE * 4) as usize, 0);
                for y in area.mins.1..area.maxs.1 {
                    for x in area.mins.0..area.maxs.0 {
                        let i = (y * TILE + x) as usize;
                        tile.pixels[i * 4..i * 4 + 4].copy_from_slice(&shading.pixel(
                            index,
                            i,
                            &tile.deposits[i],
                        ));
                    }
                }
                let end = (index.0 + 1, index.1 + 1);
                Some((index, self.image(index, end, tile.pixels.clone())))
            })
            .collect();
        self.tiles = tiles;
        changed
    }

    /// The whole stroke in as few images as reasonable.
    pub fn images(&self) -> Vec<PaintedImage> {
        let mut blocks = BTreeMap::<TileIndex, (TileIndex, TileIndex)>::new();
        for &(x, y) in self.tiles.keys() {
            let (mins, maxs) = blocks
                .entry((x.div_euclid(IMAGE_TILES), y.div_euclid(IMAGE_TILES)))
                .or_insert(((x, y), (x + 1, y + 1)));
            *mins = (mins.0.min(x), mins.1.min(y));
            *maxs = (maxs.0.max(x + 1), maxs.1.max(y + 1));
        }
        blocks
            .into_values()
            .map(|(mins, maxs)| {
                let size = (maxs.0 - mins.0, maxs.1 - mins.1);
                self.image(mins, maxs, self.pixels(mins, size))
            })
            .collect()
    }

    /// The whole stroke in one image of half the scale. The edges of several would show.
    fn halved_image(&self) -> Option<PaintedImage> {
        const HALF: usize = TILE as usize / 2;
        let (&first, _) = self.tiles.first_key_value()?;
        let (mins, maxs) = self
            .tiles
            .keys()
            .fold((first, first), |(mins, maxs), &(x, y)| {
                (
                    (mins.0.min(x), mins.1.min(y)),
                    (maxs.0.max(x), maxs.1.max(y)),
                )
            });
        let columns = (maxs.0 - mins.0 + 1) as usize;
        let rows = (maxs.1 - mins.1 + 1) as usize;
        let mut pixels = vec![0; columns * rows * HALF * HALF * 4];
        for &(x, y) in self.tiles.keys() {
            let tile = self.pixels((x, y), (1, 1));
            let start = ((y - mins.1) as usize * HALF * columns + (x - mins.0) as usize) * HALF * 4;
            for (i, pixel) in tile.chunks_exact(4).enumerate() {
                let (x, y) = (i % TILE as usize / 2, i / TILE as usize / 2);
                let at = start + (y * columns * HALF + x) * 4;
                for (sum, channel) in pixels[at..at + 4].iter_mut().zip(pixel) {
                    *sum += u16::from(*channel);
                }
            }
        }
        let corner = |(x, y): TileIndex| {
            self.origin + Vector2::new(f64::from(x), f64::from(y)) * (f64::from(TILE) / self.scale)
        };
        Some(PaintedImage {
            bounds: Aabb::new(corner(mins), corner((maxs.0 + 1, maxs.1 + 1))),
            width: (columns * HALF) as u32,
            height: (rows * HALF) as u32,
            pixels: pixels
                .into_iter()
                .map(|sum| ((sum + 2) / 4) as u8)
                .collect(),
        })
    }

    fn sample(&self, pos: Vector2, pressure: f64, distance: f64) -> Sample {
        let width = self
            .options
            .pressure_curve
            .apply(self.options.stroke_width, pressure);
        Sample {
            pos,
            pressure,
            // Thinner tips would fall between the pixels.
            radius: ((width * 0.5 * self.scale) as f32).max(0.7),
            distance,
        }
    }

    fn line_to(&mut self, pos: Vector2, pressure: f64) {
        let start = self.last;
        let delta = pos - start.pos;
        let length = delta.length();
        if length <= 0. {
            return;
        }
        let direction = delta / length;
        let end = self.sample(pos, pressure, start.distance + length);
        match self.direction {
            None => self.paint_cap(start, -direction, false),
            Some(before) => self.paint_join(start, before, direction),
        }

        let pixels = (length * self.scale) as f32;
        let dir = [direction.x as f32, direction.y as f32];
        self.stamp(start, end, false, |x, y| {
            let along = (x * dir[0] + y * dir[1]) / pixels;
            if !(0. ..=1.).contains(&along) {
                return None;
            }
            let side = (x * dir[1] - y * dir[0]) / lerp(start.radius, end.radius, along);
            Some(Contact {
                offset: side.abs(),
                side,
                along,
            })
        });
        self.last = end;
        self.direction = Some(direction);
    }

    /// Fills the wedge that opens on the outside of a turn.
    fn paint_join(&mut self, at: Sample, before: Vector2, after: Vector2) {
        let outside = before - after;
        let side = if outside.x * before.y - outside.y * before.x < 0. {
            -1.
        } else {
            1.
        };
        let [before, after] = [before, after].map(|d| [d.x as f32, d.y as f32]);
        self.stamp(at, at, false, |x, y| {
            if x * before[0] + y * before[1] < 0. || x * after[0] + y * after[1] > 0. {
                return None;
            }
            let offset = (x * x + y * y).sqrt() / at.radius;
            Some(Contact {
                offset,
                side: offset * side,
                along: 0.,
            })
        });
    }

    /// Paints the half of the round tip that `outward` points to.
    fn paint_cap(&mut self, at: Sample, outward: Vector2, is_end: bool) {
        let out = [outward.x as f32, outward.y as f32];
        // Seen from the start of the stroke, its sides are swapped.
        let side = if is_end { 1. } else { -1. };
        self.stamp(at, at, is_end, |x, y| {
            (x * out[0] + y * out[1] >= 0.).then(|| Contact {
                offset: (x * x + y * y).sqrt() / at.radius,
                side: (x * out[1] - y * out[0]) * side / at.radius,
                along: 0.,
            })
        });
    }

    fn paint_end(&mut self) {
        match self.direction {
            Some(direction) => self.paint_cap(self.last, direction, true),
            None => {
                let at = self.last;
                self.stamp(at, at, true, |x, y| {
                    Some(Contact {
                        offset: (x * x + y * y).sqrt() / at.radius,
                        side: y / at.radius,
                        along: 0.,
                    })
                });
            }
        }
    }

    /// Presses color on all pixels that `contact` finds below the tip between two samples.
    /// It is given the position relative to the first sample in pixels.
    fn stamp(
        &mut self,
        start: Sample,
        end: Sample,
        is_end: bool,
        contact: impl Fn(f32, f32) -> Option<Contact>,
    ) {
        let radius = f64::from(start.radius.max(end.radius));
        let [from, to] = [start, end].map(|s| (s.pos - self.origin) * self.scale);
        let mins = (from.min(to) - Vector2::splat(radius)).floor();
        let maxs = (from.max(to) + Vector2::splat(radius)).ceil();
        let (left, top) = (mins.x as i32, mins.y as i32);
        let (right, bottom) = (maxs.x as i32, maxs.y as i32);
        let mark = self.options.medium.mark();
        let pass_length = self.options.stroke_width as f32 * 1.5;

        for ty in top.div_euclid(TILE)..=bottom.div_euclid(TILE) {
            for tx in left.div_euclid(TILE)..=right.div_euclid(TILE) {
                let (x0, y0) = (tx * TILE, ty * TILE);
                if self.region.is_some_and(|region| {
                    let to_doc = |v: i32, origin: f64| origin + f64::from(v) / self.scale;
                    to_doc(x0, self.origin.x) > region.maxs.x
                        || to_doc(x0 + TILE, self.origin.x) < region.mins.x
                        || to_doc(y0, self.origin.y) > region.maxs.y
                        || to_doc(y0 + TILE, self.origin.y) < region.mins.y
                }) {
                    continue;
                }
                let area = Area {
                    mins: (left.max(x0) - x0, top.max(y0) - y0),
                    maxs: (right.min(x0 + TILE) - x0, bottom.min(y0 + TILE) - y0),
                };
                let mut pressed = false;
                let mut tile = self.tiles.get_mut(&(tx, ty));
                for y in y0 + area.mins.1..y0 + area.maxs.1 {
                    let dy = (f64::from(y) + 0.5 - from.y) as f32;
                    for x in x0 + area.mins.0..x0 + area.maxs.0 {
                        let dx = (f64::from(x) + 0.5 - from.x) as f32;
                        let Some(contact) = contact(dx, dy).filter(|c| c.offset < 1.) else {
                            continue;
                        };
                        let distance =
                            lerp(start.distance as f32, end.distance as f32, contact.along);
                        let pressure =
                            lerp(start.pressure as f32, end.pressure as f32, contact.along);
                        let radius =
                            lerp(start.radius, end.radius, contact.along) / self.scale as f32;
                        let load = load(&mark, &self.options, &contact, radius, pressure, distance);

                        // The borrow checker does not allow to insert the tile in the match.
                        if tile.is_none() {
                            self.tiles.insert((tx, ty), Tile::new());
                            tile = self.tiles.get_mut(&(tx, ty));
                        }
                        let Some(tile) = tile.as_mut() else {
                            continue;
                        };
                        pressed = true;
                        let i = ((y - y0) * TILE + x - x0) as usize;
                        let deposit = &mut tile.deposits[i];
                        if is_end {
                            self.below_end.push(((tx, ty), i, *deposit));
                        }
                        deposit.press(load, distance, pass_length, mark.build_up);
                    }
                }
                if pressed && let Some(tile) = tile {
                    tile.mark_changed(area);
                }
            }
        }
    }

    /// The image of the tiles from `first` up to but without `end`.
    fn image(&self, first: TileIndex, end: TileIndex, pixels: Vec<u8>) -> PaintedImage {
        let (columns, rows) = (end.0 - first.0, end.1 - first.1);
        let corner = |(x, y): TileIndex| {
            self.origin + Vector2::new(f64::from(x), f64::from(y)) * (f64::from(TILE) / self.scale)
        };
        PaintedImage {
            bounds: Aabb::new(corner(first), corner(end)),
            width: (columns * TILE) as u32,
            height: (rows * TILE) as u32,
            pixels,
        }
    }

    fn pixels(&self, first: TileIndex, (columns, rows): (i32, i32)) -> Vec<u8> {
        let shading = Shading::for_stroke(&self.options, self.origin, self.scale);
        let width = (columns * TILE) as usize;
        let mut pixels = vec![0; width * (rows * TILE) as usize * 4];
        let range = (first.0, i32::MIN)..(first.0 + columns, i32::MIN);
        for (&(tx, ty), tile) in self.tiles.range(range) {
            if !(first.1..first.1 + rows).contains(&ty) {
                continue;
            }
            for (i, deposit) in tile.deposits.iter().enumerate() {
                if deposit.is_blank() {
                    continue;
                }
                let (x, y) = (i as i32 % TILE, i as i32 / TILE);
                let at = (((ty - first.1) * TILE + y) as usize * width
                    + ((tx - first.0) * TILE + x) as usize)
                    * 4;
                pixels[at..at + 4].copy_from_slice(&shading.pixel((tx, ty), i, deposit));
            }
        }
        pixels
    }
}

/// Turns the deposits of a stroke into colors.
pub(super) struct Shading<'a> {
    options: &'a TexturedOptions,
    wash: Option<DryWash>,
    screen_contrast: f32,
    mark: Mark,
    color: Color,
    origin: Vector2,
    scale: f64,
}

impl<'a> Shading<'a> {
    pub(super) fn new(options: &'a TexturedOptions, origin: Vector2, scale: f64) -> Self {
        Self {
            options,
            screen_contrast: 1.,
            wash: (options.medium == Medium::Watercolor).then(|| DryWash::new(options)),
            mark: options.medium.mark(),
            color: options.stroke_color.unwrap_or(Color::TRANSPARENT),
            origin,
            scale,
        }
    }

    fn for_stroke(options: &'a TexturedOptions, origin: Vector2, scale: f64) -> Self {
        let mut shading = Self::new(options, origin, scale);
        if options.medium == Medium::Halftone {
            // A narrow line can run entirely between two rows of dots. Blend
            // towards mean ink coverage without moving the screen or changing fills.
            let cells = (options.stroke_width / options.clamped_dot_spacing()) as f32;
            shading.screen_contrast = smoothstep(0.35, 1.6, cells);
        }
        shading
    }

    /// The premultiplied RGBA of the pixel `i` of a tile.
    fn pixel(&self, tile: TileIndex, i: usize, deposit: &Deposit) -> [u8; 4] {
        if deposit.is_blank() {
            return [0; 4];
        }
        let to_doc = |tile: i32, v: i32, origin: f64| {
            (origin + (f64::from(tile * TILE + v) + 0.5) / self.scale) as f32
        };
        self.color_at(
            deposit,
            to_doc(tile.0, i as i32 % TILE, self.origin.x),
            to_doc(tile.1, i as i32 / TILE, self.origin.y),
            1.,
        )
    }

    /// The premultiplied RGBA at a document position of which `coverage` is painted.
    fn color_at(&self, deposit: &Deposit, x: f32, y: f32, coverage: f32) -> [u8; 4] {
        let size = self.mark.grain_size * self.options.clamped_grain() as f32;
        let height = match self.mark.texture {
            Texture::Paper | Texture::Coat { .. } => {
                // Else every stroke would leave the same gaps, however often one paints over them.
                let seed = self.options.seed.unwrap_or_default();
                let shift = |bits: u64| (bits % 1021) as f32;
                paper(x / size + shift(seed), y / size + shift(seed >> 32))
            }
            Texture::Halftone | Texture::Grain => 0.,
        };
        let alpha = self.alpha(deposit, x, y, size, height) * coverage * self.color.a as f32;
        let relief = (height - 0.5) * 2. * self.mark.relief;
        self.premultiplied(alpha, relief)
    }

    /// The color of the stroke, lighter with positive `relief` and darker with a negative one.
    fn premultiplied(&self, alpha: f32, relief: f32) -> [u8; 4] {
        let tint = |channel: f64| {
            let channel = channel as f32;
            channel + relief * if relief > 0. { 1. - channel } else { channel }
        };
        let Color { r, g, b, .. } = self.color;
        [tint(r), tint(g), tint(b), 1.].map(|channel| (channel * alpha * 255.).round() as u8)
    }

    /// Whether the original outline is preserved.
    fn keeps_outline(&self) -> bool {
        matches!(
            self.options.medium,
            Medium::Dots | Medium::Watercolor | Medium::Airbrush
        )
    }

    /// The premultiplied RGBA of a pixel, counted from the origin, in an evenly filled area.
    pub(super) fn fill(&self, x: i32, y: i32, coverage: f32) -> [u8; 4] {
        let to_doc = |v: i32, origin: f64| (origin + (f64::from(v) + 0.5) / self.scale) as f32;
        let (x, y) = (to_doc(x, self.origin.x), to_doc(y, self.origin.y));
        if let Some(wash) = &self.wash {
            return wash.pixel(x, y, coverage);
        }
        if self.keeps_outline() {
            return self.premultiplied(coverage * self.color.a as f32, 0.);
        }
        let current = match self.options.medium {
            Medium::Halftone => 0.5,
            _ => {
                // As if hatched by hand, so not quite straight and not everywhere as strong.
                let radius = (self.options.stroke_width as f32 * 0.5).max(2.);
                let across = y * 0.8 + x * 0.6 + noise(x / 90., y / 90., 5) * 30.;
                let contact = Contact {
                    offset: 0.,
                    side: across / radius,
                    along: 0.,
                };
                let distance = x * 0.8 - y * 0.6;
                let load = load(&self.mark, self.options, &contact, radius, 1., distance);
                let hatching = equalize(noise(distance / 30., across / 2.5, 6));
                let gaps = 1. - filled_gaps(self.options, 1.);
                load + (0.4 - hatching) * self.mark.unevenness * 0.5 * gaps
            }
        };
        let deposit = Deposit {
            current,
            ..Default::default()
        };
        self.color_at(&deposit, x, y, coverage)
    }

    /// Where the outline of a filled area is instead of at the given document position.
    pub(super) fn roughen(&self, x: f64, y: f64) -> (f64, f64) {
        let reach = match self.mark.texture {
            Texture::Paper => self.mark.grain * self.mark.grain_size,
            Texture::Coat { bite, .. } => bite * 0.4,
            Texture::Halftone | Texture::Grain => return (x, y),
        } * self.options.clamped_grain() as f32;
        if self.keeps_outline() {
            return (x, y);
        }
        let shift = |seed| f64::from((noise(x as f32 * 0.7, y as f32 * 0.7, seed) - 0.5) * reach);
        (x + shift(8), y + shift(9))
    }

    fn alpha(&self, deposit: &Deposit, x: f32, y: f32, size: f32, height: f32) -> f32 {
        let (mark, options, scale) = (&self.mark, self.options, self.scale as f32);
        let load = 1. - (1. - deposit.earlier) * (1. - deposit.current);
        let intensity = options.clamped_intensity() as f32;
        match mark.texture {
            Texture::Paper => {
                let load = load * intensity;
                let covered = threshold(load, height, mark.softness);
                (lerp(load.min(1.), covered, mark.grain) * mark.opacity).clamp(0., 1.)
            }
            Texture::Halftone => {
                let spacing = options.clamped_dot_spacing() as f32;
                let tone = load.powf(1.4) * intensity;
                let wear = ((options.clamped_grain() as f32 - 1.) * 0.5).max(0.);
                let dots = pattern::printed_dots(tone, spacing, x, y, scale, wear);
                lerp(tone.clamp(0., 1.), dots, self.screen_contrast)
            }
            Texture::Grain => {
                // Clouds and a thin haze keep large areas from looking printed.
                let cloud = noise(x / 14., y / 14., 4);
                let tone = (load * intensity * lerp(0.7, 1.1, cloud)).min(1.);
                lerp(pattern::stipple(tone, size, x, y, scale), tone, 0.3)
            }
            Texture::Coat { depth, bite, .. } => {
                // Thin strokes would be bitten through.
                let bite = bite * (options.stroke_width as f32 / 5.).min(1.) / intensity;
                let bitten = height.powi(3) * bite;
                // The relief is steeper than the edge of the stroke.
                let softness = (1. + (bite / size).powi(2)).sqrt();
                ((load * depth - bitten) * scale / softness).clamp(0., 1.)
            }
        }
    }
}

/// Pixels per document unit to paint with. Whole multiples of the scale of the device keep the
/// pixels aligned with those of it.
pub(super) fn painting_scale(medium: Medium, image_scale: f64) -> f64 {
    let multiple = (SCALE_MIN / image_scale).ceil().max(1.);
    match medium.mark().texture {
        Texture::Paper => image_scale * multiple,
        // Skipping pixels of a regular pattern when scaling down would show others.
        _ => image_scale * multiple.min(2.),
    }
}

/// Pixels per document unit for what is exported, within a budget.
pub fn export_scale(options: &TexturedOptions, device_scale: f64, bounds: Aabb) -> f64 {
    painting_scale(options.medium, device_scale)
        .max(EXPORT_SCALE_MIN)
        .min((EXPORT_PIXELS_MAX / bounds.volume().max(1.)).sqrt())
}

/// The positions the tip moves to along a segment.
fn tip_positions(start: Element, segment: &Segment, stroke_width: f64) -> Vec<Vector2> {
    // Long lines are split, as the pixels around their bounds are all visited.
    let step = (stroke_width * 0.5).max(4.);
    let mut points = vec![];
    let mut from = start.pos;
    for el in PenPath::new_w_segments(start, [*segment])
        .to_kurbo_flattened(0.1)
        .elements()
    {
        if let kurbo::PathEl::LineTo(to) = el {
            let to = Vector2::from_kurbo_point(*to);
            let steps = ((to - from).length() / step).ceil().clamp(1., 10_000.) as usize;
            points.extend((1..=steps).map(|i| from.lerp(to, i as f64 / steps as f64)));
            from = to;
        }
    }
    points
}

/// Distance the tip moves along the segments.
pub(super) fn painted_length(mut start: Element, segments: &[Segment], stroke_width: f64) -> f64 {
    let mut length = 0.;
    for segment in segments {
        let mut from = start.pos;
        for to in tip_positions(start, segment, stroke_width) {
            length += (to - from).length();
            from = to;
        }
        start = segment.end();
    }
    length
}

pub(super) fn draw(path: &PenPath, cx: &mut impl piet::RenderContext, options: &TexturedOptions) {
    let transform = cx.current_transform();
    let device_scale = transform.determinant().abs().sqrt();
    if options.stroke_color.is_none() || !device_scale.is_normal() {
        return;
    }
    let origin = Vector2::from_kurbo_point(transform.inverse() * kurbo::Point::ZERO);
    let scale = export_scale(
        options,
        device_scale,
        path.bounds().loosened(options.bounds_margin()),
    );
    if let Some(painted) = MediumPainter::export(path, options, origin, scale, None)
        && let Ok(image) = cx.make_image(
            painted.width as usize,
            painted.height as usize,
            &painted.pixels,
            piet::ImageFormat::RgbaPremul,
        )
    {
        cx.draw_image(
            &image,
            painted.bounds.to_kurbo_rect(),
            piet::InterpolationMode::Bilinear,
        );
    }
}

impl Deposit {
    fn is_blank(&self) -> bool {
        self.current <= 0. && self.earlier <= 0.
    }

    fn press(&mut self, load: f32, distance: f32, pass_length: f32, build_up: f32) {
        if !self.is_blank() {
            // Fades in, else the turns of a zigzag would leave a visible seam.
            let gap = distance - self.distance;
            let kept = self.current * smoothstep(pass_length, pass_length * 3., gap) * build_up;
            self.earlier = 1. - (1. - self.earlier) * (1. - kept);
            self.current -= kept;
        }
        // The strongest mark stays, so that the parts of a stroke blend at turns and crossings.
        self.current = self.current.max(load);
        self.distance = distance;
    }
}

/// How much of the gaps in the color is filled, from none with 0 to all with 1.
fn filled_gaps(options: &TexturedOptions, pressure: f32) -> f32 {
    let pressed = if options.press_to_fill {
        smoothstep(0.35, 0.85, pressure)
    } else {
        0.
    };
    pressed.max(options.fill_gaps.clamp(0., 1.) as f32)
}

/// The color pressed on by the tip alone, without the relief of the paper.
/// The radius is in document units.
fn load(
    mark: &Mark,
    options: &TexturedOptions,
    contact: &Contact,
    radius: f32,
    pressure: f32,
    distance: f32,
) -> f32 {
    if matches!(mark.texture, Texture::Halftone) {
        // Match a bucket fill at full pressure without flooding the dot screen.
        let edge = 1. - smoothstep(mark.hardness, 1., contact.offset);
        return 0.5 * edge * lerp(mark.light_touch, 1., pressure.clamp(0., 1.).sqrt());
    }
    let seed = options.seed.unwrap_or_default() as u32;
    let filled = filled_gaps(options, pressure);
    if let Texture::Coat { depth, dryness, .. } = mark.texture {
        let thickness = (radius / depth).min(1.);
        let mut load = ((1. - contact.offset) * radius / depth).min(1.);
        if dryness > 0. {
            let streaks = noise(distance / 16., contact.side * radius * 1.3, seed);
            let lift = (1. - smoothstep(0., 0.55, pressure)) * (1. - filled);
            load -= lift * lerp(0.4, 1., streaks) * dryness / depth * thickness;
        }
        return load.max(0.);
    }
    let profile = 1. - smoothstep(mark.hardness, 1., contact.offset);
    let mut load = profile * lerp(mark.light_touch, 1., pressure.clamp(0., 1.));
    if mark.unevenness > 0. {
        load *= 1. - mark.unevenness * noise(distance / 14., contact.side * 0.7, seed);
    }
    if mark.bristles > 0. {
        let size = options.clamped_grain() as f32;
        let hairs = equalize(noise(
            distance / (18. * size),
            contact.side * 9. / size,
            seed ^ 0x5bd1,
        ));
        load = lerp(load, threshold(load, hairs, mark.softness), mark.bristles);
    }
    lerp(load, profile, filled)
}

/// Whether the color reaches down to the given height.
fn threshold(load: f32, height: f32, softness: f32) -> f32 {
    if load <= 0. {
        return 0.;
    }
    smoothstep(height - softness, height + softness, load * (1. + softness))
}

/// Height of the paper relief, about evenly distributed between 0 and 1.
#[inline]
pub(super) fn paper(x: f32, y: f32) -> f32 {
    // Turned against each other, the lattices of the noise don't show.
    let coarse = noise(x * 0.8 + y * 0.6, y * 0.8 - x * 0.6, 1);
    let fine = noise(x * 1.9 - y * 1.1, y * 1.9 + x * 1.1, 2);
    equalize(coarse * 0.6 + fine * 0.4)
}

/// Spreads out the values of summed noise, which gather in the middle.
#[inline]
fn equalize(v: f32) -> f32 {
    smoothstep(0.2, 0.8, v)
}

/// Smooth noise between 0 and 1 with features about one unit in size.
#[inline]
pub(super) fn noise(x: f32, y: f32, seed: u32) -> f32 {
    let ((x0, column), (y0, row)) = (floor(x), floor(y));
    let (tx, ty) = (smoothstep(0., 1., x - x0), smoothstep(0., 1., y - y0));
    let corner = |dx: i32, dy: i32| hash(column.wrapping_add(dx), row.wrapping_add(dy), seed);
    lerp(
        lerp(corner(0, 0), corner(1, 0), tx),
        lerp(corner(0, 1), corner(1, 1), tx),
        ty,
    )
}

/// Also as an integer, up to about four million. Conversions are slow in long loops.
#[inline]
pub(super) fn floor(v: f32) -> (f32, i32) {
    /// Adding this rounds to an integer, which the bits then end with.
    const ROUND: f32 = 12_582_912.;
    let whole = v + ROUND - ROUND;
    let whole = if whole > v { whole - 1. } else { whole };
    let bits = (whole + ROUND).to_bits();
    (whole, bits.wrapping_sub(ROUND.to_bits()) as i32)
}

#[inline]
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    hash_bits(x, y, seed) as f32 / u32::MAX as f32
}

#[inline]
pub(super) fn hash_bits(x: i32, y: i32, seed: u32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77)
        ^ seed.wrapping_mul(0xc2b2_ae3d);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    h ^ (h >> 15)
}

#[inline]
pub(super) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
pub(super) fn smoothstep(low: f32, high: f32, v: f32) -> f32 {
    let t = ((v - low) / (high - low)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watercolor_fill_is_translucent_and_respects_the_paper_and_water_setting() {
        let sample = |water| {
            let options = TexturedOptions {
                medium: Medium::Watercolor,
                water,
                stroke_color: Some(Color::new(0.2, 0.4, 0.8, 1.)),
                ..Default::default()
            };
            let shade = Shading::new(&options, Vector2::ZERO, 1.);
            (0..100)
                .map(|x| {
                    let [r, g, b, a] = shade.fill(x, 20, 1.);
                    assert!(r < g && g < b && b <= a && a < 255);
                    assert!(shade.fill(x, 20, 0.5)[3].abs_diff(a / 2) <= 1);
                    a
                })
                .collect::<Vec<_>>()
        };
        let light = sample(2.);
        let dark = sample(0.5);
        assert!(light.iter().zip(&dark).all(|(a, b)| a < b));
        assert!(light.iter().max().unwrap() - light.iter().min().unwrap() > 25);
        assert_eq!(light, sample(2.));
    }

    #[test]
    fn halftone_width_preserves_the_screen_and_fine_lines_stay_visible() {
        let row = |width: f64| {
            let options = TexturedOptions {
                medium: Medium::Halftone,
                stroke_width: width,
                ..Default::default()
            };
            let shading = Shading::for_stroke(&options, Vector2::ZERO, 3.);
            let tip = Contact {
                offset: 0.,
                side: 0.,
                along: 0.,
            };
            let amount = load(&shading.mark, &options, &tip, width as f32 * 0.5, 1., 0.);
            let mut ink = Deposit::default();
            for distance in [0., 500.] {
                ink.press(amount, distance, 10., shading.mark.build_up);
            }
            (0..TILE)
                .map(|x| {
                    let alpha = shading.pixel((0, 0), x as usize, &ink)[3];
                    if width >= 8. {
                        assert_eq!(alpha, shading.fill(x, 0, 1.)[3]);
                    }
                    alpha
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(row(8.), row(80.));
        assert!(row(80.).contains(&0));
        assert!(row(2.).iter().all(|&a| a > 0));
    }

    /// The part of the paper left bare in the middle of strokes painted over each other.
    fn bare(options: &TexturedOptions, pressure: f64, passes: u64) -> f64 {
        let mut left = vec![1.; 400 * 14];
        for seed in 1..=passes {
            let options = TexturedOptions {
                stroke_width: 30.,
                pressure_curve: crate::style::PressureCurve::Const,
                seed: Some(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)),
                ..options.clone()
            };
            let start = Element::new(Vector2::new(-20., 0.), pressure);
            let mut painter = MediumPainter::new(start, &options, Vector2::ZERO, 1., None);
            painter.append(&[Segment::LineTo {
                end: Element::new(Vector2::new(420., 0.), pressure),
            }]);
            for image in painter.images() {
                let scale = f64::from(image.width) / image.bounds.extents().x;
                for (i, left) in left.iter_mut().enumerate() {
                    let pos = Vector2::new((i % 400) as f64, (i / 400) as f64 - 7.);
                    let pixel = (pos - image.bounds.mins) * scale;
                    if pixel.min_element() >= 0.
                        && pixel.x < f64::from(image.width)
                        && pixel.y < f64::from(image.height)
                    {
                        let i = pixel.y as usize * image.width as usize + pixel.x as usize;
                        *left *= 1. - f64::from(image.pixels[i * 4 + 3]) / 255.;
                    }
                }
            }
        }
        left.iter().sum::<f64>() / left.len() as f64
    }

    #[test]
    fn gaps_are_filled_by_painting_over_them_pressing_harder_or_an_option() {
        for medium in [
            Medium::Crayon,
            Medium::Pastel,
            Medium::Charcoal,
            Medium::DryBrush,
        ] {
            let options = TexturedOptions {
                medium,
                ..Default::default()
            };
            let press_to_fill = TexturedOptions {
                press_to_fill: true,
                ..options.clone()
            };
            let filled = TexturedOptions {
                fill_gaps: 1.,
                ..options.clone()
            };
            assert!(bare(&options, 0.5, 1) > 0.2, "{medium:?}");
            assert!(bare(&options, 0.5, 5) < 0.02, "{medium:?}");
            assert!(bare(&press_to_fill, 0.3, 1) > 0.3, "{medium:?}");
            assert!(bare(&press_to_fill, 0.9, 1) < 0.15, "{medium:?}");
            assert!(bare(&filled, 0.5, 1) < 0.15, "{medium:?}");
        }
    }

    #[test]
    fn a_stroke_painted_bit_by_bit_looks_like_the_finished_one() {
        let segments = (1..60)
            .map(|i| {
                let t = f64::from(i) * 0.3;
                Segment::LineTo {
                    end: Element::new(Vector2::new(t * 8., (t * 2.).sin() * 40.), 0.6),
                }
            })
            .collect::<Vec<_>>();
        let start = Element::new(Vector2::ZERO, 0.6);
        let options = TexturedOptions {
            medium: Medium::DryBrush,
            stroke_width: 18.,
            stroke_color: Some(Color::BLACK),
            ..Default::default()
        };
        let painter = || MediumPainter::new(start, &options, Vector2::ZERO, 2., None);

        let mut whole = painter();
        whole.append(&segments);
        let mut parts = painter();
        let mut shown = BTreeMap::new();
        for chunk in segments.chunks(3) {
            parts.append(chunk);
            shown.extend(parts.take_changed());
        }

        for (whole, parts) in whole.images().iter().zip(parts.images()) {
            assert_eq!(whole.bounds, parts.bounds);
            assert!(whole.pixels == parts.pixels);
        }
        assert_eq!(shown.len(), whole.tiles.len());
        for (index, tile) in shown {
            assert!(tile.pixels == whole.pixels(index, (1, 1)), "{index:?}");
        }
    }

    #[test]
    fn what_is_left_after_erasing_the_start_keeps_its_texture() {
        const CUT: usize = 23;
        let segments = (1..60)
            .map(|i| {
                let t = f64::from(i) * 0.3;
                let pos = Vector2::new(t * 16., (t * 1.3).sin() * 30.);
                Segment::LineTo {
                    end: Element::new(pos, 0.2 + 0.7 * t.sin().abs()),
                }
            })
            .collect::<Vec<_>>();
        let start = Element::new(Vector2::ZERO, 0.6);
        for medium in [
            Medium::Halftone,
            Medium::Gouache,
            Medium::Grain,
            Medium::DryInk,
            Medium::Pastel,
            Medium::Crayon,
            Medium::DryBrush,
        ] {
            let options = TexturedOptions {
                medium,
                stroke_width: 18.,
                seed: Some(3),
                ..Default::default()
            };
            let pixels = |start, options: &TexturedOptions, segments: &[Segment]| {
                let mut painter = MediumPainter::new(start, options, Vector2::ZERO, 2., None);
                painter.append(segments);
                painter.pixels((0, -2), (6, 4))
            };
            let mut rest = options.clone();
            rest.skip(start, &segments[..CUT]);
            let cut = segments[CUT - 1].end();
            let whole = pixels(start, &options, &segments);
            let rest = pixels(cut, &rest, &segments[CUT..]);

            let from = ((cut.pos.x + 20.) * 2.) as usize;
            let mut inked = 0;
            for (whole, rest) in whole.chunks(6 * 128 * 4).zip(rest.chunks(6 * 128 * 4)) {
                for (whole, rest) in whole[from * 4..].iter().zip(&rest[from * 4..]) {
                    assert!(whole.abs_diff(*rest) <= 2, "{medium:?}: {whole} {rest}");
                    inked += usize::from(*rest > 0);
                }
            }
            assert!(inked > 1000, "{medium:?}: {inked}");
        }
    }
}
