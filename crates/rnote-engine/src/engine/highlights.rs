//! A merged highlighter paints all the outlines of one RGBA color with one fill.
//! Keep the underlying strokes separate for selection, erasing and undo.
use crate::store::chrono_comp::StrokeLayer;
use crate::store::{LayerId, StrokeKey};
use crate::strokes::{BrushStroke, Stroke};
use kurbo::Affine;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use piet::RenderContext;
use rnote_compose::ext::{AabbExt, Vector2Ext};
use rnote_compose::penpath::Segment;
use rnote_compose::style::Composer;
use rnote_compose::style::smooth::{LineStyle, SmoothOptions};
use rnote_compose::{Color, PenPath, Style, shapes::Shapeable};
use rnote_frame::{Blend, Command, Frame, Texture};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::{Arc, Weak};

fn smooth_options(stroke: &Stroke) -> Option<&SmoothOptions> {
    let style = match stroke {
        Stroke::BrushStroke(b) => &b.style,
        Stroke::ShapeStroke(s) => &s.style,
        _ => return None,
    };
    match style {
        Style::Smooth(o) => Some(o),
        _ => None,
    }
}

fn options(stroke: &Stroke) -> Option<&SmoothOptions> {
    smooth_options(stroke).filter(|o| o.merge_highlights && o.stroke_color.is_some())
}

/// Compare at file precision so reopening a document preserves grouping.
fn color_key(c: Color) -> [i32; 4] {
    [c.r, c.g, c.b, c.a].map(|v| (v * 1000.).round() as i32)
}

fn outline(stroke: &Stroke, options: &SmoothOptions) -> kurbo::BezPath {
    match stroke {
        Stroke::BrushStroke(b) => b.path.ink_outline(options),
        Stroke::ShapeStroke(s) => PenPath::trace(s.shape.outline_path())
            .into_iter()
            .flat_map(|part| part.ink_outline(options))
            .collect(),
        _ => kurbo::BezPath::new(),
    }
}

pub(super) fn merged(stroke: &Stroke) -> bool {
    options(stroke).is_some()
}

pub(super) fn draw(cx: &mut rnote_render::RenderCx, strokes: &[Arc<Stroke>]) {
    let mut groups: Vec<(Color, kurbo::BezPath)> = Vec::new();
    for stroke in strokes {
        let Some(opts) = options(stroke) else {
            continue;
        };
        let color = opts.stroke_color.unwrap();
        let index = groups
            .iter()
            .position(|(c, _)| color_key(*c) == color_key(color))
            .unwrap_or_else(|| {
                groups.push((color, kurbo::BezPath::new()));
                groups.len() - 1
            });
        groups[index].1.extend(outline(stroke, opts));
    }
    for (color, path) in groups {
        cx.fill(path, &Into::<piet::Color>::into(color));
    }
}

/// Edge length of the tiles in physical pixels.
const TILE: i32 = 256;

/// Row and column of a tile. The first tile starts at the origin of the document, so that the
/// painted ink stays valid while the view moves.
type TilePos = (i32, i32);

/// The ink on the screen, kept so that a stroke being drawn only costs time for its new end and
/// moving the view only for the tiles that become visible.
#[derive(Debug)]
pub(super) struct Cache {
    pixels: PixelGrid,
    /// One for every color on every drawing layer.
    merged: Vec<InkLayer>,
    /// Strokes being drawn that don't merge with others.
    live: HashMap<StrokeKey, InkLayer>,
}

/// The physical pixels, counted from the origin of the document.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PixelGrid {
    zoom: f64,
    scale_factor: f64,
}

/// The part of the pixel grid that is on the screen.
struct View {
    pixels: PixelGrid,
    /// The pixel in the top left corner of the surface.
    origin: kurbo::Vec2,
    rows: Range<i32>,
    columns: Range<i32>,
}

struct LayerStroke {
    key: StrokeKey,
    stroke: Arc<Stroke>,
    bounds: Aabb,
}

// StrokeStore uses Arc::make_mut. Weak references detect edits without retaining
// removed strokes or forcing a deep copy on every pen sample.
#[derive(Debug)]
struct PaintedStroke {
    stroke: Weak<Stroke>,
    bounds: Aabb,
    width: f64,
    n_segments: usize,
    start: Vector2,
    end: Vector2,
    /// Painted bit by bit, which looks slightly different than filling it as a whole.
    in_parts: bool,
}

#[derive(Debug)]
struct Tile {
    /// How much of every pixel is covered by ink.
    coverage: Vec<u8>,
    texture: Texture,
}

/// Strokes that are filled together with a single color.
#[derive(Debug)]
struct InkLayer {
    drawing_layer: LayerId,
    color: Color,
    strokes: HashMap<StrokeKey, PaintedStroke>,
    /// The painted tiles, which are none if there is no ink on them.
    tiles: BTreeMap<TilePos, Option<Tile>>,
}

impl PixelGrid {
    fn rect(&self, bounds: Aabb) -> kurbo::Rect {
        self.transform()
            .transform_rect_bbox(bounds.to_kurbo_rect())
            .inflate(1., 1.)
            .expand()
    }

    fn transform(&self) -> Affine {
        Affine::scale(self.scale_factor * self.zoom)
    }
}

impl View {
    fn shows(&self, (row, column): TilePos) -> bool {
        self.rows.contains(&row) && self.columns.contains(&column)
    }

    fn all_tiles(&self) -> impl Iterator<Item = TilePos> + use<> {
        let columns = self.columns.clone();
        self.rows
            .clone()
            .flat_map(move |row| columns.clone().map(move |column| (row, column)))
    }

    /// The visible tiles touched by the area, which is given in pixels.
    fn tiles(&self, area: kurbo::Rect) -> impl Iterator<Item = TilePos> + use<> {
        let touched = |from: f64, to: f64, visible: &Range<i32>| {
            let tile = f64::from(TILE);
            ((from / tile).floor() as i32).max(visible.start)
                ..((to / tile).ceil() as i32).min(visible.end)
        };
        let columns = touched(area.x0, area.x1, &self.columns);
        touched(area.y0, area.y1, &self.rows)
            .flat_map(move |row| columns.clone().map(move |column| (row, column)))
    }

    /// The area of all visible tiles in document coordinates.
    fn bounds(&self) -> Aabb {
        let to_document = f64::from(TILE) / (self.pixels.scale_factor * self.pixels.zoom);
        let corner = |row: i32, column: i32| Vector2::new(column.into(), row.into()) * to_document;
        Aabb::new(
            corner(self.rows.start, self.columns.start),
            corner(self.rows.end, self.columns.end),
        )
    }
}

impl PaintedStroke {
    fn new(stroke: &LayerStroke, options: &SmoothOptions) -> Self {
        let (n_segments, start, end) = match stroke.stroke.as_ref() {
            Stroke::BrushStroke(b) => (
                b.path.segments.len(),
                b.path.start.pos,
                b.path
                    .segments
                    .last()
                    .map_or(b.path.start, Segment::end)
                    .pos,
            ),
            _ => (0, Vector2::ZERO, Vector2::ZERO),
        };
        Self {
            stroke: Arc::downgrade(&stroke.stroke),
            bounds: stroke.bounds,
            width: options.stroke_width,
            n_segments,
            start,
            end,
            in_parts: false,
        }
    }

    /// The part that is not painted yet, if the stroke only got longer.
    fn added_part(&self, stroke: &Stroke, options: &SmoothOptions) -> Option<PenPath> {
        let Stroke::BrushStroke(BrushStroke { path, .. }) = stroke else {
            return None;
        };
        let painted = path.segments.get(..self.n_segments)?;
        let last = painted.last()?.end();
        (options.line_style == LineStyle::Solid
            && options.stroke_width == self.width
            && path.start.pos == self.start
            && last.pos == self.end
            // A resting pen leaves a dot, which isn't part of the line that follows.
            && painted.iter().any(|segment| segment.end().pos != self.start))
        .then(|| PenPath::new_w_segments(last, path.segments[self.n_segments..].iter().copied()))
    }
}

impl InkLayer {
    fn new(drawing_layer: LayerId, color: Color) -> Self {
        Self {
            drawing_layer,
            color,
            strokes: HashMap::new(),
            tiles: BTreeMap::new(),
        }
    }

    /// Paints what is missing on the visible tiles. The strokes are all those touching them.
    fn update(
        &mut self,
        view: &View,
        strokes: &[LayerStroke],
        is_live: impl Fn(StrokeKey) -> bool,
    ) -> anyhow::Result<()> {
        self.tiles.retain(|&tile, _| view.shows(tile));

        let mut before = std::mem::take(&mut self.strokes);
        let mut outdated = vec![];
        for stroke in strokes {
            let Some(options) = smooth_options(&stroke.stroke) else {
                continue;
            };
            let painted = before.remove(&stroke.key);
            let current = match painted {
                Some(painted)
                    if painted.stroke.as_ptr() == Arc::as_ptr(&stroke.stroke)
                        && (!painted.in_parts || is_live(stroke.key)) =>
                {
                    painted
                }
                painted => {
                    let added = painted
                        .as_ref()
                        .filter(|_| is_live(stroke.key))
                        .and_then(|painted| painted.added_part(&stroke.stroke, options));
                    let in_parts = added.is_some();
                    match added {
                        Some(part) if part.segments.is_empty() => {}
                        Some(part) => self.paint_added(
                            view,
                            part.ink_outline(options),
                            part.composed_bounds(options),
                        )?,
                        None => {
                            outdated.push(stroke.bounds);
                            outdated.extend(painted.map(|painted| painted.bounds));
                        }
                    }
                    PaintedStroke {
                        in_parts,
                        ..PaintedStroke::new(stroke, options)
                    }
                }
            };
            self.strokes.insert(stroke.key, current);
        }
        outdated.extend(before.into_values().map(|painted| painted.bounds));
        for bounds in outdated {
            for tile in view.tiles(view.pixels.rect(bounds)) {
                self.tiles.remove(&tile);
            }
        }
        self.paint_missing(view, strokes)
    }

    /// Every tile is rasterized on its own, so its pixels don't depend on where the view was before.
    fn paint_missing(&mut self, view: &View, strokes: &[LayerStroke]) -> anyhow::Result<()> {
        let mut outlines: HashMap<StrokeKey, kurbo::BezPath> = HashMap::new();
        for (row, column) in view.all_tiles() {
            if self.tiles.contains_key(&(row, column)) {
                continue;
            }
            self.tiles.insert((row, column), None);
            let size = f64::from(TILE);
            let corner = (f64::from(column) * size, f64::from(row) * size);
            let area = kurbo::Rect::from_origin_size(corner, (size, size));
            let mut path = kurbo::BezPath::new();
            for stroke in strokes {
                if let Some(options) = smooth_options(&stroke.stroke)
                    && view.pixels.rect(stroke.bounds).overlaps(area)
                {
                    let outline = outlines
                        .entry(stroke.key)
                        .or_insert_with(|| outline(&stroke.stroke, options));
                    path.extend(outline.iter());
                }
            }
            if !path.is_empty() {
                self.paint(view, path, area)?;
            }
        }
        Ok(())
    }

    /// Adds the end of a stroke being drawn. The bounds are in document coordinates.
    fn paint_added(
        &mut self,
        view: &View,
        path: kurbo::BezPath,
        bounds: Aabb,
    ) -> anyhow::Result<()> {
        let tile = f64::from(TILE);
        let visible = kurbo::Rect::new(
            f64::from(view.columns.start) * tile,
            f64::from(view.rows.start) * tile,
            f64::from(view.columns.end) * tile,
            f64::from(view.rows.end) * tile,
        );
        let area = view.pixels.rect(bounds);
        if !area.overlaps(visible) {
            return Ok(());
        }
        self.paint(view, path, area.intersect(visible))
    }

    /// Adds the filled path to the painted tiles in the area.
    fn paint(
        &mut self,
        view: &View,
        path: kurbo::BezPath,
        area: kurbo::Rect,
    ) -> anyhow::Result<()> {
        let pixels = rnote_render::render_raster(
            area.width() as u32,
            area.height() as u32,
            Affine::translate(-area.origin().to_vec2()) * view.pixels.transform(),
            |cx| {
                cx.fill(path, &piet::Color::WHITE);
                Ok(())
            },
        )?;

        let (left, top) = (area.x0 as i32, area.y0 as i32);
        let (right, bottom) = (left + pixels.width as i32, top + pixels.height as i32);
        for (row, column) in view.tiles(area) {
            let Some(tile) = self.tiles.get_mut(&(row, column)) else {
                continue;
            };
            let (x0, y0) = (column * TILE, row * TILE);
            let (from, to) = (left.max(x0), right.min(x0 + TILE));
            let mut coverage = None;
            for y in top.max(y0)..bottom.min(y0 + TILE) {
                let start = ((y - top) * pixels.width as i32 + from - left) as usize * 4;
                let painted = &pixels.data[start..start + (to - from) as usize * 4];
                if painted.iter().all(|&v| v == 0) {
                    continue;
                }
                let coverage = coverage.get_or_insert_with(|| {
                    tile.take()
                        .map_or_else(|| vec![0; (TILE * TILE) as usize], |tile| tile.coverage)
                });
                let start = ((y - y0) * TILE + from - x0) as usize;
                for (old, new) in coverage[start..]
                    .iter_mut()
                    .zip(painted.iter().skip(3).step_by(4))
                {
                    *old = (*old).max(*new);
                }
            }
            if let Some(coverage) = coverage {
                let texture = tile_texture(&coverage, self.color);
                *tile = Some(Tile { coverage, texture });
            }
        }
        Ok(())
    }

    fn push_to_frame(&self, frame: &mut Frame, view: &View) {
        for (&(row, column), tile) in &self.tiles {
            let Some(tile) = tile else {
                continue;
            };
            let position = kurbo::Point::new((column * TILE).into(), (row * TILE).into());
            let size = (f64::from(TILE), f64::from(TILE));
            let rect = kurbo::Rect::from_origin_size(position - view.origin, size);
            frame.push(Command::Texture {
                texture: tile.texture.clone(),
                rect: rect.scale_from_origin(1. / view.pixels.scale_factor),
                transform: Affine::IDENTITY,
                blend: Blend::SourceOver,
            });
        }
    }
}

fn tile_texture(coverage: &[u8], color: Color) -> Texture {
    let shades: Vec<[u8; 4]> = (0..=255)
        .map(|covered| {
            let alpha = color.a * f64::from(covered);
            [color.r * alpha, color.g * alpha, color.b * alpha, alpha].map(|v| v.round() as u8)
        })
        .collect();
    let mut pixels = vec![0; coverage.len() * 4];
    for (pixel, &covered) in pixels.chunks_exact_mut(4).zip(coverage) {
        pixel.copy_from_slice(&shades[usize::from(covered)]);
    }
    Texture::new(TILE as u32, TILE as u32, pixels.into())
}

impl super::Engine {
    fn ink_view(&self, transform: Affine) -> View {
        let scale_factor = self.camera.scale_factor();
        let origin = (-transform.translation() * scale_factor).round();
        let end = origin + self.camera.size().to_kurbo_vec() * scale_factor;
        let tiles = |from: f64, to: f64| {
            let tile = f64::from(TILE);
            (from / tile).floor() as i32..(to / tile).ceil() as i32
        };
        View {
            pixels: PixelGrid {
                zoom: self.camera.total_zoom(),
                scale_factor,
            },
            origin,
            rows: tiles(origin.y, end.y),
            columns: tiles(origin.x, end.x),
        }
    }

    fn layer_stroke(&self, key: StrokeKey) -> Option<LayerStroke> {
        Some(LayerStroke {
            key,
            stroke: self.store.get_stroke_arc(key)?,
            bounds: self.store.stroke_bounds(key)?,
        })
    }

    /// Draws a stroke that is still being drawn and has to be filled as a whole.
    pub(super) fn push_live_ink(
        &self,
        frame: &mut Frame,
        key: StrokeKey,
        transform: Affine,
    ) -> anyhow::Result<()> {
        let Some(stroke) = self.layer_stroke(key) else {
            return Ok(());
        };
        let Some(color) = smooth_options(&stroke.stroke).and_then(|options| options.stroke_color)
        else {
            return Ok(());
        };
        let view = self.ink_view(transform);
        let mut cache = self.highlight_cache.lock().unwrap();
        let live = &mut Cache::for_pixels(&mut cache, view.pixels).live;
        if live
            .get(&key)
            .is_some_and(|layer| color_key(layer.color) != color_key(color))
        {
            live.remove(&key);
        }
        let layer = live
            .entry(key)
            .or_insert_with(|| InkLayer::new(LayerId::BASE, color));
        layer.update(&view, &[stroke], |_| true)?;
        layer.push_to_frame(frame, &view);
        Ok(())
    }

    /// Draws the merged highlights of a drawing layer. `visible` are their keys on the screen, as
    /// they are rendered.
    pub(super) fn push_highlights(
        &self,
        frame: &mut Frame,
        drawing_layer: LayerId,
        visible: Vec<StrokeKey>,
        transform: Affine,
    ) -> anyhow::Result<()> {
        let view = self.ink_view(transform);
        let mut cache = self.highlight_cache.lock().unwrap();
        let cache = Cache::for_pixels(&mut cache, view.pixels);
        cache.live.retain(|&key, _| self.store.has_live_ink(key));
        cache
            .merged
            .retain(|layer| self.store.layers().index(layer.drawing_layer).is_some());

        let color = |key| {
            self.store
                .get_stroke_ref(key)
                .and_then(options)
                .and_then(|options| options.stroke_color)
        };
        let mut groups: Vec<(Color, Vec<LayerStroke>)> = vec![];
        for color in visible.into_iter().filter_map(color) {
            if !groups
                .iter()
                .any(|(c, _)| color_key(*c) == color_key(color))
            {
                groups.push((color, vec![]));
            }
        }
        if !groups.is_empty() {
            // The tiles reach over the edge of the screen.
            for key in self
                .store
                .stroke_keys_as_rendered_intersecting_bounds(view.bounds())
            {
                if self.store.layer(key) != Some(StrokeLayer::Highlighter)
                    && self
                        .store
                        .drawing_layer(key)
                        .is_some_and(|layer| layer.id == drawing_layer)
                    && let Some(color) = color(key)
                    && let Some((_, group)) = groups
                        .iter_mut()
                        .find(|(c, _)| color_key(*c) == color_key(color))
                {
                    group.extend(self.layer_stroke(key));
                }
            }
        }

        let mut layers: Vec<_> = cache
            .merged
            .extract_if(.., |layer| layer.drawing_layer == drawing_layer)
            .collect();
        for (color, strokes) in groups {
            let mut layer = layers
                .iter()
                .position(|layer| color_key(layer.color) == color_key(color))
                .map_or_else(
                    || InkLayer::new(drawing_layer, color),
                    |i| layers.swap_remove(i),
                );
            layer.update(&view, &strokes, |key| self.store.has_live_ink(key))?;
            layer.push_to_frame(frame, &view);
            cache.merged.push(layer);
        }
        Ok(())
    }
}

impl Cache {
    fn for_pixels(cache: &mut Option<Self>, pixels: PixelGrid) -> &mut Self {
        if cache.as_ref().is_some_and(|cache| cache.pixels != pixels) {
            *cache = None;
        }
        cache.get_or_insert_with(|| Self {
            pixels,
            merged: vec![],
            live: HashMap::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use rnote_compose::penpath::Element;

    const SIZE: Vector2 = Vector2::new(700., 500.);

    fn marker(from: Vector2, to: Vector2, color: Color) -> Stroke {
        let mut options = SmoothOptions::default();
        options.merge_highlights = true;
        options.stroke_width = 20.;
        options.stroke_color = Some(color);
        let path = PenPath::try_from_elements([from, to].map(|p| Element::new(p, 0.7))).unwrap();
        Stroke::BrushStroke(BrushStroke::from_penpath(path, Style::Smooth(options)))
    }

    /// The colors of the merged highlights on every pixel of the surface.
    fn ink(engine: &Engine) -> Vec<[u8; 4]> {
        let scale = engine.camera.scale_factor();
        let (width, height) = ((SIZE.x * scale) as i32, (SIZE.y * scale) as i32);
        let mut ink = vec![[0; 4]; (width * height) as usize];
        let cache = engine.highlight_cache.lock().unwrap();
        let cache = cache.as_ref().unwrap();
        let mut frame = Frame::default();
        let transform =
            Affine::translate((-(engine.camera.offset() * scale).round() / scale).to_kurbo_vec());
        for layer in &cache.merged {
            layer.push_to_frame(&mut frame, &engine.ink_view(transform));
        }
        for command in &frame.commands {
            let Command::Texture { texture, rect, .. } = command else {
                panic!("unexpected {command:?}");
            };
            let (x0, y0) = ((rect.x0 * scale) as i32, (rect.y0 * scale) as i32);
            for (i, pixel) in texture.pixels.chunks(4).enumerate() {
                let (x, y) = (x0 + i as i32 % TILE, y0 + i as i32 / TILE);
                if (0..width).contains(&x) && (0..height).contains(&y) && pixel[3] > 0 {
                    ink[(y * width + x) as usize] = pixel.try_into().unwrap();
                }
            }
        }
        ink
    }

    #[test]
    fn kept_highlight_tiles_look_like_newly_painted_ones() {
        let yellow = Color::new(1., 1., 0., 0.4);
        let mut engine = Engine::default();
        let _ = engine.camera_set_size(SIZE);
        let _ = engine.set_scale_factor(1.25);
        let render = |engine: &Engine| {
            engine.render_frame(Aabb::new(Vector2::ZERO, SIZE));
            ink(engine)
        };
        let mut keys = vec![];
        for i in 0..40 {
            let from = Vector2::new(f64::from(i * 37 % 600), f64::from(i) * 45.);
            let to = from + Vector2::new(250., f64::from(i % 5) * 60. - 100.);
            let color = if i % 7 == 3 {
                Color::new(0., 1., 0., 0.4)
            } else {
                yellow
            };
            keys.push(engine.store.insert_stroke(marker(from, to, color), None));
        }
        let mut painted = 0;
        for step in 0..30 {
            let _ = engine.camera_set_offset(Vector2::new(
                f64::from(step % 9) * 13.3,
                f64::from(step) * 31.7,
            ));
            match step % 6 {
                1 => engine.store.set_trashed(keys[step as usize], true),
                3 => {
                    let offset = Vector2::new(40., 70.);
                    engine
                        .store
                        .translate_strokes(&keys[step as usize..][..1], offset);
                }
                5 => {
                    let from = engine.camera.viewport().center();
                    let stroke = marker(from, from + Vector2::splat(90.), yellow);
                    engine.store.insert_stroke(stroke, None);
                }
                _ => {}
            }
            let kept = render(&engine);
            *engine.highlight_cache.lock().unwrap() = None;
            assert!(kept == render(&engine), "step {step}");
            painted += kept.iter().filter(|pixel| pixel[3] > 0).count();

            // Restore tiles that were painted in earlier steps
            let offset = engine.camera.offset();
            let _ = engine.camera_set_offset(offset - Vector2::new(0., 31.7));
            render(&engine);
        }
        assert!(painted > 100_000);
    }

    #[test]
    fn a_drawn_highlight_is_repainted_exactly_once_it_is_finished() {
        use crate::pens::pensconfig::brushconfig::BrushStyle;
        use rnote_compose::penevent::PenEvent;
        use std::time::{Duration, Instant};

        let mut engine = Engine::default();
        let _ = engine.camera_set_size(SIZE);
        {
            let brush = &mut engine.config.write().pens_config.brush_config;
            brush.select(BrushStyle::Marker);
            brush.marker_options.merge_highlights = true;
        }
        let surface = Aabb::new(Vector2::ZERO, SIZE);
        let now = Instant::now();
        for i in 0..=100 {
            let t = f64::from(i) * 0.1;
            let element = Element::new(
                Vector2::new(300. + t.sin() * 200., 200. + (t * 2.3).cos() * 130.),
                0.5,
            );
            let modifier_keys = Default::default();
            let event = if i < 100 {
                PenEvent::Down {
                    element,
                    modifier_keys,
                }
            } else {
                PenEvent::Up {
                    element,
                    modifier_keys,
                }
            };
            let time = now + Duration::from_millis(5 * i as u64);
            let _ = engine.handle_pen_event(event, None, time);
            engine.render_frame(surface);
        }
        let key = engine.store.stroke_keys_unordered()[0];
        let task = futures::executor::block_on(engine.tasks_rx.as_mut().unwrap().recv()).unwrap();
        let _ = engine.handle_engine_task(task);
        assert!(!engine.store.has_live_ink(key));

        engine.render_frame(surface);
        let kept = ink(&engine);
        *engine.highlight_cache.lock().unwrap() = None;
        engine.render_frame(surface);
        assert!(kept.iter().any(|pixel| pixel[3] > 0));
        assert!(kept == ink(&engine));
    }
}
