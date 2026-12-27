//! Watercolor: water flows over the paper, carries pigment along and leaves it where it dries.
//!
//! Time is counted in steps instead of seconds, so that the same strokes always give the same picture.

// Modules
mod batch;
mod render;
pub(super) use render::DryWash;

// Imports
use super::TexturedOptions;
use super::medium::{lerp, noise, smoothstep};
use crate::PenPath;
use crate::ext::Vector2Ext;
use crate::penpath::{Element, Segment};
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;

/// Edge length of the tiles in cells. A cell is one document unit wide.
const TILE: usize = 64;
/// Tiles with one more cell on each side.
const PADDED: usize = TILE + 2;
/// Rows are worked on in groups of this many cells. Loops of a fixed length are a lot faster.
const GROUP: usize = 16;
/// With fewer wet cells a single thread is faster.
const PARALLEL_MIN: usize = 8000;

/// Part of a difference in water that flows to the next cell in a step. Below 0.25 to be stable.
const FLOW: f32 = 0.155;
/// How fast pigment spreads in resting water.
const DIFFUSION: f32 = 0.08;
/// Water that evaporates in a step.
const EVAPORATION: f32 = 0.003;
/// How much faster water evaporates for each dry side, which pulls pigment to the edges.
const EDGE_EVAPORATION: f32 = 6.;
/// Part of the pigment that sinks onto the paper in a step.
const SETTLING: f32 = 0.008;
/// Part of the dry pigment that dissolves again in a step.
const LIFTING: f32 = 0.018;
/// Below this height the water stops carrying pigment.
const DAMP: f32 = 0.3;
/// From this height on the water moves freely, thin films hardly move.
const DEEP: f32 = 0.6;
/// How much water dry paper keeps out. Water that flows over it shows the cells at its edge.
const GRIP: f32 = 8.;
/// Paper with more than one part in this of water lets more in freely.
const WETTED: f32 = 3.;
/// Less water than this is none.
const DRY: f32 = 0.004;
/// The width of the edge of the brush. The cells show when it is narrower.
const SOFTNESS: f32 = 3.5;
/// How far the outline of a stroke strays, as the paper is uneven.
const FRINGE: f32 = 2.5;
/// How much a sponge takes up, one pass leaves about a seventh.
const ABSORPTION: f32 = 2.;
/// The way the brush moves between two steps.
const STEP_LENGTH: f64 = 14.;
/// Everything is dry after this many steps.
const STEPS_MAX: u16 = 900;

/// Optical density of red, green and blue, and the amount of pigment.
const CHANNELS: usize = 4;
type Pigment = [f32; CHANNELS];
type TileIndex = (i32, i32);

/// The parts are only copied when they change while there is another clone.
#[derive(Debug, Clone)]
struct Tile {
    paper: Arc<Paper>,
    rows: Arc<[CellRow]>,
}

/// The unevenness of the paper, which only depends on the place.
#[derive(Debug)]
struct Paper {
    /// The water needed to flow onto a dry cell, for the padded tile.
    grip: Vec<f32>,
    /// How much color the brush leaves.
    load: Vec<f32>,
    /// How far the paint gets beyond the brush, between -1 and 1.
    fringe: Vec<f32>,
}

/// The cells of a row, with everything close together in memory.
#[derive(Debug, Clone)]
struct CellRow {
    water: [f32; TILE],
    /// How far each cell was ever covered by water.
    area: [f32; TILE],
    /// Coverage of cuts, independent of how often the eraser crossed the same point.
    cut: Option<Box<[f32; TILE]>>,
    floating: [[f32; TILE]; CHANNELS],
    settled: [[f32; TILE]; CHANNELS],
    /// The part that has water.
    wet: Span,
}

/// The first cell and the one after the last.
#[derive(Debug, Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
}

/// The cells next to a tile before a step: left, right, above and below.
#[derive(Debug, Clone)]
struct Halo {
    water: [[f32; TILE]; 4],
    /// Arbitrary where it is dry.
    floating: [[[f32; TILE]; CHANNELS]; 4],
}

/// A padded row before a step.
#[derive(Debug)]
struct Row {
    water: [f32; PADDED],
    /// The water that keeps more from flowing in, on dry paper its grip.
    hold: [f32; PADDED],
    /// How easily the water moves.
    mobility: [f32; PADDED],
    /// One where there is no water, falls to zero as the paper gets wet.
    dry: [f32; PADDED],
    /// Pigment per water. Arbitrary where it is dry.
    strength: [[f32; PADDED]; CHANNELS],
}

/// What passes between the cells and the ones after them in a step.
#[derive(Debug)]
struct Exchange {
    /// How much more water goes forth than back.
    flow: [f32; PADDED],
    /// The water whose pigment goes forth and back.
    forth: [f32; PADDED],
    back: [f32; PADDED],
}

/// Memory for the steps, kept because allocating it takes longer than the simulation.
#[derive(Debug, Default)]
struct Scratch(Vec<Halo>);

impl Clone for Scratch {
    fn clone(&self) -> Self {
        Self::default()
    }
}

/// Calls the function for the groups in a span with their number of cells as a constant.
macro_rules! with_cells {
    ($span:expr, $function:ident($($args:expr),*)) => {
        match $span.len() / GROUP {
            0 => {}
            1 => $function::<16>($span.start, $($args),*),
            2 => $function::<32>($span.start, $($args),*),
            3 => $function::<48>($span.start, $($args),*),
            _ => $function::<TILE>($span.start, $($args),*),
        }
    };
}

/// A sheet of paper with watercolor on it. Cloning it is cheap.
#[derive(Debug, Clone, Default)]
pub struct Wash {
    tiles: BTreeMap<TileIndex, Arc<Tile>>,
    /// Sorted.
    wet: Vec<TileIndex>,
    n_wet_cells: usize,
    /// Steps since the last touch of a brush.
    rest: u16,
    scratch: Scratch,
}

/// A brush on its way over the paper.
#[derive(Debug, Clone)]
pub struct WetBrush {
    options: TexturedOptions,
    pigment: Pigment,
    last: Element,
    /// Distance until the brush touches the paper again.
    until_touch: f64,
    /// Distance until the next step.
    until_step: f64,
}

/// What a brush does on its way.
#[derive(Debug)]
enum Event {
    /// Press onto the paper. The share is the part of a whole pass over a spot.
    Touch {
        pos: Vector2,
        radius: f64,
        share: f64,
    },
    Step,
}

/// A part of the paper that can be compared to find out if it has changed.
#[derive(Debug, Clone)]
pub struct WashTile(Arc<Tile>);

impl PartialEq for WashTile {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

fn brush_pigment(options: &TexturedOptions) -> Pigment {
    options.stroke_color.map_or([0.; 4], |color| {
        let amount = (options.clamped_intensity() * color.a) as f32 * 0.8;
        let density = |c: f64| -(c.clamp(0.03, 1.) as f32).ln() * amount;
        [density(color.r), density(color.g), density(color.b), amount]
    })
}

impl TexturedOptions {
    /// Water that evaporates in each step while the stroke is painted.
    fn evaporation(&self) -> f32 {
        if self.stays_wet { 0. } else { EVAPORATION }
    }
}

impl WetBrush {
    fn new(start: Element, options: &TexturedOptions) -> Self {
        Self {
            options: options.clone(),
            pigment: brush_pigment(options),
            last: start,
            until_touch: 0.,
            until_step: STEP_LENGTH,
        }
    }

    fn first_touch(&self) -> Event {
        Event::Touch {
            pos: self.last.pos,
            radius: self.radius(self.last.pressure),
            share: 0.5,
        }
    }

    /// Move the brush on.
    fn follow(&mut self, segments: &[Segment]) -> Vec<Event> {
        let mut events = vec![];
        for seg in segments {
            let (start, end) = (self.last, seg.end());
            let points: Vec<Vector2> = PenPath::new_w_segments(start, [*seg])
                .to_kurbo_flattened(0.1)
                .elements()
                .iter()
                .filter_map(|el| match el {
                    kurbo::PathEl::LineTo(to) => Some(Vector2::from_kurbo_point(*to)),
                    _ => None,
                })
                .collect();
            let n = points.len() as f64;
            let mut from = start.pos;
            for (i, to) in points.into_iter().enumerate() {
                let length = (to - from).length();
                let mut done = 0.;
                while length > done {
                    let way = self.until_touch.min(self.until_step).min(length - done);
                    done += way;
                    self.until_touch -= way;
                    self.until_step -= way;
                    if self.until_touch <= 1e-9 {
                        let along = (i as f64 + done / length) / n;
                        let pressure = start.pressure + (end.pressure - start.pressure) * along;
                        let radius = self.radius(pressure);
                        let spacing = (radius * 0.25).max(0.5);
                        events.push(Event::Touch {
                            pos: from.lerp(to, done / length),
                            radius,
                            share: spacing / (radius * 2.),
                        });
                        self.until_touch = spacing;
                    }
                    if self.until_step <= 1e-9 {
                        events.push(Event::Step);
                        self.until_step = STEP_LENGTH;
                    }
                }
                from = to;
            }
            self.last = end;
        }
        events
    }

    fn radius(&self, pressure: f64) -> f64 {
        let options = &self.options;
        (options.pressure_curve.apply(options.stroke_width, pressure) * 0.5).max(0.7)
    }
}

impl Span {
    const EMPTY: Self = Self {
        start: PADDED,
        end: 0,
    };

    const ROW: Self = Self {
        start: 0,
        end: TILE,
    };

    fn is_empty(self) -> bool {
        self.start >= self.end
    }

    fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }

    fn merged(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    /// With the cells next to it.
    fn widened(self) -> Self {
        if self.start > self.end {
            return Self::EMPTY;
        }
        Self {
            start: self.start.saturating_sub(1),
            end: (self.end + 1).min(TILE),
        }
    }

    /// Made longer to consist of whole groups.
    fn grouped(self) -> Self {
        if self.is_empty() {
            return Self::EMPTY;
        }
        let n = self.len().next_multiple_of(GROUP);
        let start = self.start.min(TILE - n);
        Self {
            start,
            end: start + n,
        }
    }

    /// Without the dry cells at its ends.
    fn trimmed(self, water: &[f32]) -> Self {
        let mut cells = self.start..self.end;
        let Some(start) = cells.find(|&x| water[x] > 0.) else {
            return Self::EMPTY;
        };
        let end = cells.rfind(|&x| water[x] > 0.).unwrap_or(start) + 1;
        Self { start, end }
    }
}

impl CellRow {
    const EMPTY: Self = Self {
        water: [0.; TILE],
        area: [0.; TILE],
        cut: None,
        floating: [[0.; TILE]; CHANNELS],
        settled: [[0.; TILE]; CHANNELS],
        wet: Span::EMPTY,
    };
}

impl Tile {
    fn new((tx, ty): TileIndex) -> Self {
        let first = (tx * TILE as i32, ty * TILE as i32);
        let coarse = noise_grid(first, PADDED, 5., 7);
        let fine = noise_grid(first, PADDED, 1.7, 8);
        let grip = coarse.iter().zip(&fine);
        let load = noise_grid(first, TILE, 19., 9);
        let wide = noise_grid(first, TILE, 13., 10);
        let narrow = noise_grid(first, TILE, 4., 11);
        let wide = wide.iter();
        let paper = Paper {
            grip: grip.map(|(c, f)| 0.35 + 0.5 * c + 0.25 * f).collect(),
            // A brush never holds the same amount of color everywhere.
            load: load.iter().map(|v| 0.75 + 0.5 * v).collect(),
            fringe: wide
                .zip(&narrow)
                .map(|(w, n)| 1.3 * w + 0.7 * n - 1.)
                .collect(),
        };
        Self {
            paper: Arc::new(paper),
            rows: vec![CellRow::EMPTY; TILE].into(),
        }
    }
}

impl Wash {
    /// Paint a finished path.
    pub fn paint_path(&mut self, path: &PenPath, options: &TexturedOptions) {
        let mut brush = self.touch_down(path.start, options);
        self.paint(&mut brush, &path.segments);
    }

    /// Start a stroke.
    pub fn touch_down(&mut self, start: Element, options: &TexturedOptions) -> WetBrush {
        let brush = WetBrush::new(start, options);
        self.rest = 0;
        self.follow(&brush, &brush.first_touch());
        brush
    }

    /// Continue a stroke.
    pub fn paint(&mut self, brush: &mut WetBrush, segments: &[Segment]) {
        self.rest = 0;
        for event in brush.follow(segments) {
            self.follow(brush, &event);
        }
    }

    fn follow(&mut self, brush: &WetBrush, event: &Event) {
        match *event {
            Event::Touch { pos, radius, share } => self.touch(brush, pos, radius, share),
            Event::Step => self.step(brush.options.evaporation()),
        }
    }

    /// Whether there is still water anywhere.
    pub fn is_wet(&self) -> bool {
        !self.wet.is_empty()
    }

    /// All the water on the paper.
    pub fn water(&self) -> f32 {
        let rows = self.tiles.values().flat_map(|tile| tile.rows.iter());
        rows.flat_map(|row| row.water).sum()
    }

    /// The steps since the last stroke.
    pub fn rest(&self) -> u16 {
        self.rest
    }

    /// Dry until the last stroke is the given number of steps ago.
    pub fn dry_until(&mut self, rest: u16) {
        while self.is_wet() && self.rest < rest {
            self.dry_step();
        }
    }

    /// Dry for one step without a brush on the paper.
    pub fn dry_step(&mut self) {
        self.step(EVAPORATION);
        self.rest += 1;
        if self.rest >= STEPS_MAX {
            for index in std::mem::take(&mut self.wet) {
                if let Some(tile) = self.tiles.get_mut(&index) {
                    for row in Arc::make_mut(&mut Arc::make_mut(tile).rows) {
                        row.water.fill(0.);
                        row.wet = Span::EMPTY;
                        let floating = row.floating.as_flattened_mut().iter_mut();
                        for (settled, floating) in
                            row.settled.as_flattened_mut().iter_mut().zip(floating)
                        {
                            *settled += std::mem::take(floating);
                        }
                    }
                }
            }
        }
    }

    /// Whether there is still water on a tile.
    pub fn is_tile_wet(&self, index: (i32, i32)) -> bool {
        self.wet.binary_search(&index).is_ok()
    }

    /// The parts of the paper with paint on them.
    pub fn tiles(&self) -> impl Iterator<Item = (TileIndex, WashTile)> + '_ {
        self.tiles
            .iter()
            .map(|(&index, tile)| (index, WashTile(Arc::clone(tile))))
    }

    /// The bounds of a tile in document coordinates.
    pub fn tile_bounds((x, y): TileIndex) -> Aabb {
        let extent = TILE as f64;
        let mins = Vector2::new(f64::from(x), f64::from(y)) * extent;
        Aabb::new(mins, mins + Vector2::splat(extent))
    }

    /// Press water and color onto the paper.
    fn touch(&mut self, brush: &WetBrush, pos: Vector2, radius: f64, share: f64) {
        let water = brush.options.clamped_water() as f32;
        let share = share as f32;
        let (cx, cy, radius) = (pos.x as f32, pos.y as f32, radius as f32);
        let fringe = if brush.options.erases {
            0.
        } else {
            min(radius * 0.2, FRINGE)
        };
        let range = |c: f64| {
            let reach = f64::from(radius + SOFTNESS + fringe);
            ((c - reach).floor() as i32, (c + reach).ceil() as i32)
        };
        let ((left, right), (top, bottom)) = (range(pos.x), range(pos.y));
        let extent = TILE as i32;
        for ty in top.div_euclid(extent)..=(bottom - 1).div_euclid(extent) {
            for tx in left.div_euclid(extent)..=(right - 1).div_euclid(extent) {
                let index = (tx, ty);
                // Lifting paint from empty paper cannot wet it. A long eraser drag
                // across an empty page must not allocate a simulation for each tile.
                if (brush.options.erases || brush.options.sponge)
                    && !self.tiles.contains_key(&index)
                {
                    continue;
                }
                let tile = Arc::make_mut(
                    self.tiles
                        .entry(index)
                        .or_insert_with(|| Arc::new(Tile::new(index))),
                );
                if let Err(at) = self.wet.binary_search(&index) {
                    self.wet.insert(at, index);
                }
                let Paper {
                    load,
                    fringe: paper_fringe,
                    ..
                } = &*tile.paper;
                let rows = Arc::make_mut(&mut tile.rows);
                let corner = (tx * extent, ty * extent);
                let columns = Span {
                    start: (left.max(corner.0) - corner.0) as usize,
                    end: (right.min(corner.0 + extent) - corner.0) as usize,
                };
                for y in top.max(corner.1)..bottom.min(corner.1 + extent) {
                    let y_in_tile = (y - corner.1) as usize;
                    let row = &mut rows[y_in_tile];
                    row.wet = row.wet.merged(columns);
                    let span = columns.start..columns.end;

                    let mut covered = [0.; TILE];
                    let covered = &mut covered[..span.len()];
                    let first_x = (corner.0 + columns.start as i32) as f32;
                    let dy = y as f32 + 0.5 - cy;
                    let strays = &paper_fringe[y_in_tile * TILE..][span.clone()];
                    let softness = if brush.options.erases { 1. } else { SOFTNESS };
                    for (i, (covered, stray)) in covered.iter_mut().zip(strays).enumerate() {
                        let dx = first_x + i as f32 + 0.5 - cx;
                        let distance = (dx * dx + dy * dy).sqrt();
                        let radius = radius + stray * fringe;
                        *covered = min(max((radius - distance) / softness + 0.5, 0.), 1.);
                    }
                    if brush.options.erases {
                        // Keep the union of the dabs. Multiplying their opacities
                        // directly would make the cut wider when the pen slows down.
                        let cut = row.cut.get_or_insert_with(|| Box::new([0.; TILE]));
                        for (v, previous) in covered.iter_mut().zip(&mut cut[span.clone()]) {
                            let next = max(*previous, *v);
                            *v = (next - *previous) / max(1. - *previous, 1e-6);
                            *previous = next;
                        }
                    }
                    let take = |values: &mut [f32; TILE], part: f32| {
                        for (value, covered) in values[span.clone()].iter_mut().zip(&*covered) {
                            *value *= 1. - covered * part;
                        }
                    };
                    if brush.options.erases {
                        let paint = row.floating.iter_mut().chain(&mut row.settled);
                        for values in paint.chain([&mut row.water, &mut row.area]) {
                            take(values, 1.);
                        }
                        continue;
                    }
                    if brush.options.sponge {
                        take(&mut row.water, 1. - (-share * ABSORPTION).exp());
                        continue;
                    }
                    if let Some(cut) = &mut row.cut {
                        for (v, &covered) in cut[span.clone()].iter_mut().zip(&*covered) {
                            *v = min(*v, 1. - covered);
                        }
                    }

                    let mut amounts = [0.; TILE];
                    let amounts = &mut amounts[..covered.len()];
                    let wet = &mut row.water[span.clone()][..amounts.len()];
                    let area = &mut row.area[span.clone()][..amounts.len()];
                    let load = &load[y_in_tile * TILE..][span.clone()][..amounts.len()];
                    for i in 0..amounts.len() {
                        let covered = covered[i];
                        // Dry paper soaks up the paint, wet paper only takes a little more.
                        let soaked = max(covered - wet[i] / water, 0.);
                        wet[i] += soaked * water;
                        area[i] = max(area[i], covered);
                        amounts[i] = (soaked * 0.85 + covered * share * 0.35) * load[i];
                    }
                    for (floating, density) in row.floating.iter_mut().zip(brush.pigment) {
                        for (floating, amount) in floating[span.clone()].iter_mut().zip(&*amounts) {
                            *floating += density * amount;
                        }
                    }
                }
            }
        }
    }

    fn step(&mut self, evaporation: f32) {
        let active = self.active();
        let (Some(first), Some(last)) = (active.first(), active.last()) else {
            return;
        };
        for &index in &active {
            self.tiles
                .entry(index)
                .or_insert_with(|| Arc::new(Tile::new(index)));
        }
        let Scratch(mut halos) = std::mem::take(&mut self.scratch);
        if halos.len() < active.len() {
            halos.resize(active.len(), Halo::DRY);
        }
        for (halo, &index) in halos.iter_mut().zip(&active) {
            self.fill_halo(halo, index);
        }

        let tiles = self
            .tiles
            .range_mut(first..=last)
            .filter(|(index, _)| active.binary_search(index).is_ok())
            .zip(&halos);
        // Also without changes, as the picture depends on the tiles next to it.
        let flow = |((&index, tile), halo): ((&TileIndex, &mut Arc<Tile>), &Halo)| {
            (index, Arc::make_mut(tile).flow(halo, evaporation))
        };
        let n_wet_cells: Vec<_> = if self.n_wet_cells < PARALLEL_MIN {
            tiles.map(flow).collect()
        } else {
            tiles
                .collect::<Vec<_>>()
                .into_par_iter()
                .map(flow)
                .collect()
        };
        self.n_wet_cells = n_wet_cells.iter().map(|(_, n)| n).sum();
        self.wet.clear();
        self.wet
            .extend(n_wet_cells.iter().filter(|(_, n)| *n > 0).map(|(i, _)| i));
        self.scratch = Scratch(halos);
    }

    /// The wet tiles and those next to them that the water may flow into.
    fn active(&self) -> Vec<TileIndex> {
        let mut active = self.wet.clone();
        for &(x, y) in &self.wet {
            let rows = &self.tiles[&(x, y)].rows;
            let any_in_column = |x: usize| rows.iter().any(|row| row.water[x] > 0.);
            let any_in_row = |y: usize| !rows[y].wet.trimmed(&rows[y].water).is_empty();
            for (is_near, next) in [
                (any_in_column(0), (x - 1, y)),
                (any_in_column(TILE - 1), (x + 1, y)),
                (any_in_row(0), (x, y - 1)),
                (any_in_row(TILE - 1), (x, y + 1)),
            ] {
                if is_near {
                    active.push(next);
                }
            }
        }
        active.sort_unstable();
        active.dedup();
        active
    }

    fn fill_halo(&self, halo: &mut Halo, (x, y): TileIndex) {
        let last = TILE - 1;
        for (side, (index, column)) in [((x - 1, y), last), ((x + 1, y), 0)]
            .into_iter()
            .enumerate()
        {
            halo.water[side].fill(0.);
            let Some(tile) = self.tiles.get(&index) else {
                continue;
            };
            for (y, row) in tile.rows.iter().enumerate() {
                if row.water[column] > 0. {
                    halo.water[side][y] = row.water[column];
                    for (to, from) in halo.floating[side].iter_mut().zip(&row.floating) {
                        to[y] = from[column];
                    }
                }
            }
        }
        for (side, (index, row)) in [(2, ((x, y - 1), last)), (3, ((x, y + 1), 0))] {
            match self.tiles.get(&index).map(|tile| &tile.rows[row]) {
                Some(row) if !row.wet.is_empty() => {
                    halo.water[side] = row.water;
                    halo.floating[side] = row.floating;
                }
                _ => halo.water[side].fill(0.),
            }
        }
    }

    /// The values of a tile and of a number of cells on each side of it.
    fn padded(
        &self,
        (tx, ty): TileIndex,
        padding: usize,
        values: impl Fn(&CellRow) -> &[f32; TILE],
    ) -> Vec<f32> {
        let width = TILE + 2 * padding;
        let mut padded = vec![0.; width * width];
        let parts = [
            (-1, 0..padding),
            (0, padding..padding + TILE),
            (1, padding + TILE..width),
        ];
        for (dy, rows) in &parts {
            for (dx, columns) in &parts {
                let Some(tile) = self.tiles.get(&(tx + dx, ty + dy)) else {
                    continue;
                };
                for row in rows.clone() {
                    let from = (columns.start + TILE - padding) % TILE;
                    let values = values(&tile.rows[(row + TILE - padding) % TILE]);
                    padded[row * width..][columns.clone()]
                        .copy_from_slice(&values[from..from + columns.len()]);
                }
            }
        }
        padded
    }
}

impl Halo {
    const DRY: Self = Self {
        water: [[0.; TILE]; 4],
        floating: [[[0.; TILE]; CHANNELS]; 4],
    };
}

impl Tile {
    /// Let the water flow for a step. Returns the number of wet cells.
    fn flow(&mut self, halo: &Halo, evaporation: f32) -> usize {
        // The rows of the padded tile, and what they can change in themselves and next to them.
        let mut wet = [Span::EMPTY; PADDED];
        wet[0] = Span::ROW.trimmed(&halo.water[2]);
        wet[PADDED - 1] = Span::ROW.trimmed(&halo.water[3]);
        for (y, wet) in wet[1..=TILE].iter_mut().enumerate() {
            *wet = self.rows[y].wet;
            for (side, x) in [(0, 0), (1, TILE)] {
                if halo.water[side][y] > 0. {
                    *wet = wet.merged(Span { start: x, end: x });
                }
            }
        }
        let around = |spans: &[Span; PADDED], row: usize| {
            let near = &spans[row.saturating_sub(1)..(row + 2).min(PADDED)];
            near.iter().copied().fold(Span::EMPTY, Span::merged)
        };
        let mut reach = [Span::EMPTY; PADDED];
        for row in 1..=TILE {
            reach[row] = around(&wet, row).widened().grouped();
        }
        if reach.iter().all(|span| span.is_empty()) {
            return 0;
        }

        let rows = Arc::make_mut(&mut self.rows);
        let grip = |row: usize| &self.paper.grip[row * PADDED..][..PADDED];
        let [above, row, below] = &mut [const { Row::DRY }; 3];
        let (mut above, mut row, mut below) = (above, row, below);
        let [from_above, to_below, across] = &mut [const { Exchange::NONE }; 3];
        let (mut from_above, mut to_below) = (from_above, to_below);
        above.load(around(&reach, 0).grouped(), rows, halo, 0, grip(0));
        row.load(around(&reach, 1).grouped(), rows, halo, 1, grip(1));
        from_above.fill(reach[1], above.side(grip(0), 1), row.side(grip(1), 1));
        let mut n_wet = 0;
        for y in 1..=TILE {
            let (here, next) = (grip(y), grip(y + 1));
            below.load(around(&reach, y + 1).grouped(), rows, halo, y + 1, next);
            if !reach[y].is_empty() {
                across.fill_across(reach[y], row, here);
            }
            let either = reach[y].merged(reach[y + 1]).grouped();
            to_below.fill(either, row.side(here, 1), below.side(next, 1));
            if !reach[y].is_empty() {
                let exchanges = [&*from_above, across, to_below];
                rows[y - 1].update(reach[y], [above, row, below], exchanges, evaporation);
                n_wet += rows[y - 1].wet.len();
            }
            (above, row, below) = (row, below, above);
            std::mem::swap(&mut from_above, &mut to_below);
        }
        n_wet
    }
}

impl Row {
    const DRY: Self = Self {
        water: [0.; PADDED],
        hold: [0.; PADDED],
        mobility: [0.; PADDED],
        dry: [1.; PADDED],
        strength: [[0.; PADDED]; CHANNELS],
    };

    /// Load a part of a row of the padded tile.
    fn load(&mut self, span: Span, rows: &[CellRow], halo: &Halo, row: usize, grip: &[f32]) {
        if span.is_empty() {
            return;
        }
        // The cells beside the span are dry, except for those of the next tiles.
        for x in [span.start, span.end + 1] {
            self.water[x] = 0.;
            self.hold[x] = grip[x];
            self.mobility[x] = 0.;
            self.dry[x] = 1.;
        }
        let (water, floating) = match row {
            0 => (&halo.water[2], &halo.floating[2]),
            1..=TILE => (&rows[row - 1].water, &rows[row - 1].floating),
            _ => (&halo.water[3], &halo.floating[3]),
        };
        with_cells!(
            span,
            load_cells(self, 1, water, floating.each_ref().map(|v| &v[..]), grip)
        );
        if let 1..=TILE = row {
            for (side, x) in [(0, 0), (1, PADDED - 1)] {
                if halo.water[side][row - 1] > 0. {
                    let floating = halo.floating[side].each_ref().map(|v| &v[row - 1..]);
                    load_cells::<1>(0, self, x, &halo.water[side][row - 1..], floating, grip);
                }
            }
        }
    }

    /// Water, hold, mobility and grip from the given cell on.
    fn side<'a>(&'a self, grip: &'a [f32], start: usize) -> [&'a [f32]; 4] {
        [&self.water, &self.hold, &self.mobility, grip].map(|values| &values[start..])
    }
}

/// Fill the cells of the row that are shifted against the given ones.
fn load_cells<const N: usize>(
    start: usize,
    row: &mut Row,
    shift: usize,
    water: &[f32],
    floating: [&[f32]; CHANNELS],
    grip: &[f32],
) {
    let water = part::<N>(water, start);
    let floating = floating.map(|v| part::<N>(v, start));
    let start = start + shift;
    let grip = part::<N>(grip, start);
    let water_here = part_mut::<N>(&mut row.water, start);
    let hold = part_mut::<N>(&mut row.hold, start);
    let mobility = part_mut::<N>(&mut row.mobility, start);
    let dry = part_mut::<N>(&mut row.dry, start);
    let mut shares = [0.; N];
    for x in 0..N {
        let water = water[x];
        water_here[x] = water;
        dry[x] = max(1. - water * 4., 0.);
        hold[x] = water + GRIP * grip[x] * max(1. - water * WETTED, 0.);
        let depth = min(water / DEEP, 1.);
        mobility[x] = depth * depth * FLOW;
        shares[x] = 1. / hold[x];
    }
    for (strength, floating) in row.strength.iter_mut().zip(floating) {
        let strength = part_mut::<N>(strength, start);
        for x in 0..N {
            strength[x] = floating[x] * shares[x];
        }
    }
}

impl Exchange {
    const NONE: Self = Self {
        flow: [0.; PADDED],
        forth: [0.; PADDED],
        back: [0.; PADDED],
    };

    fn fill(&mut self, span: Span, first: [&[f32]; 4], second: [&[f32]; 4]) {
        with_cells!(span, exchange(self, first, second));
    }

    /// Between the cells of a row, with one more at the end.
    fn fill_across(&mut self, span: Span, row: &Row, grip: &[f32]) {
        let [first, second] = [0, 1].map(|start| row.side(grip, start));
        self.fill(span, first, second);
        exchange::<1>(span.end, self, first, second);
    }
}

fn exchange<const N: usize>(
    start: usize,
    exchange: &mut Exchange,
    first: [&[f32]; 4],
    second: [&[f32]; 4],
) {
    let [water_a, hold_a, mobility_a, grip_a] = first.map(|v| part::<N>(v, start));
    let [water_b, hold_b, mobility_b, grip_b] = second.map(|v| part::<N>(v, start));
    let flow = part_mut::<N>(&mut exchange.flow, start);
    let forth = part_mut::<N>(&mut exchange.forth, start);
    let back = part_mut::<N>(&mut exchange.back, start);
    for x in 0..N {
        let (a, b) = (water_a[x], water_b[x]);
        // Water finds its way through the paper in fingers. About 1, at most 1.54.
        let openness = (grip_a[x] + grip_b[x]) * 0.7;
        let moving = max(mobility_a[x], mobility_b[x]) * openness;
        // At most one of them is not zero.
        let going = max(a - hold_b[x], 0.) * moving;
        let coming = max(b - hold_a[x], 0.) * moving;
        let shared = min(a, b);
        let mixing = DIFFUSION * openness * shared * min(shared, 1.);
        flow[x] = going - coming;
        forth[x] = going + mixing;
        back[x] = coming + mixing;
    }
}

impl CellRow {
    /// A step for a part of the row, with the padded rows and exchanges from above to below.
    fn update(
        &mut self,
        span: Span,
        [above, row, below]: [&Row; 3],
        [from_above, across, to_below]: [&Exchange; 3],
        evaporation: f32,
    ) {
        with_cells!(
            span,
            update_cells(
                self,
                [above, row, below],
                [from_above, across, to_below],
                evaporation
            )
        );
        self.wet = span.trimmed(&self.water);
    }
}

#[inline(never)]
fn update_cells<const N: usize>(
    start: usize,
    cells: &mut CellRow,
    [above, row, below]: [&Row; 3],
    [from_above, across, to_below]: [&Exchange; 3],
    evaporation: f32,
) {
    // To the left, to the right, above and below
    let sides = [(across, 0), (across, 1), (from_above, 0), (to_below, 0)];
    let [flow_l, flow_r, flow_a, flow_b] =
        sides.map(|(v, shift)| part::<N>(&v.flow, start + shift));
    let [forth_l, forth_r, forth_a, forth_b] =
        sides.map(|(v, shift)| part::<N>(&v.forth, start + shift));
    let [back_l, back_r, back_a, back_b] =
        sides.map(|(v, shift)| part::<N>(&v.back, start + shift));
    let next_to = [(row, 0), (row, 2), (above, 1), (below, 1)];
    let dry = next_to.map(|(row, shift)| part::<N>(&row.dry, start + shift));
    let here = part::<N>(&row.water, start + 1);

    let [mut losses, mut sinking, mut lifting] = [[0.; N]; 3];
    let water = part_mut::<N>(&mut cells.water, start);
    let area = part_mut::<N>(&mut cells.area, start);
    for x in 0..N {
        let level = here[x] + flow_l[x] - flow_r[x] + flow_a[x] - flow_b[x];
        let dry_sides = dry[0][x] + dry[1][x] + dry[2][x] + dry[3][x];
        let level = level - evaporation * (1. + EDGE_EVAPORATION * dry_sides);
        let level = if level < DRY { 0. } else { level };
        // Water whose pigment leaves the cell
        losses[x] = back_l[x] + forth_r[x] + back_a[x] + forth_b[x];
        sinking[x] = lerp(1., SETTLING, min(level * (1. / DAMP), 1.));
        lifting[x] = LIFTING * min(level * level, 1.);
        water[x] = level;
        area[x] = max(area[x], min(level * 1., 1.));
    }

    for channel in 0..CHANNELS {
        let strength = next_to.map(|(row, shift)| part::<N>(&row.strength[channel], start + shift));
        let strength_here = part::<N>(&row.strength[channel], start + 1);
        let floating = part_mut::<N>(&mut cells.floating[channel], start);
        let settled = part_mut::<N>(&mut cells.settled[channel], start);
        for x in 0..N {
            let coming = strength[0][x] * forth_l[x]
                + strength[1][x] * back_r[x]
                + strength[2][x] * forth_a[x]
                + strength[3][x] * back_b[x];
            let floats = max(floating[x] + coming - strength_here[x] * losses[x], 0.);
            let rests = settled[x];
            let exchanged = floats * sinking[x] - rests * lifting[x];
            floating[x] = floats - exchanged;
            settled[x] = rests + exchanged;
        }
    }
}

fn part<const N: usize>(values: &[f32], start: usize) -> &[f32; N] {
    values[start..].first_chunk().expect("the part is inside")
}

fn part_mut<const N: usize>(values: &mut [f32], start: usize) -> &mut [f32; N] {
    values[start..]
        .first_chunk_mut()
        .expect("the part is inside")
}

/// Unlike the methods of numbers these don't look for NaN, which takes time in long loops.
fn max(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

fn min(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

/// The noise at a square of cells, for features of the given size.
fn noise_grid((left, top): TileIndex, width: usize, size: f32, seed: u32) -> Vec<f32> {
    // The place on the lattice of the noise and how far it is to the next one.
    let axis = |first: i32| -> Vec<_> {
        (first..first + width as i32)
            .map(|v| {
                let v = v as f32 / size;
                (v.floor(), smoothstep(0., 1., v - v.floor()))
            })
            .collect()
    };
    let (columns, rows) = (axis(left), axis(top));
    let across = |y: f32| -> Vec<f32> {
        let mut corners = (f32::NAN, 0., 0.);
        columns
            .iter()
            .map(|&(x, t)| {
                if corners.0 != x {
                    let left = if corners.0 + 1. == x {
                        corners.2
                    } else {
                        noise(x, y, seed)
                    };
                    corners = (x, left, noise(x + 1., y, seed));
                }
                lerp(corners.1, corners.2, t)
            })
            .collect()
    };
    let mut grid = Vec::with_capacity(width * width);
    let mut lines = (f32::NAN, vec![], vec![]);
    for (y, t) in rows {
        if lines.0 != y {
            let above = if lines.0 + 1. == y {
                lines.2
            } else {
                across(y)
            };
            lines = (y, above, across(y + 1.));
        }
        grid.extend(lines.1.iter().zip(&lines.2).map(|(&a, &b)| lerp(a, b, t)));
    }
    grid
}

pub(super) fn draw(path: &PenPath, cx: &mut impl piet::RenderContext, options: &TexturedOptions) {
    let mut wash = Wash::default();
    wash.paint_path(path, options);
    wash.dry_until(u16::MAX);
    wash.draw(cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;

    fn stroke() -> (PenPath, TexturedOptions) {
        let element = |i: i32| {
            let t = f64::from(i) * 0.3;
            Element::new(Vector2::new(t * 8. - 30., (t * 2.).sin() * 30.), 0.6)
        };
        let segments = (1..50).map(|i| Segment::LineTo { end: element(i) });
        let options = TexturedOptions {
            stroke_width: 22.,
            stroke_color: Some(Color::new(0.1, 0.4, 0.8, 1.)),
            ..Default::default()
        };
        (PenPath::new_w_segments(element(0), segments), options)
    }

    fn painted() -> Wash {
        let (path, options) = stroke();
        let mut wash = Wash::default();
        wash.paint_path(&path, &options);
        wash
    }

    fn pigment(wash: &Wash) -> f64 {
        let rows = wash.tiles.values().flat_map(|tile| tile.rows.iter());
        rows.flat_map(|row| [&row.floating, &row.settled])
            .flat_map(|channels| channels.as_flattened())
            .map(|&v| f64::from(v))
            .sum()
    }

    fn assert_same(a: &Wash, b: &Wash) {
        assert!(a.tiles.keys().eq(b.tiles.keys()));
        for (a, b) in a.tiles.values().zip(b.tiles.values()) {
            for (a, b) in a.rows.iter().zip(b.rows.iter()) {
                assert_eq!(a.water, b.water);
                assert_eq!(a.area, b.area);
                assert_eq!(a.cut, b.cut);
                assert_eq!(a.floating, b.floating);
                assert_eq!(a.settled, b.settled);
            }
        }
    }

    #[test]
    fn a_stroke_painted_bit_by_bit_is_the_same_on_any_number_of_threads() {
        let (path, options) = stroke();
        let whole = || {
            let mut wash = painted();
            wash.dry_until(40);
            wash
        };
        let mut parts = Wash::default();
        let mut brush = parts.touch_down(path.start, &options);
        for segments in path.segments.chunks(3) {
            parts.paint(&mut brush, segments);
        }
        parts.dry_until(40);
        assert_same(&whole(), &parts);

        let single = rayon::ThreadPoolBuilder::new().num_threads(1).build();
        assert_same(&single.unwrap().install(whole), &parts);
    }

    #[test]
    fn strokes_painted_at_once_are_the_same_as_one_by_one() {
        let rests = [3, 250, u16::MAX, 90, 12, u16::MAX, 0];
        let strokes: Vec<_> = (0..14)
            .map(|i| {
                let at = |factor: f64| (f64::from(i) * factor).fract() * 500.;
                let (mut path, mut options) = stroke();
                let offset = Vector2::new(at(0.618), at(0.755));
                path.start.pos += offset;
                for seg in &mut path.segments {
                    if let Segment::LineTo { end } = seg {
                        end.pos += offset;
                    }
                }
                options.rest = rests[i as usize % rests.len()];
                options.water = [0.4, 1., 2.5][i as usize % 3];
                (vec![path; 1 + i as usize % 2], options)
            })
            .collect();
        // Starts on wet paper.
        let mut one_by_one = painted();
        let mut at_once = one_by_one.clone();
        for (paths, options) in &strokes {
            one_by_one.dry_until(options.rest);
            for path in paths {
                one_by_one.paint_path(path, options);
            }
        }
        at_once.paint_strokes(&strokes);
        assert_same(&one_by_one, &at_once);
        assert!(at_once.is_wet());
        assert_eq!(one_by_one.wet, at_once.wet);
        assert_eq!(one_by_one.rest, at_once.rest);
        one_by_one.dry_until(u16::MAX);
        at_once.dry_until(u16::MAX);
        assert_same(&one_by_one, &at_once);
        assert_eq!(one_by_one.rest, at_once.rest);
    }

    #[test]
    fn everything_dries_and_no_pigment_is_lost() {
        let mut wash = painted();
        let before = pigment(&wash);
        wash.dry_until(u16::MAX);
        assert!(!wash.is_wet());
        assert!(wash.tiles.values().all(|tile| {
            let mut rows = tile.rows.iter();
            rows.all(|row| row.water == [0.; TILE] && row.floating == [[0.; TILE]; CHANNELS])
        }));
        assert!((pigment(&wash) / before - 1.).abs() < 1e-3);
    }

    #[test]
    fn lifting_from_blank_paper_does_not_allocate_tiles() {
        let (path, mut options) = stroke();
        let mut wash = Wash::default();
        options.sponge = true;
        wash.paint_path(&path, &options);
        options.sponge = false;
        options.erases = true;
        wash.paint_path(&path, &options);
        assert!(wash.tiles.is_empty());
        assert!(!wash.is_wet());
    }

    #[test]
    fn a_fine_cut_crosses_a_tile_seam_and_can_be_painted_over() {
        let point = |x| Element::new(Vector2::new(x, 32.), 1.);
        let path = PenPath::new_w_segments(point(44.), [Segment::LineTo { end: point(84.) }]);
        let options = stroke().1;
        let eraser = TexturedOptions {
            stroke_width: 2.,
            erases: true,
            ..options.clone()
        };
        let samples = |wash: &Wash| {
            [(0, 63), (1, 0)].map(|(tile, x)| {
                let image = wash.render_tile((tile, 0), 3., 1.);
                [29, 31, 32, 34].map(|y| image.pixels[((y * 3 + 1) * 192 + x * 3 + 1) * 4 + 3])
            })
        };
        for rest in [0, u16::MAX] {
            let mut wash = Wash::default();
            wash.paint_path(&path, &options);
            wash.dry_until(rest);
            wash.paint_path(&path, &eraser);
            wash.dry_until(u16::MAX);
            for [top, a, b, bottom] in samples(&wash) {
                assert_eq!([a, b], [0, 0]);
                assert!(top > 50 && bottom > 50);
            }
            let cut = samples(&wash);
            wash.paint_path(&path, &eraser);
            wash.dry_until(u16::MAX);
            assert_eq!(cut, samples(&wash));
            wash.paint_path(&path, &options);
            wash.dry_until(u16::MAX);
            assert!(samples(&wash).into_iter().flatten().all(|alpha| alpha > 50));
        }
    }

    #[test]
    fn a_sponge_takes_up_water_and_an_eraser_everything() {
        let water = |wash: &Wash| -> f32 {
            let rows = wash.tiles.values().flat_map(|tile| tile.rows.iter());
            rows.flat_map(|row| row.water).sum()
        };
        let (path, options) = stroke();
        let wide = TexturedOptions {
            stroke_width: 60.,
            ..options
        };
        let sponge = TexturedOptions {
            sponge: true,
            ..wide.clone()
        };
        let eraser = TexturedOptions {
            erases: true,
            ..wide
        };
        for rest in [0, u16::MAX] {
            let mut wash = painted();
            wash.dry_until(rest);
            let (wet, paint) = (water(&wash), pigment(&wash));

            let mut sponged = wash.clone();
            sponged.paint_path(&path, &sponge);
            assert!(water(&sponged) <= wet * 0.2);
            assert!((pigment(&sponged) / paint - 1.).abs() < 1e-3);

            wash.paint_path(&path, &eraser);
            wash.dry_until(u16::MAX);
            assert!(!wash.is_wet());
            assert!(pigment(&wash) < paint * 1e-3);
        }
    }

    #[test]
    fn the_edges_of_wet_strokes_have_no_steps() {
        const SCALE: usize = 4;
        const SLOPE: f64 = -0.1;
        let element = |x: i32| {
            let x = f64::from(x);
            Element::new(Vector2::new(x, 34. + SLOPE * x), 0.6)
        };
        let segments = (-13..34).map(|i| Segment::LineTo {
            end: element(i * 3),
        });
        let path = PenPath::new_w_segments(element(-42), segments);
        for water in [1., 2.5] {
            let options = TexturedOptions {
                water,
                ..stroke().1
            };
            let mut wash = Wash::default();
            // The unevenness of the paper would hide the steps.
            for index in (-1..=1).flat_map(|x| (-1..=1).map(move |y| (x, y))) {
                let mut tile = Tile::new(index);
                Arc::get_mut(&mut tile.paper).unwrap().fringe.fill(0.);
                wash.tiles.insert(index, Arc::new(tile));
            }
            wash.paint_path(&path, &options);
            wash.dry_until(u16::MAX);
            let image = wash.render_tile((0, 0), SCALE as f64, 1.);
            let width = image.width as usize;
            let edge: Vec<_> = (0..width)
                .map(|x| {
                    let covered = |y: &usize| image.pixels[(y * width + x) * 4 + 3] > 12;
                    let y = (0..width).find(covered).unwrap() as f64;
                    (y - SLOPE * x as f64) / SCALE as f64
                })
                .collect();
            let mean = edge.iter().sum::<f64>() / width as f64;
            let variance = edge.iter().map(|y| (y - mean).powi(2)).sum::<f64>() / width as f64;
            assert!(variance.sqrt() < 0.2, "{water}: {}", variance.sqrt());
        }
    }

    #[test]
    fn every_layer_on_dry_paint_is_darker() {
        let (path, options) = stroke();
        let mut wash = Wash::default();
        let light = |wash: &Wash| -> i64 {
            let pixels = wash.render_tile((0, 0), 1., 1.).pixels;
            pixels
                .chunks(4)
                .map(|p| i64::from(p[0]) + 255 - i64::from(p[3]))
                .sum()
        };
        let layers = [(); 6].map(|_| {
            wash.paint_path(&path, &options);
            wash.dry_until(u16::MAX);
            light(&wash)
        });
        let steps: Vec<_> = layers.windows(2).map(|v| v[0] - v[1]).collect();
        assert!(steps.iter().all(|&step| step > 0), "{steps:?}");
        assert!(steps.is_sorted_by(|a, b| a >= b), "{steps:?}");
    }

    #[test]
    fn the_tiles_have_no_seams() {
        let mut wash = painted();
        wash.dry_until(u16::MAX);
        let [left, right] = [(0, 0), (1, 0)].map(|index| wash.render_tile(index, 16., 3.));
        let size = left.width as usize;
        let alpha = |image: &[u8], x: usize, y: usize| i32::from(image[(y * size + x) * 4 + 3]);
        let mut n_painted = 0;
        for y in 0..size {
            let inside = alpha(&left.pixels, size - 1, y) - alpha(&left.pixels, size - 2, y);
            let border = alpha(&right.pixels, 0, y) - alpha(&left.pixels, size - 1, y);
            assert!((border - inside).abs() <= 6, "{inside} {border}");
            n_painted += usize::from(alpha(&right.pixels, 0, y) > 0);
        }
        assert!(n_painted > 100);
    }

    #[test]
    fn a_tile_counts_as_changed_when_the_one_next_to_it_does() {
        let (_, options) = stroke();
        let mut wash = Wash::default();
        // Reaches the first column of the tile on the right.
        wash.touch_down(Element::new(Vector2::new(75.5, 32.), 1.), &options);
        wash.dry_step();
        let before: BTreeMap<_, _> = wash.tiles().collect();
        wash.dry_step();
        let after: BTreeMap<_, _> = wash.tiles().collect();
        assert!(before[&(0, 0)] != after[&(0, 0)]);
        assert!(before[&(1, 0)] != after[&(1, 0)]);
    }
}
