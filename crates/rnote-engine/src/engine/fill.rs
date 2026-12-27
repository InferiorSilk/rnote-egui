//! Filling the area around a point up to the ink that encloses it.
use super::{Engine, EngineViewMut};
use crate::WidgetFlags;
use crate::store::{LayerId, StrokeKey, StrokeStore};
use crate::strokes::fillstroke::simplified;
use crate::strokes::{BrushStroke, FillStroke, Stroke};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::ext::{AabbExt, Vector2Ext};
use rnote_compose::shapes::Shapeable;
use rnote_compose::style::PressureCurve;
use rnote_compose::style::textured::Medium;
use rnote_compose::{Color, Style};
use rnote_render::LabelShape;
use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

/// The most pixels of the map of the strokes, which bounds the time a fill takes.
const PIXELS_MAX: f64 = 2.0e6;
/// Half the width of the gaps in an outline that are closed, in thirds of a pixel.
const GAP_RADII: [u8; 4] = [4, 8, 12, 18];
/// How far a fill reaches under its outline, unless the outline is thinner.
const UNDER_INK: f32 = 3.0;
/// How close a fill comes to the other side of its outline, unless that is in reach.
const CLOSE_TO_REST: f32 = 1.25;
/// How far a fill reaches into another one, so that no light seam is left between them.
const UNDER_AREA: f32 = 1.5;
/// How far from the ink that was tapped an area is looked for.
const TAP_RADIUS: usize = 12;

/// Fills the area at the position, or changes the fill that is already there.
pub(crate) fn fill_at(engine_view: &mut EngineViewMut, pos: Vector2) -> WidgetFlags {
    let config = &mut engine_view.config.pens_config.brush_config;
    config.new_style_seeds();
    let (style, layer) = (
        // Water and sponge only change what was painted with the brush they belong to.
        config.style_for(config.style.paint()),
        config.layer_for_current_options(),
    );
    if style.stroke_color().is_none_or(|color| color.a <= 0.0) {
        return WidgetFlags::default();
    }
    let viewport = engine_view.camera.viewport();
    // An area that isn't closed on screen may be closed around it.
    let around = viewport.extend_by(viewport.extents());
    let zoom = engine_view.camera.total_zoom();
    let active = engine_view.store.active_layer().id;
    let mut found = Found::Open;
    for bounds in [viewport, around] {
        found = Map::new(engine_view.store, bounds, zoom, Some(active), None)
            .area_at(engine_view.store, pos);
        if !matches!(found, Found::Open) {
            break;
        }
    }
    let store = &mut *engine_view.store;
    let key = match found {
        Found::Nothing => return WidgetFlags::default(),
        Found::Open => {
            return WidgetFlags {
                fill_open: true,
                ..Default::default()
            };
        }
        Found::Filled(key) => {
            if !refill(store, key, style) {
                return WidgetFlags::default();
            }
            store.set_rendering_dirty(key);
            key
        }
        Found::Area { rings, on, below } => {
            let layer = on
                .and_then(|key| store.place(key))
                .map_or(layer, |(on, _)| on.max(layer));
            let fill = Stroke::FillStroke(FillStroke::new(rings, style));
            let key = store.insert_stroke(fill, Some(layer));
            if let Some(below) = below {
                store.move_below(key, below);
            }
            key
        }
    };
    engine_view.store.regenerate_rendering_for_stroke_threaded(
        engine_view.tasks_tx.clone(),
        key,
        engine_view.camera.viewport(),
        engine_view.camera.image_scale(),
    );
    let mut widget_flags = engine_view.store.record(Instant::now());
    widget_flags.store_modified = true;
    widget_flags.redraw = true;
    widget_flags.resize = true;
    widget_flags
}

/// Gives a filled stroke the look of the style. Returns false if it has it already.
fn refill(store: &mut StrokeStore, key: StrokeKey, style: Style) -> bool {
    let Some(color) = style.stroke_color() else {
        return false;
    };
    let same = match store.get_stroke_ref(key) {
        Some(Stroke::FillStroke(fill)) => {
            fill.style.stroke_color() == Some(color) && same_medium(&fill.style, &style)
        }
        Some(Stroke::ShapeStroke(shape)) => shape.style.fill_color() == Some(color),
        Some(Stroke::DiagramNode(node)) => node.style.fill_color == color,
        _ => true,
    };
    if same {
        return false;
    }
    match store.get_stroke_mut(key) {
        Some(Stroke::FillStroke(fill)) => fill.style = style,
        Some(Stroke::ShapeStroke(shape)) => shape.style.set_fill_color(color),
        Some(Stroke::DiagramNode(node)) => node.style.fill_color = color,
        _ => {}
    }
    true
}

fn same_medium(a: &Style, b: &Style) -> bool {
    match (a, b) {
        (Style::Textured(a), Style::Textured(b)) => {
            a.medium == b.medium
                && a.stroke_width == b.stroke_width
                && a.intensity == b.intensity
                && a.fill_gaps == b.fill_gaps
                && a.grain == b.grain
                && a.water == b.water
                && a.dot_spacing == b.dot_spacing
        }
        (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
    }
}

/// Puts a fill that comes without its place in the order below the ink on its layer.
pub(super) fn put_below_outline(store: &mut StrokeStore, key: StrokeKey) {
    if let Some(Stroke::FillStroke(fill)) = store.get_stroke_ref(key)
        && !fill.is_ink
        && let Some(below) = outline_of(store, key, fill)
    {
        store.move_below(key, below);
    }
}

fn outline_of(store: &StrokeStore, key: StrokeKey, fill: &FillStroke) -> Option<StrokeKey> {
    let (_, layer) = store.place(key)?;
    let map = Map::new(
        store,
        fill.bounds().loosened(1.0),
        1.0,
        Some(layer),
        Some(key),
    );
    let filled = rnote_render::render_labels(
        map.width as u32,
        map.height as u32,
        map.transform(),
        [(LabelShape::EvenOdd(fill.outline_path()), 1)],
    )
    .ok()?;
    map.lowest_ink(store, |i| filled[i] == 1)
}

impl Engine {
    /// The color of the ink or paint on top at the position, without its texture. `None` for paper
    /// and for everything that mixes with what is below or has more than one color.
    pub fn ink_color_at(&self, pos: Vector2) -> Option<Color> {
        let scale = self.camera.total_zoom();
        let bounds = Aabb::from_half_extents(pos, Vector2::splat(1.5 / scale));
        let map = Map::new(&self.store, bounds, scale, None, None);
        let is_plain = |key: &StrokeKey| match self.store.get_stroke_ref(*key) {
            Some(Stroke::BrushStroke(BrushStroke { style, .. })) => is_plain(style),
            Some(Stroke::FillStroke(fill)) => is_plain(&fill.style),
            stroke => matches!(stroke, Some(Stroke::ShapeStroke(_))),
        };
        if !map.keys.iter().all(is_plain) {
            return None;
        }
        let label = map.labels[map.labels.len() / 2];
        let color = match self.store.get_stroke_ref(map.key(label)?)? {
            Stroke::ShapeStroke(shape) if !is_ink(label) => shape.style.fill_color(),
            Stroke::ShapeStroke(shape) => shape.style.stroke_color(),
            Stroke::BrushStroke(brush) => brush.style.stroke_color(),
            Stroke::FillStroke(fill) => fill.style.stroke_color(),
            _ => None,
        };
        color.filter(|color| color.a >= 1.0)
    }
}

fn is_plain(style: &Style) -> bool {
    !matches!(style, Style::Textured(options)
        if matches!(options.medium, Medium::Watercolor | Medium::Airbrush))
}

/// What is at a position.
enum Found {
    /// Only ink.
    Nothing,
    /// An area that reaches the border of the map.
    Open,
    /// A stroke whose filled area is not divided by ink.
    Filled(StrokeKey),
    Area {
        rings: Vec<Vec<Vector2>>,
        /// The filled stroke the area is a part of.
        on: Option<StrokeKey>,
        /// The first stroke that has to be drawn above the area.
        below: Option<StrokeKey>,
    },
}

/// Tells which stroke is on top at every pixel of a part of the document.
struct Map {
    width: usize,
    height: usize,
    scale: f64,
    origin: Vector2,
    /// In the order they are drawn.
    keys: Vec<StrokeKey>,
    /// Zero for the paper. The ink of the first stroke is 1 and its filled area 2, then come 3 and
    /// 4 for the second stroke and so on.
    labels: Vec<u32>,
}

/// Connected pixels of a map.
struct Region {
    pixels: Vec<bool>,
    reaches_border: bool,
}

fn count(mask: &[bool]) -> usize {
    mask.iter().filter(|inside| **inside).count()
}

/// The position of the stroke in the keys, one higher as the paper is below all of them.
fn height_of(label: u32) -> u32 {
    label.div_ceil(2)
}

fn is_ink(label: u32) -> bool {
    label % 2 == 1
}

impl Map {
    /// Only with what is on the layer, or everything visible without one.
    fn new(
        store: &StrokeStore,
        bounds: Aabb,
        scale: f64,
        layer: Option<LayerId>,
        without: Option<StrokeKey>,
    ) -> Self {
        let scale = scale.min((PIXELS_MAX / bounds.volume().max(1.0)).sqrt());
        let size = (bounds.extents() * scale).ceil();
        let mut keys = store.stroke_keys_as_rendered_intersecting_bounds(bounds);
        if let Some(layer) = layer {
            keys = keys[store.layer_span(&keys, layer)].to_vec();
        }
        keys.retain(|key| Some(*key) != without);
        let mut map = Self {
            width: size.x.max(1.0) as usize,
            height: size.y.max(1.0) as usize,
            scale,
            origin: bounds.mins,
            keys,
            labels: vec![],
        };
        let shapes = map.keys.iter().zip(0u32..).flat_map(|(&key, i)| {
            let shapes = store.get_stroke_ref(key).map_or_else(Vec::new, shapes);
            shapes
                .into_iter()
                .map(move |(shape, ink)| (shape, 2 * i + if ink { 1 } else { 2 }))
        });
        map.labels = rnote_render::render_labels(
            map.width as u32,
            map.height as u32,
            map.transform(),
            shapes,
        )
        .unwrap_or_else(|_| vec![0; map.width * map.height]);
        map
    }

    fn transform(&self) -> kurbo::Affine {
        kurbo::Affine::scale(self.scale)
            * kurbo::Affine::translate((-self.origin.x, -self.origin.y))
    }

    fn key(&self, label: u32) -> Option<StrokeKey> {
        let i = height_of(label).checked_sub(1)?;
        self.keys.get(i as usize).copied()
    }

    fn area_at(&self, store: &StrokeStore, pos: Vector2) -> Found {
        let seeds = self.seeds(pos);
        if seeds.is_empty() {
            return Found::Nothing;
        }
        seeds
            .into_iter()
            .find_map(|seed| self.area_around(store, seed))
            .unwrap_or(Found::Open)
    }

    fn area_around(&self, store: &StrokeStore, seed: usize) -> Option<Found> {
        /// Outlines leave slivers of a fill on their other side.
        const SLIVERS: f64 = 0.05;
        let label = self.labels[seed];
        let same: Vec<bool> = self.labels.iter().map(|other| *other == label).collect();
        let area = self.flood(seed, |i| same[i]);
        let size = count(&area.pixels);
        let fill = self
            .key(label)
            .filter(|_| (count(&same) - size) as f64 <= SLIVERS * size as f64);
        let is_open = area.reaches_border && fill.is_none();
        // A larger part is rather all of what was tapped, and the rest only a corner of it.
        let accept = |part: &[bool]| is_open || 2 * count(part) < size;
        if let Some(part) = self.part_behind_gaps(seed, &same, accept) {
            return Some(self.found(store, part, label));
        }
        match fill {
            Some(key) => Some(Found::Filled(key)),
            None if is_open => None,
            _ => Some(self.found(store, area.pixels, label)),
        }
    }

    /// The pixel at the position, or if there is ink the closest ones around it without.
    fn seeds(&self, pos: Vector2) -> Vec<usize> {
        let pixel = ((pos - self.origin) * self.scale).floor();
        let at = |x: f64, y: f64| {
            let inside =
                (0.0..self.width as f64).contains(&x) && (0.0..self.height as f64).contains(&y);
            let i = inside.then_some(y as usize * self.width + x as usize)?;
            (!is_ink(self.labels[i])).then_some(i)
        };
        if let Some(i) = at(pixel.x, pixel.y) {
            return vec![i];
        }
        let mut seeds: Vec<_> = (0..8)
            .filter_map(|direction| {
                let (sin, cos) = (f64::from(direction) * std::f64::consts::FRAC_PI_4).sin_cos();
                (1..=TAP_RADIUS).find_map(|step| {
                    let (x, y) = (cos * step as f64, sin * step as f64);
                    at(pixel.x + x.round(), pixel.y + y.round()).map(|i| (step, i))
                })
            })
            .collect();
        seeds.sort();
        seeds.into_iter().map(|(_, i)| i).collect()
    }

    /// The part of the area that is closed once small gaps in the ink around it are.
    fn part_behind_gaps(
        &self,
        seed: usize,
        area: &[bool],
        accept: impl Fn(&[bool]) -> bool,
    ) -> Option<Vec<bool>> {
        let distance = self.distance_to_ink(area);
        // What a disc of the radius reaches without touching ink. It can't pass smaller gaps.
        let core = |start: usize, radius: u8| {
            let core = self.flood(start, |i| distance[i] > radius);
            (!core.reaches_border && accept(&core.pixels)).then_some(core.pixels)
        };
        // Smaller discs reach at least as much as the largest one.
        let largest = GAP_RADII[GAP_RADII.len() - 1];
        if let Some(start) = self.uphill(seed, &distance, largest) {
            core(start, largest)?;
        }
        GAP_RADII.into_iter().find_map(|radius| {
            let core = core(self.uphill(seed, &distance, radius)?, radius)?;
            // The space between two lines is not an area with gaps at both ends.
            if !(0..area.len()).any(|i| core[i] && distance[i] >= 2 * radius) {
                return None;
            }
            let part = self.regrown(core, |i| distance[i] > radius, |i| area[i]);
            accept(&part).then_some(part)
        })
    }

    /// The distance of the pixels of the area to what surrounds it, in thirds of a pixel.
    /// Far less exact than [Self::spread], but it takes the same time for any amount of ink.
    fn distance_to_ink(&self, area: &[bool]) -> Vec<u8> {
        let width = self.width;
        let mut distance: Vec<u8> = area
            .iter()
            .map(|inside| if *inside { u8::MAX } else { 0 })
            .collect();
        let mut previous = vec![u8::MAX; width];
        let from_previous = |row: &mut [u8], previous: &[u8]| {
            for (value, near) in row.iter_mut().skip(1).zip(previous.windows(3)) {
                let diagonal = near[0].min(near[2]).saturating_add(4);
                *value = (*value).min(near[1].saturating_add(3)).min(diagonal);
            }
        };
        let along = |last: u8, value: &mut u8| {
            *value = (*value).min(last.saturating_add(3));
            *value
        };
        for row in distance.chunks_exact_mut(width) {
            from_previous(row, &previous);
            row.iter_mut().fold(u8::MAX, along);
            previous.copy_from_slice(row);
        }
        previous.fill(u8::MAX);
        for row in distance.chunks_exact_mut(width).rev() {
            from_previous(row, &previous);
            row.iter_mut().rev().fold(u8::MAX, along);
            previous.copy_from_slice(row);
        }
        distance
    }

    /// Walks away from the ink until the distance to it exceeds the radius.
    fn uphill(&self, mut i: usize, distance: &[u8], radius: u8) -> Option<usize> {
        while distance[i] <= radius {
            i = self
                .neighbours(i)
                .map(|(j, ..)| j)
                .filter(|&j| distance[j] > distance[i])
                .max_by_key(|&j| distance[j])?;
        }
        Some(i)
    }

    /// Gives the pixels close to the ink back to the core. In a gap it meets what is outside.
    fn regrown(
        &self,
        core: Vec<bool>,
        open: impl Fn(usize) -> bool,
        same: impl Fn(usize) -> bool,
    ) -> Vec<bool> {
        let mut region = core;
        let mut taken: Vec<bool> = (0..region.len()).map(|i| open(i) || !same(i)).collect();
        let mut queue: VecDeque<usize> = self
            .border(&taken)
            .into_iter()
            .filter(|&i| open(i))
            .collect();
        while let Some(i) = queue.pop_front() {
            for (j, dx, dy) in self.neighbours(i) {
                if !taken[j] && (dx == 0 || dy == 0) {
                    taken[j] = true;
                    region[j] = region[i];
                    queue.push_back(j);
                }
            }
        }
        region
    }

    /// The pixels connected to the seed.
    fn flood(&self, seed: usize, open: impl Fn(usize) -> bool) -> Region {
        let (width, height) = (self.width, self.height);
        let mut region = Region {
            pixels: vec![false; self.labels.len()],
            reaches_border: false,
        };
        let pixels = &mut region.pixels;
        let mut stack = vec![seed];
        while let Some(i) = stack.pop() {
            if pixels[i] {
                continue;
            }
            let (x, y) = (i % width, i / width);
            let row = y * width;
            let left = (0..x)
                .rev()
                .take_while(|x| open(row + x))
                .last()
                .unwrap_or(x);
            let right = (x + 1..width)
                .take_while(|x| open(row + x))
                .last()
                .unwrap_or(x);
            region.reaches_border |= left == 0 || right + 1 == width || y == 0 || y + 1 == height;
            pixels[row + left..=row + right].fill(true);
            for row in [y.checked_sub(1), Some(y + 1).filter(|y| *y < height)]
                .into_iter()
                .flatten()
                .map(|y| y * width)
            {
                let mut in_run = false;
                for j in row + left..=row + right {
                    let is_new = !pixels[j] && open(j);
                    if is_new && !in_run {
                        stack.push(j);
                    }
                    in_run = is_new;
                }
            }
        }
        region
    }

    /// The surrounding pixels and the steps to them.
    fn neighbours(&self, i: usize) -> impl Iterator<Item = (usize, isize, isize)> + use<> {
        const STEPS: [(isize, isize); 8] = [
            (1, 0),
            (0, 1),
            (-1, 0),
            (0, -1),
            (1, 1),
            (-1, 1),
            (-1, -1),
            (1, -1),
        ];
        let (width, height) = (self.width, self.height);
        let (x, y) = (i % width, i / width);
        STEPS.into_iter().filter_map(move |(dx, dy)| {
            let (x, y) = (x.checked_add_signed(dx)?, y.checked_add_signed(dy)?);
            (x < width && y < height).then_some((y * width + x, dx, dy))
        })
    }

    /// The pixels of the mask next to one that is not in it.
    fn border(&self, mask: &[bool]) -> Vec<usize> {
        let width = self.width;
        let mut border = vec![];
        for y in 0..self.height {
            let row = &mask[y * width..(y + 1) * width];
            let above = &mask[y.saturating_sub(1) * width..][..width];
            let below = &mask[(y + 1).min(self.height - 1) * width..][..width];
            for x in 0..width {
                if row[x]
                    && !(above[x]
                        && below[x]
                        && row[x.saturating_sub(1)]
                        && row[(x + 1).min(width - 1)])
                {
                    border.push(y * width + x);
                }
            }
        }
        border
    }

    /// The distance of every pixel that can be entered to the closest source, up to a limit.
    /// Only takes time along the borders of the sources.
    fn spread(&self, sources: &[bool], enter: &[bool], limit: f32) -> Vec<f32> {
        let mut distance: Vec<f32> = sources
            .iter()
            .map(|source| if *source { 0.0 } else { limit })
            .collect();
        let mut queue: VecDeque<(usize, isize, isize)> = self
            .border(sources)
            .into_iter()
            .map(|i| (i, 0, 0))
            .collect();
        while let Some((i, from_x, from_y)) = queue.pop_front() {
            for (j, dx, dy) in self.neighbours(i) {
                let (x, y) = (from_x + dx, from_y + dy);
                let d = ((x * x + y * y) as f32).sqrt();
                if d < distance[j] && enter[j] {
                    distance[j] = d;
                    queue.push_back((j, x, y));
                }
            }
        }
        distance
    }

    fn found(&self, store: &StrokeStore, region: Vec<bool>, label: u32) -> Found {
        // How far the region may grow below what is on the pixel.
        let reach = |i: usize| {
            let other = self.labels[i];
            if other == label || height_of(other) <= height_of(label) {
                // The fill would cover it
                0.0
            } else if is_ink(other) {
                UNDER_INK
            } else {
                UNDER_AREA
            }
        };
        let shared: Vec<bool> = (0..region.len()).map(|i| reach(i) > 0.0).collect();
        let open: Vec<bool> = (0..region.len()).map(|i| region[i] || shared[i]).collect();
        let rest: Vec<bool> = open.iter().map(|open| !open).collect();
        let to_region = self.spread(&region, &shared, UNDER_INK);
        let to_rest = self.spread(&rest, &open, UNDER_INK);
        // Changes its sign shortly before the other side of the outline.
        let value = |i: usize| {
            if region[i] {
                to_rest[i]
            } else if shared[i] {
                (to_rest[i] - to_region[i].min(CLOSE_TO_REST)).min(reach(i) - to_region[i])
            } else {
                -1.0
            }
        };
        let inside: Vec<bool> = (0..region.len())
            .map(|i| region[i] || (shared[i] && value(i) > 0.0))
            .collect();
        let rings = trace(self.width, self.height, &inside, value)
            .into_iter()
            .map(|ring| {
                ring.into_iter()
                    .map(|p| self.origin + p / self.scale)
                    .collect()
            })
            .collect();
        let rings = simplified(rings, 0.12 / self.scale);
        if rings.is_empty() {
            return Found::Nothing;
        }
        Found::Area {
            rings,
            on: self.key(label),
            below: self.lowest_ink(store, |i| inside[i]),
        }
    }

    /// The first stroke on the layer with visible ink or text on the pixels.
    fn lowest_ink(&self, store: &StrokeStore, on: impl Fn(usize) -> bool) -> Option<StrokeKey> {
        let lowest = (0..self.labels.len())
            .filter(|&i| is_ink(self.labels[i]) && on(i))
            .map(|i| self.labels[i])
            .min();
        let is_text_there = |key: StrokeKey| {
            let Some(Stroke::TextStroke(text)) = store.get_stroke_ref(key) else {
                return false;
            };
            let center = ((text.bounds().center() - self.origin) * self.scale).floor();
            let size = Vector2::new(self.width as f64, self.height as f64);
            center.min_element() >= 0.0
                && (size - center).min_element() > 0.0
                && on(center.y as usize * self.width + center.x as usize)
        };
        let end = lowest.map_or(self.keys.len(), |label| height_of(label) as usize - 1);
        self.keys[..end]
            .iter()
            .copied()
            .find(|&key| is_text_there(key))
            .or_else(|| lowest.and_then(|label| self.key(label)))
    }
}

/// The body of a stroke without its texture or pattern, and whether that is ink or an area.
/// Images and text neither enclose anything nor are they filled.
fn shapes(stroke: &Stroke) -> Vec<(LabelShape, bool)> {
    use LabelShape::{EvenOdd, Line, NonZero, Stroke as Outline};
    let is_visible = |color: Option<rnote_compose::Color>| color.is_some_and(|c| c.a > 0.0);
    match stroke {
        Stroke::BrushStroke(brush) => {
            let (curve, nib) = match &brush.style {
                Style::Smooth(style) => (style.pressure_curve, style.nib),
                Style::Textured(style) if style.erases => return vec![],
                Style::Textured(style) => (style.pressure_curve, None),
                Style::Rough(_) => (PressureCurve::Const, None),
            };
            let points = brush.path.ink_line(brush.style.stroke_width(), curve, nib);
            let points = points
                .into_iter()
                .map(|(p, width)| (p.to_kurbo_point(), width));
            vec![(Line(points.collect()), true)]
        }
        Stroke::ShapeStroke(shape) => {
            let path = shape.outline_path();
            let mut shapes = vec![];
            if is_visible(shape.style.fill_color()) {
                shapes.push((NonZero(path.clone()), false));
            }
            if is_visible(shape.style.stroke_color()) {
                shapes.push((Outline(path, shape.style.stroke_width()), true));
            }
            shapes
        }
        Stroke::DiagramNode(node) => {
            let path = node.outline_path();
            vec![
                (NonZero(path.clone()), false),
                (Outline(path, node.style.stroke_width), true),
            ]
        }
        Stroke::DiagramConnector(connector) => {
            let outline = Outline(connector.outline_path(), connector.stroke_width);
            vec![(outline, true)]
        }
        Stroke::FillStroke(fill) => vec![(EvenOdd(fill.outline_path()), fill.is_ink)],
        Stroke::TextStroke(_) | Stroke::VectorImage(_) | Stroke::BitmapImage(_) => vec![],
    }
}

/// The lines around the pixels inside, which are those with a positive value, in pixels.
fn trace(
    width: usize,
    height: usize,
    inside: &[bool],
    value: impl Fn(usize) -> f32,
) -> Vec<Vec<Vector2>> {
    /// Smaller rings are noise.
    const RING_AREA_MIN: f64 = 3.0;
    let is_border = |x: usize, y: usize| x == 0 || y == 0 || x + 1 == width || y + 1 == height;
    let value = |x: usize, y: usize| {
        if is_border(x, y) {
            -1.0
        } else {
            value(y * width + x)
        }
    };
    let is_inside = |x: usize, y: usize| inside[y * width + x] && !is_border(x, y);
    // Every side of a square between four pixels that is crossed leads to the next one. A side is
    // twice the index of its first pixel, plus one if it is vertical.
    let mut next = BTreeMap::new();
    for y in 0..height.saturating_sub(1) {
        let mut left = [false; 2];
        for x in 0..width.saturating_sub(1) {
            let right = [is_inside(x + 1, y), is_inside(x + 1, y + 1)];
            let corners = [left[0], right[0], right[1], left[1]];
            left = right;
            if corners == [corners[0]; 4] {
                continue;
            }
            let i = y * width + x;
            let sides = [2 * i, 2 * (i + 1) + 1, 2 * (i + width), 2 * i + 1];
            for start in 0..4 {
                if !corners[start] && corners[(start + 1) % 4] {
                    let end = (start + 1..start + 4)
                        .find(|end| !corners[(end + 1) % 4])
                        .unwrap_or(start + 3);
                    next.insert(sides[start], sides[end % 4]);
                }
            }
        }
    }
    let crossing = |side: usize| {
        let (x, y) = (side / 2 % width, side / 2 / width);
        let (dx, dy) = if side.is_multiple_of(2) {
            (1, 0)
        } else {
            (0, 1)
        };
        let (a, b) = (f64::from(value(x, y)), f64::from(value(x + dx, y + dy)));
        let t = a / (a - b);
        Vector2::new(
            x as f64 + 0.5 + t * dx as f64,
            y as f64 + 0.5 + t * dy as f64,
        )
    };
    let mut rings = vec![];
    while let Some((first, mut side)) = next.pop_first() {
        let mut ring = vec![crossing(first)];
        while side != first {
            ring.push(crossing(side));
            let Some(after) = next.remove(&side) else {
                break;
            };
            side = after;
        }
        let ring = smoothed(ring);
        if signed_area(&ring).abs() >= RING_AREA_MIN {
            rings.push(ring);
        }
    }
    rings
}

/// Takes the steps of the pixels out of a ring.
fn smoothed(mut ring: Vec<Vector2>) -> Vec<Vector2> {
    for _ in 0..3 {
        let n = ring.len();
        ring = (0..n)
            .map(|i| (ring[(i + n - 1) % n] + ring[i] * 2.0 + ring[(i + 1) % n]) / 4.0)
            .collect();
    }
    ring
}

fn signed_area(ring: &[Vector2]) -> f64 {
    let ends = ring.iter().skip(1).chain(ring.first());
    let sum: f64 = ring.iter().zip(ends).map(|(a, b)| a.perp_dot(*b)).sum();
    sum * 0.5
}

#[cfg(test)]
mod tests;
