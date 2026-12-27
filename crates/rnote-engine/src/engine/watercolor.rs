//! All watercolor strokes of a drawing layer share the same wet paper, so they are painted together.
//! Keep the underlying strokes separate for selection, erasing and undo.
use super::frame::push_image;
use crate::Image;
use crate::pens::pensconfig::brushconfig::BrushConfig;
use crate::store::{LayerId, StrokeKey};
use crate::strokes::Stroke;
use kurbo::Affine;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rayon::prelude::*;
use rnote_compose::penevent::{PenEvent, PenProgress};
use rnote_compose::penpath::Segment;
use rnote_compose::shapes::Shapeable;
use rnote_compose::style::PressureCurve;
use rnote_compose::style::textured::{
    Medium, PaintedImage, TexturedOptions, Wash, WashTile, WetBrush,
};
use rnote_compose::{PenPath, Style};
use rnote_frame::{Blend, Frame, Texture};
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

/// Time per frame for painting strokes that are not on the paper yet, e.g. after opening a file.
pub(super) const PAINTING_TIME: Duration = Duration::from_millis(12);
/// Strokes painted together when many are missing. More are faster in total, but block longer.
const BATCH: usize = 8;
/// Leave at most this time to pick a second colour and continue a wash after lifting the tip.
const WET_GRACE: Duration = Duration::from_secs(2);
/// After about this many steps a stroke with the default amount of water is dry.
const N_DRY_STEPS: u32 = 200;
/// Limit CPU work after a long pause or a slow frame.
const MAX_DRY_STEPS: usize = 3;
/// How many of the last strokes can be taken back without painting everything again.
const N_UNDOABLE: usize = 32;
/// Wet paint changes with every frame, so it is drawn with less detail.
const WET_SCALE_MAX: f64 = 2.;
/// The paint is too smooth to profit from a higher resolution.
const SCALE_MAX: f64 = 4.;

pub(super) fn is_watercolor(stroke: &Stroke) -> bool {
    stroke.watercolor_options().is_some()
}

/// Multiplied, paint tints what is below. On a dark background it would vanish.
pub(super) fn blend(background: rnote_compose::Color) -> Blend {
    if background.luma() < 0.5 {
        Blend::SourceOver
    } else {
        Blend::Multiply
    }
}

/// Paints the strokes in the given order and lets them dry.
pub(super) fn paint<'a>(strokes: impl IntoIterator<Item = &'a Stroke>) -> Wash {
    let mut wash = Wash::default();
    wash.paint_strokes(&strokes.into_iter().filter_map(paths).collect::<Vec<_>>());
    wash.dry_until(u16::MAX);
    wash
}

/// The paths the brush takes to paint the stroke.
fn paths(stroke: &Stroke) -> Option<(Vec<PenPath>, TexturedOptions)> {
    let mut options = stroke.watercolor_options()?.clone();
    let paths = match stroke {
        Stroke::BrushStroke(b) => vec![b.path.clone()],
        Stroke::ShapeStroke(s) => {
            options.pressure_curve = PressureCurve::Const;
            PenPath::trace(s.shape.outline_path())
        }
        _ => return None,
    };
    Some((paths, options))
}

/// Returns the brush if the stroke can become longer.
fn paint_stroke(wash: &mut Wash, stroke: &Stroke, options: &TexturedOptions) -> Option<WetBrush> {
    match stroke {
        Stroke::BrushStroke(b) => {
            let mut brush = wash.touch_down(b.path.start, options);
            wash.paint(&mut brush, &b.path.segments);
            Some(brush)
        }
        _ => {
            let (paths, options) = paths(stroke)?;
            for path in paths {
                wash.paint_path(&path, &options);
            }
            None
        }
    }
}

// StrokeStore uses Arc::make_mut. Weak references detect edits without retaining
// removed strokes or forcing a deep copy on every pen sample.
#[derive(Debug)]
struct PaintedStroke {
    key: StrokeKey,
    stroke: Weak<Stroke>,
    options: TexturedOptions,
    brush: Option<WetBrush>,
    n_segments: usize,
    start: Vector2,
    end: Vector2,
    /// The paper as it was before the stroke.
    before: Option<Wash>,
}

impl PaintedStroke {
    fn new(
        key: StrokeKey,
        stroke: &Arc<Stroke>,
        options: TexturedOptions,
        brush: Option<WetBrush>,
        before: Option<Wash>,
    ) -> Self {
        let mut painted = Self {
            key,
            stroke: Weak::new(),
            options,
            brush,
            n_segments: 0,
            start: Vector2::ZERO,
            end: Vector2::ZERO,
            before,
        };
        painted.remember(stroke);
        painted
    }

    fn is_unchanged(&self, key: StrokeKey, stroke: &Arc<Stroke>) -> bool {
        self.key == key && self.stroke.as_ptr() == Arc::as_ptr(stroke)
    }

    /// The new segments, if the stroke only got longer.
    fn added_segments<'a>(&self, key: StrokeKey, stroke: &'a Stroke) -> Option<&'a [Segment]> {
        let Stroke::BrushStroke(b) = stroke else {
            return None;
        };
        let painted = b.path.segments.get(..self.n_segments)?;
        let end = painted.last().map_or(b.path.start, Segment::end).pos;
        (self.key == key
            && stroke.watercolor_options() == Some(&self.options)
            && b.path.start.pos == self.start
            && end == self.end)
            .then(|| &b.path.segments[self.n_segments..])
    }

    fn remember(&mut self, stroke: &Arc<Stroke>) {
        self.stroke = Arc::downgrade(stroke);
        if let Stroke::BrushStroke(b) = stroke.as_ref() {
            self.n_segments = b.path.segments.len();
            self.start = b.path.start.pos;
            self.end = b
                .path
                .segments
                .last()
                .map_or(b.path.start, Segment::end)
                .pos;
        }
    }
}

/// How fast the simulation advances between strokes, irrespective of the display refresh rate.
///
/// Only the pace depends on the settings, so that the picture can be painted again without them.
#[derive(Debug, Clone, Copy)]
struct DryingPace {
    /// Until the first step.
    grace: Duration,
    step: Duration,
}

impl DryingPace {
    fn new(drying_time: f64) -> Self {
        let time = Duration::from_secs_f64(
            drying_time.clamp(BrushConfig::DRYING_TIME_MIN, BrushConfig::DRYING_TIME_MAX),
        );
        let grace = WET_GRACE.min(time / 3);
        Self {
            grace,
            step: (time - grace) / N_DRY_STEPS,
        }
    }
}

#[derive(Debug)]
struct ShownTile {
    tile: WashTile,
    scale: f64,
    image: Image,
    texture: Texture,
}

type ShownTiles = HashMap<(i32, i32), ShownTile>;

/// Renders the tiles that changed and forgets all that are not in the list.
fn refresh(
    shown: &mut ShownTiles,
    tiles: HashMap<(i32, i32), (WashTile, f64)>,
    viewport: Aabb,
    render: impl Fn((i32, i32), f64) -> PaintedImage + Sync,
) -> anyhow::Result<()> {
    shown.retain(|index, _| tiles.contains_key(index));
    let outdated: Vec<_> = tiles
        .into_iter()
        .filter(|(index, _)| Wash::tile_bounds(*index).intersects(&viewport))
        .filter(|(index, (tile, scale))| {
            shown
                .get(index)
                .is_none_or(|shown| shown.scale != *scale || shown.tile != *tile)
        })
        .collect();
    let rendered: Vec<_> = outdated
        .into_par_iter()
        .map(|(index, (tile, scale))| {
            let image = Image::from(render(index, scale));
            let texture = image.to_texture()?;
            let shown = ShownTile {
                tile,
                scale,
                image,
                texture,
            };
            Ok((index, shown))
        })
        .collect::<anyhow::Result<_>>()?;
    shown.extend(rendered);
    Ok(())
}

/// The paper of every drawing layer with watercolor.
pub(super) type Paintings = HashMap<LayerId, Painting>;

/// The paper with the watercolor strokes of a drawing layer.
#[derive(Debug, Default)]
pub(super) struct Painting {
    wash: Wash,
    next_dry_step: Option<Instant>,
    strokes: Vec<PaintedStroke>,
    /// Whether there was not enough time to paint all strokes.
    is_behind: bool,
    /// Whether to show the strokes one by one while painting them.
    shows_progress: bool,
    shown: ShownTiles,
    /// The view of the water above the paint, empty while it is off.
    shown_water: ShownTiles,
}

impl Painting {
    fn schedule(&mut self, now: Instant, paused: bool, pace: DryingPace) {
        if paused || self.is_behind || !self.wash.is_wet() {
            self.next_dry_step = None;
        } else {
            self.next_dry_step.get_or_insert(now + pace.grace);
        }
    }

    fn next_frame(&self, now: Instant) -> Option<Duration> {
        if self.is_behind {
            Some(Duration::ZERO)
        } else {
            self.next_dry_step
                .map(|step| step.saturating_duration_since(now))
        }
    }

    pub(super) fn clear_images(&mut self) {
        self.shown.clear();
        self.shown_water.clear();
    }

    #[cfg(test)]
    pub(super) fn pixels(&self) -> Vec<u8> {
        let mut tiles: Vec<_> = self.wash.tiles().map(|(index, _)| index).collect();
        tiles.sort_unstable();
        let tile = |index| self.wash.render_tile(index, 1., 1.).pixels;
        tiles.into_iter().flat_map(tile).collect()
    }

    /// How long a stroke that begins now has to let the others dry before it.
    fn rest(&self) -> u16 {
        if self.wash.is_wet() {
            self.wash.rest()
        } else {
            u16::MAX
        }
    }

    fn dry(&mut self, now: Instant, pace: DryingPace) {
        let Some(mut next) = self.next_dry_step else {
            return;
        };
        for _ in 0..MAX_DRY_STEPS {
            if now < next {
                break;
            }
            self.wash.dry_step();
            if !self.wash.is_wet() {
                self.next_dry_step = None;
                return;
            }
            next += pace.step;
        }
        self.next_dry_step = Some(next);
    }

    /// Brings the paper up to date with the strokes, as far as possible until the deadline.
    fn update(&mut self, strokes: &[(StrokeKey, Arc<Stroke>)], deadline: Option<Instant>) {
        self.keep_unchanged(strokes);
        self.shows_progress |= self.shown.is_empty();
        self.is_behind = false;
        while let Some((key, stroke)) = strokes.get(self.strokes.len()) {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                self.is_behind = true;
                return;
            }
            let n_missing = strokes.len() - self.strokes.len();
            if n_missing >= BATCH + N_UNDOABLE && self.is_in_time_for(stroke) {
                self.paint_batch(&strokes[self.strokes.len()..][..BATCH]);
            } else {
                self.paint_next(*key, stroke);
            }
        }
        self.shows_progress = false;
    }

    /// Takes back everything from the first stroke that was changed on.
    fn keep_unchanged(&mut self, strokes: &[(StrokeKey, Arc<Stroke>)]) {
        let n_unchanged = self
            .strokes
            .iter()
            .zip(strokes)
            .take_while(|(painted, (key, stroke))| painted.is_unchanged(*key, stroke))
            .count();
        // A whole stroke may arrive between two frames. Restart the grace period
        // even if the pen is already up when the first samples are rendered.
        if n_unchanged != self.strokes.len() || n_unchanged != strokes.len() {
            self.next_dry_step = None;
        }
        if n_unchanged + 1 == self.strokes.len()
            && let Some((key, stroke)) = strokes.get(n_unchanged)
            && let Some(painted) = self.strokes.last_mut()
            && let Some(added) = painted.added_segments(*key, stroke)
            && let Some(brush) = &mut painted.brush
        {
            if !added.is_empty() {
                self.wash.paint(brush, added);
            }
            painted.remember(stroke);
        } else {
            self.take_back(n_unchanged);
        }
    }

    fn take_back(&mut self, n_kept: usize) {
        if n_kept >= self.strokes.len() {
            return;
        }
        match self.strokes[n_kept].before.take() {
            Some(before) => {
                self.wash = before;
                self.strokes.truncate(n_kept);
            }
            None => {
                self.wash = Wash::default();
                self.strokes.clear();
            }
        }
    }

    /// Whether the paper is not yet drier than it was when the stroke was drawn.
    fn is_in_time_for(&self, stroke: &Stroke) -> bool {
        self.strokes.is_empty()
            || stroke
                .watercolor_options()
                .is_none_or(|options| self.wash.rest() <= options.rest)
    }

    /// Paints strokes that are too old to be taken back one by one.
    fn paint_batch(&mut self, strokes: &[(StrokeKey, Arc<Stroke>)]) {
        let painted: Vec<_> = strokes.iter().filter_map(|(_, s)| paths(s)).collect();
        self.wash.paint_strokes(&painted);
        for ((key, stroke), (_, options)) in strokes.iter().zip(painted) {
            self.strokes
                .push(PaintedStroke::new(*key, stroke, options, None, None));
        }
    }

    fn paint_next(&mut self, key: StrokeKey, stroke: &Arc<Stroke>) {
        let Some(options) = stroke.watercolor_options() else {
            return;
        };
        if !self.is_in_time_for(stroke) {
            // The paper is already drier than it was when the stroke was drawn, e.g. after a redo.
            // Without the last stroke, the caller paints it again and then gets here in time.
            self.take_back(self.strokes.len() - 1);
            return;
        }
        self.wash.dry_until(options.rest);
        let before = self.wash.clone();
        let brush = paint_stroke(&mut self.wash, stroke, options);
        let painted = PaintedStroke::new(key, stroke, options.clone(), brush, Some(before));
        self.strokes.push(painted);
        if let Some(i) = self.strokes.len().checked_sub(N_UNDOABLE + 1) {
            self.strokes[i].before = None;
        }
    }

    /// Renders the visible tiles that changed.
    fn show(&mut self, viewport: Aabb, image_scale: f64, show_water: bool) -> anyhow::Result<()> {
        if self.is_behind && !self.shows_progress {
            return Ok(());
        }
        let wash = &self.wash;
        let scale = image_scale.min(SCALE_MAX);
        let wet_scale = scale.min(WET_SCALE_MAX);
        let tiles = wash.tiles().map(|(index, tile)| {
            let is_wet = wash.is_tile_wet(index);
            (index, (tile, if is_wet { wet_scale } else { scale }))
        });
        refresh(
            &mut self.shown,
            tiles.collect(),
            viewport,
            |index, scale| wash.render_tile(index, scale, 1.),
        )?;
        let wet = wash
            .tiles()
            .filter(|(index, _)| show_water && wash.is_tile_wet(*index))
            .map(|(index, tile)| (index, (tile, wet_scale)));
        refresh(
            &mut self.shown_water,
            wet.collect(),
            viewport,
            |index, scale| wash.render_water(index, scale),
        )
    }
}

impl super::Engine {
    /// Whether watercolor will change without further input.
    pub fn is_watercolor_changing(&self) -> bool {
        self.watercolor_frame_delay().is_some()
    }

    /// The canvas can sleep while the artist is choosing a second colour.
    pub fn watercolor_frame_delay(&self) -> Option<Duration> {
        let now = Instant::now();
        let paintings = self.watercolor.lock().unwrap();
        self.shown_layers()
            .filter_map(|id| paintings.get(&id)?.next_frame(now))
            .min()
    }

    fn drying_pace(&self) -> DryingPace {
        DryingPace::new(self.config.read().pens_config.brush_config.drying_time)
    }

    fn drying_paused(&self) -> bool {
        // Strokes record the elapsed simulation steps between them, never during them.
        self.penholder.current_pen_progress() == PenProgress::InProgress
            || self.config.read().pens_config.brush_config.keep_wet
    }

    pub(super) fn dry_watercolor(&mut self) {
        if self.drying_paused() {
            return;
        }
        let now = Instant::now();
        let pace = self.drying_pace();
        let shown: Vec<_> = self.shown_layers().collect();
        let paintings = self.watercolor.get_mut().unwrap();
        for id in shown {
            if let Some(painting) = paintings.get_mut(&id) {
                painting.dry(now, pace);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn step_watercolor(&mut self) {
        let pace = self.drying_pace();
        for painting in self.watercolor.get_mut().unwrap().values_mut() {
            if let Some(next) = painting.next_dry_step {
                painting.dry(next, pace);
            }
        }
    }

    /// Lets a new watercolor stroke or erased part remember how wet the paper is.
    pub(super) fn prepare_watercolor(&mut self, event: &PenEvent) {
        if matches!(event, PenEvent::Down { .. })
            && self.penholder.current_pen_progress() != PenProgress::InProgress
        {
            let active = self.store.active_layer().id;
            let rest = self
                .watercolor
                .get_mut()
                .unwrap()
                .get(&active)
                .map_or(u16::MAX, Painting::rest);
            let pens = &mut self.config.write().pens_config;
            let stays_wet = pens.brush_config.stays_wet_while_painting();
            pens.eraser_config.watercolor_rest = rest;
            pens.eraser_config.watercolor_stays_wet = stays_wet;
            if let Some(Style::Textured(options)) = pens.brush_config.library_style_mut()
                && options.medium == Medium::Watercolor
            {
                options.rest = rest;
                options.stays_wet = stays_wet;
            }
        }
    }

    fn shown_layers(&self) -> impl Iterator<Item = LayerId> + '_ {
        let layers = self.store.layers().iter();
        layers.filter(|layer| layer.visible).map(|layer| layer.id)
    }

    /// Draws the watercolor of a drawing layer. `strokes` are all that are on it.
    pub(super) fn push_watercolor(
        &self,
        frame: &mut Frame,
        drawing_layer: LayerId,
        strokes: &[(StrokeKey, Arc<Stroke>)],
        deadline: Instant,
        transform: Affine,
    ) -> anyhow::Result<()> {
        let paused = !strokes.is_empty() && self.drying_paused();
        let mut paintings = self.watercolor.lock().unwrap();
        if strokes.is_empty() {
            paintings.remove(&drawing_layer);
            return Ok(());
        }
        let painting = paintings.entry(drawing_layer).or_default();
        let viewport = self.camera.viewport();
        painting.update(strokes, Some(deadline));
        painting.schedule(Instant::now(), paused, self.drying_pace());
        let show_water = self.config.read().pens_config.brush_config.show_water;
        painting.show(viewport, self.camera.image_scale(), show_water)?;
        let blend = blend(self.document.config.background.color);
        for (tiles, blend) in [
            (&painting.shown, blend),
            (&painting.shown_water, Blend::SourceOver),
        ] {
            for (index, shown) in tiles {
                if Wash::tile_bounds(*index).intersects(&viewport) {
                    push_image(frame, &shown.image, &shown.texture, transform, blend);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::pens::PenStyle;
    use crate::pens::pensconfig::brushconfig::BrushStyle;
    use crate::pens::pensconfig::eraserconfig::EraserStyle;
    use rnote_compose::penpath::Element;
    use std::collections::HashSet;

    fn draw(engine: &mut Engine, y: f64, slope: f64) {
        let element = |i: i32| {
            let x = f64::from(i) * 4.;
            Element::new(Vector2::new(100. + x, y + x * slope), 0.7)
        };
        let now = Instant::now();
        for i in 0..40 {
            let event = PenEvent::Down {
                element: element(i),
                modifier_keys: HashSet::new(),
            };
            let time = now + Duration::from_millis(5 * i as u64);
            let _ = engine.handle_pen_event(event, None, time);
            render(engine);
        }
        let event = PenEvent::Up {
            element: element(39),
            modifier_keys: HashSet::new(),
        };
        let _ = engine.handle_pen_event(event, None, now + Duration::from_millis(200));
        render(engine);
    }

    fn render(engine: &Engine) {
        engine.render_frame(Aabb::new(Vector2::ZERO, Vector2::new(600., 400.)));
    }

    fn wait(engine: &mut Engine, n_frames: usize) {
        for _ in 0..n_frames {
            engine.step_watercolor();
            render(engine);
        }
    }

    #[test]
    fn exported_areas_show_the_watercolor_where_it_is_on_the_page() {
        let mut engine = engine();
        draw(&mut engine, 120., 0.);
        let image = |mins: Vector2| {
            let bounds = Aabb::new(mins, Vector2::new(300., 200.));
            let content = engine.extract_document_content().with_bounds(bounds);
            let svg = content.gen_svg(false, false, false, 10.).unwrap().unwrap();
            let image = svg.gen_image(1.).unwrap();
            move |pos: Vector2| {
                let pos = pos - mins + Vector2::splat(10.);
                let i = (pos.y as usize * image.pixel_width as usize + pos.x as usize) * 4;
                image.data[i..i + 4].to_vec()
            }
        };
        let (page, area) = (image(Vector2::ZERO), image(Vector2::new(90., 70.)));
        let painted = Vector2::new(180., 120.);
        assert_ne!(page(painted)[3], 0);
        assert_eq!(area(painted), page(painted));
        assert_eq!(area(Vector2::new(180., 80.))[3], 0);
    }

    #[test]
    fn exported_watercolor_has_no_seams_between_tiles() {
        let mut engine = engine();
        draw(&mut engine, 120., 0.);
        let bounds = Aabb::new(Vector2::ZERO, Vector2::new(300., 200.));
        let content = engine.extract_document_content().with_bounds(bounds);
        let svg = content.gen_svg(false, false, false, 0.).unwrap().unwrap();
        assert_eq!(svg.svg_data.matches("<image").count(), 1);
        let image = svg.gen_image(1.37).unwrap();
        let alpha = |x: f64| {
            let y = (120. * 1.37) as usize;
            image.data[(y * image.pixel_width as usize + (x * 1.37) as usize) * 4 + 3]
        };
        // Where one tile ends and the next starts
        let around = alpha(188.).min(alpha(196.));
        assert!(
            alpha(192.) >= around - around / 6,
            "{} {around}",
            alpha(192.)
        );
    }

    /// The picture after everything has dried.
    fn dried(engine: &mut Engine) -> Vec<u8> {
        while engine.is_watercolor_changing() {
            wait(engine, 1);
        }
        pixels(&engine.watercolor.lock().unwrap()[&LayerId::BASE].wash)
    }

    fn pixels(wash: &Wash) -> Vec<u8> {
        let tiles: Vec<_> = wash.tiles().map(|(index, _)| index).collect();
        tiles
            .into_iter()
            .flat_map(|index| wash.render_tile(index, 1., 1.).pixels)
            .collect()
    }

    fn engine() -> Engine {
        let mut engine = Engine::default();
        let _ = engine.camera_set_size(Vector2::new(600., 400.));
        engine
            .config
            .write()
            .pens_config
            .brush_config
            .select(BrushStyle::Watercolor);
        engine
    }

    #[test]
    #[ignore = "visual review: set RNOTE_WASH_PREVIEW to the destination PNG"]
    fn watercolor_preview() {
        use rnote_compose::Color;
        const SCALE: u32 = 3;
        const SIDE: u32 = 192 * SCALE;
        let mut sheet = image::RgbImage::from_pixel(3 * SIDE, SIDE, image::Rgb([255; 3]));
        let mut wash = Wash::default();
        let stroke = |wash: &mut Wash, color, y: f64, slope: f64, width: f64, erases| {
            let options = TexturedOptions {
                stroke_color: Some(color),
                stroke_width: width,
                medium: Medium::Watercolor,
                water: 1.5,
                erases,
                pressure_curve: PressureCurve::Sqrt,
                ..Default::default()
            };
            let path = PenPath::try_from_elements((0..=96).map(|i| {
                let t = f64::from(i) / 96.;
                let x = 33. + t * 126.;
                let y = y + slope * (x - 96.) + (t * 6.).sin() * 6.;
                let pressure = if erases {
                    1.
                } else {
                    0.18 + 0.82 * (t * std::f64::consts::PI).sin()
                };
                Element::new(Vector2::new(x, y), pressure)
            }))
            .unwrap();
            wash.paint_path(&path, &options);
        };
        stroke(
            &mut wash,
            Color::new(0.03, 0.27, 0.65, 1.),
            72.,
            -0.46,
            57.,
            false,
        );
        stroke(
            &mut wash,
            Color::new(0.05, 0.68, 0.56, 1.),
            98.,
            -0.36,
            55.,
            false,
        );
        stroke(
            &mut wash,
            Color::new(0.99, 0.55, 0.08, 1.),
            123.,
            -0.39,
            43.,
            false,
        );
        for panel in 0..3 {
            if panel == 1 {
                wash.dry_until(u16::MAX);
            }
            if panel == 2 {
                stroke(&mut wash, Color::BLACK, 81., 0.66, 12., true);
                stroke(&mut wash, Color::BLACK, 99., 0.66, 2., true);
                wash.dry_until(u16::MAX);
            }
            for tx in 0..3 {
                for ty in 0..3 {
                    let tile = wash.render_tile((tx, ty), f64::from(SCALE), 1.);
                    for (i, p) in tile.pixels.chunks_exact(4).enumerate() {
                        let x = panel * SIDE + tx as u32 * tile.width + i as u32 % tile.width;
                        let y = ty as u32 * tile.height + i as u32 / tile.width;
                        sheet.put_pixel(
                            x,
                            y,
                            image::Rgb([p[0], p[1], p[2]].map(|v| v + (255 - p[3]))),
                        );
                    }
                }
            }
        }
        sheet
            .save(std::env::var_os("RNOTE_WASH_PREVIEW").unwrap())
            .unwrap();
    }

    #[test]
    fn water_on_bare_paper_does_not_leave_white_ink() {
        let mut engine = engine();
        engine.document.config.background.color = rnote_compose::Color::BLACK;
        engine
            .config
            .write()
            .pens_config
            .brush_config
            .select(BrushStyle::Water);
        draw(&mut engine, 100., 0.);
        let strokes = engine.store.strokes_as_rendered_where(is_watercolor);
        assert_eq!(strokes.len(), 1);
        assert!(engine.is_watercolor_changing());
        let exported = pixels(&paint(strokes.iter().map(|(_, stroke)| &**stroke)));
        assert!(!exported.is_empty());
        assert!(exported.iter().all(|&v| v == 0));
        assert!(dried(&mut engine) == exported);
    }

    #[test]
    fn wet_pause_sleeps_and_resumes_without_catching_up() {
        let mut engine = engine();
        draw(&mut engine, 100., 0.5);
        engine.config.write().pens_config.brush_config.keep_wet = true;
        render(&engine);
        assert!(engine.watercolor_frame_delay().is_none());
        draw(&mut engine, 180., -0.5);
        let strokes = engine.store.strokes_as_rendered_where(is_watercolor);
        assert_eq!(strokes[1].1.watercolor_options().unwrap().rest, 0);
        engine.config.write().pens_config.brush_config.keep_wet = false;
        render(&engine);
        assert!(engine.watercolor_frame_delay().is_some());
        assert_eq!(
            dried(&mut engine),
            pixels(&paint(strokes.iter().map(|(_, s)| &**s)))
        );
    }

    #[test]
    fn evaporation_depends_on_elapsed_time_and_limits_work_per_frame() {
        let mut engine = engine();
        draw(&mut engine, 100., 0.5);
        let painting = engine
            .watercolor
            .get_mut()
            .unwrap()
            .get_mut(&LayerId::BASE)
            .unwrap();
        let start = Instant::now();
        let pace = DryingPace::new(6.);
        painting.schedule(start, true, pace);
        painting.schedule(start, false, pace);
        assert_eq!(painting.next_frame(start), Some(WET_GRACE));
        let first = start + WET_GRACE;
        painting.dry(first - Duration::from_millis(1), pace);
        assert_eq!(painting.rest(), 0);
        let original = painting.wash.clone();
        for i in 0..=50 {
            painting.dry(first + Duration::from_millis(i * 2), pace);
        }
        assert_eq!(painting.rest(), 6);
        let fast = painting.pixels();
        painting.wash = original;
        painting.next_dry_step = Some(first);
        for i in 0..=2 {
            painting.dry(first + Duration::from_millis(i * 50), pace);
        }
        assert_eq!(painting.rest(), 6);
        assert!(fast == painting.pixels());
        painting.dry(first + Duration::from_secs(60), pace);
        assert_eq!(painting.rest(), 6 + MAX_DRY_STEPS as u16);
        let slow = DryingPace::new(60.);
        assert_eq!(
            slow.grace + slow.step * N_DRY_STEPS,
            Duration::from_secs(60)
        );
    }

    #[test]
    fn painting_again_gives_the_same_picture() {
        let mut engine = engine();
        draw(&mut engine, 100., 0.5);
        wait(&mut engine, 7);
        draw(&mut engine, 180., -0.5);
        let live = dried(&mut engine);

        let strokes = engine.store.strokes_as_rendered_where(is_watercolor);
        assert_eq!(strokes.len(), 2);
        assert_eq!(strokes[1].1.watercolor_options().unwrap().rest, 7);
        let again = pixels(&paint(strokes.iter().map(|(_, stroke)| &**stroke)));
        assert!(live == again);
    }

    #[test]
    fn reopening_many_strokes_gives_the_same_picture() {
        let mut engine = engine();
        for i in 0..(N_UNDOABLE + BATCH * 2) {
            draw(&mut engine, 60. + (i % 9) as f64 * 30., 0.2);
            wait(&mut engine, i % 5 * 20);
        }
        let live = dried(&mut engine);
        engine.watercolor.get_mut().unwrap().clear();
        render(&engine);
        assert!(dried(&mut engine) == live);
    }

    #[test]
    fn redo_brings_back_the_same_picture() {
        let mut engine = engine();
        draw(&mut engine, 100., 0.5);
        wait(&mut engine, 7);
        draw(&mut engine, 180., -0.5);
        let both = dried(&mut engine);

        let _ = engine.undo(Instant::now());
        render(&engine);
        assert!(dried(&mut engine) != both);

        let _ = engine.redo(Instant::now());
        render(&engine);
        assert!(dried(&mut engine) == both);
    }

    #[test]
    fn the_eraser_cuts_through_watercolor_and_changes_nothing_else() {
        use crate::engine::EngineSnapshot;
        use futures::executor::block_on;

        let mut engine = engine();
        draw(&mut engine, 100., 0.);
        let before = dried(&mut engine);

        engine.config.write().pens_config.eraser_config.style = EraserStyle::SplitCollidingStrokes;
        let _ = engine.change_pen_style(PenStyle::Eraser);
        let modifier_keys = HashSet::new();
        for y in [60., 100., 140.] {
            let element = Element::new(Vector2::new(180., y), 0.5);
            let modifier_keys = modifier_keys.clone();
            let event = PenEvent::Down {
                element,
                modifier_keys,
            };
            let _ = engine.handle_pen_event(event, None, Instant::now());
        }
        let event = PenEvent::Up {
            element: Element::new(Vector2::new(180., 140.), 0.5),
            modifier_keys,
        };
        let _ = engine.handle_pen_event(event, None, Instant::now());
        render(&engine);
        let cut = dried(&mut engine);

        let alpha = |wash: &Wash, x: usize, y: usize| {
            let image = wash.render_tile(((x / 64) as i32, (y / 64) as i32), 1., 1.);
            image.pixels[(y % 64 * 64 + x % 64) * 4 + 3]
        };
        {
            let wash = &engine.watercolor.lock().unwrap()[&LayerId::BASE].wash;
            assert_eq!([176, 180, 184].map(|x| alpha(wash, x, 100)), [0; 3]);
            assert!([168, 192].iter().all(|&x| alpha(wash, x, 100) > 40));
        }
        assert_eq!(
            engine.store.strokes_as_rendered_where(is_watercolor).len(),
            2
        );

        let bytes = block_on(engine.save_as_rnote_bytes("wash.rnote".into()))
            .unwrap()
            .unwrap();
        let mut loaded = Engine::default();
        let _ =
            loaded.load_snapshot(block_on(EngineSnapshot::load_from_rnote_bytes(bytes)).unwrap());
        let _ = loaded.camera_set_size(Vector2::new(600., 400.));
        render(&loaded);
        let reopened = dried(&mut loaded);
        // The file stores positions to three decimal places.
        assert_eq!(cut.len(), reopened.len());
        let error: usize = cut
            .iter()
            .zip(&reopened)
            .map(|(a, b)| a.abs_diff(*b) as usize)
            .sum();
        assert!(error < cut.len() / 100, "total channel error: {error}");
        let strokes = loaded.store.strokes_as_rendered_where(is_watercolor);
        let exported = paint(strokes.iter().map(|(_, stroke)| &**stroke));
        assert_eq!([176, 180, 184].map(|x| alpha(&exported, x, 100)), [0; 3]);
        assert!(reopened == pixels(&exported));

        let _ = engine.undo(Instant::now());
        render(&engine);
        assert!(dried(&mut engine) == before);
    }

    #[test]
    fn exports_blend_the_paint_with_the_page() {
        let mut engine = engine();
        draw(&mut engine, 100., 0.5);
        for (background, blend) in [
            (rnote_compose::Color::WHITE, "mix-blend-mode:multiply"),
            (rnote_compose::Color::BLACK, "mix-blend-mode:normal"),
        ] {
            engine.document.config.background.color = background;
            let svg = engine
                .extract_document_content()
                .gen_svg(true, false, false, 0.)
                .unwrap()
                .unwrap()
                .svg_data;
            assert!(svg.contains(blend) && svg.contains("<image"));
        }
    }

    #[test]
    fn painting_over_a_paused_wash_does_not_dry_it() {
        let water_left = |keep_wet: bool, dries_while_painting: bool| {
            let mut engine = engine();
            {
                let config = &mut engine.config.write().pens_config.brush_config;
                config.keep_wet = keep_wet;
                config.dries_while_painting = dries_while_painting;
            }
            draw(&mut engine, 100., 0.);
            let water = |engine: &Engine| {
                engine.watercolor.lock().unwrap()[&LayerId::BASE]
                    .wash
                    .water()
            };
            let before = water(&engine);
            for _ in 0..5 {
                draw(&mut engine, 100., 0.);
            }
            let after = water(&engine);
            let strokes = engine.store.strokes_as_rendered_where(is_watercolor);
            assert_eq!(
                pixels(&engine.watercolor.lock().unwrap()[&LayerId::BASE].wash),
                pixels(&{
                    let mut wash = Wash::default();
                    wash.paint_strokes(
                        &strokes
                            .iter()
                            .filter_map(|(_, s)| paths(s))
                            .collect::<Vec<_>>(),
                    );
                    wash
                })
            );
            (before, after)
        };
        let (_, drying) = water_left(false, true);
        for (before, after) in [water_left(true, true), water_left(false, false)] {
            assert!(after >= before * 0.999, "{before} {after}");
            assert!(after > drying * 1.05, "{after} {drying}");
        }
    }

    #[test]
    fn the_water_is_shown_until_it_is_dry_and_only_if_wanted() {
        let mut engine = engine();
        draw(&mut engine, 100., 0.);
        let n_water_tiles = |engine: &Engine| {
            let paintings = engine.watercolor.lock().unwrap();
            let shown = &paintings[&LayerId::BASE].shown_water;
            let is_visible = |shown: &&ShownTile| shown.image.data.iter().any(|&v| v > 0);
            shown.values().filter(is_visible).count()
        };
        assert_eq!(n_water_tiles(&engine), 0);
        engine.config.write().pens_config.brush_config.show_water = true;
        render(&engine);
        assert!(n_water_tiles(&engine) > 0);
        dried(&mut engine);
        assert_eq!(n_water_tiles(&engine), 0);
    }

    #[test]
    fn water_and_sponge_show_their_size() {
        use crate::DrawableOnDoc;
        let mut engine = engine();
        let mut size_of = |style: BrushStyle, event: PenEvent| {
            engine.config.write().pens_config.brush_config.select(style);
            let _ = engine.handle_pen_event(event, None, Instant::now());
            let bounds = engine.penholder.bounds_on_doc(&crate::engine_view!(engine));
            bounds.map(|bounds| bounds.extents().x)
        };
        let hover = || PenEvent::Proximity {
            element: Element::new(Vector2::new(100., 100.), 0.),
            modifier_keys: HashSet::new(),
        };
        for style in [BrushStyle::Water, BrushStyle::Sponge] {
            assert!(size_of(style, hover()).unwrap() > 5., "{style:?}");
        }
        assert_eq!(size_of(BrushStyle::Watercolor, hover()), None);
        assert_eq!(size_of(BrushStyle::Water, PenEvent::Cancel), None);
        let mut size_of = |style: BrushStyle| {
            {
                let config = &mut engine.config.write().pens_config.brush_config;
                config.select(style);
                config.set_shows_size(true);
            }
            let _ = engine.handle_pen_event(hover(), None, Instant::now());
            let bounds = engine.penholder.bounds_on_doc(&crate::engine_view!(engine));
            bounds.unwrap().extents().x
        };
        assert!(size_of(BrushStyle::Watercolor) > size_of(BrushStyle::Solid));
    }

    #[test]
    fn wet_colors_mix_but_dry_ones_keep_their_edges() {
        let mix = |frames| {
            let mut engine = engine();
            draw(&mut engine, 100., 0.5);
            wait(&mut engine, frames);
            draw(&mut engine, 180., -0.5);
            dried(&mut engine)
        };
        assert!(mix(3) != mix(1000));
    }
}
