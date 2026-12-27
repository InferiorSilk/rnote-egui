// Imports
use super::{Stroke, StrokeKey, StrokeStore};
use crate::Drawable;
use crate::Image;
use crate::engine::frame::{push_border, push_fill, push_image};
use crate::engine::{EngineTask, EngineTaskSender};
use crate::strokes::Content;
use crate::strokes::content::GeneratedContentImages;
use kurbo::Affine;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::ext::AabbExt;
use rnote_compose::penpath::PenPath;
use rnote_compose::shapes::Shapeable;
use rnote_compose::style::Style;
use rnote_compose::style::textured::{Medium, MediumPainter, TexturedOptions};
use rnote_compose::{Color, color};
use rnote_frame::{Blend, Frame, Texture};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::error;

/// The tolerance where check between scale-factors are considered "equal".
pub(crate) const RENDER_IMAGE_SCALE_TOLERANCE: f64 = 0.01;
/// The factor for which the rendering for the current viewport is extended by.
/// For example:: 1.0 means the viewport is extended by its own extents on all sides.
///
/// Used when checking rendering for new zooms or a moved viewport.
/// There is a trade off: a larger value will consume more memory, a smaller value will mean more stuttering on zooms and when moving the view.
pub const VIEWPORT_EXTENTS_MARGIN_FACTOR: f64 = 0.4;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RenderCompState {
    Complete,
    ForViewport(Aabb),
    BusyRenderingInTask,
    Dirty,
}

impl Default for RenderCompState {
    fn default() -> Self {
        Self::Dirty
    }
}

/// Paints a textured stroke while it is being drawn, so that only its new end costs time.
#[derive(Debug, Clone)]
struct LivePainter {
    painter: MediumPainter,
    image_scale: f64,
    /// The position of every tile in the images of the render component.
    tiles: HashMap<(i32, i32), usize>,
}

/// A rendered image of a stroke together with its texture for the frontend.
#[derive(Debug, Clone)]
pub(crate) struct RenderedImage {
    pub(crate) image: Image,
    pub(crate) texture: Texture,
}

impl RenderedImage {
    fn try_from_images(images: Vec<Image>) -> anyhow::Result<Vec<Self>> {
        images
            .into_iter()
            .map(|image| {
                Ok(Self {
                    texture: image.to_texture()?,
                    image,
                })
            })
            .collect()
    }
}

#[derive(Debug, Clone, Default)]
pub struct RenderComponent {
    pub(super) state: RenderCompState,
    pub(super) images: Vec<RenderedImage>,
    /// Translucent samples must be filled together until the final texture arrives.
    live_ink: bool,
    live_painter: Option<Box<LivePainter>>,
    /// Dropped once the result of the running render task isn't wanted anymore.
    running_task: Option<Arc<()>>,
    /// Identifies the newest render task, so results of superseded tasks are discarded.
    pub(super) generation: u64,
}

impl RenderComponent {
    fn replace_images(&mut self, images: GeneratedContentImages) {
        let (images, state) = match images {
            GeneratedContentImages::Partial { images, viewport } => {
                (images, RenderCompState::ForViewport(viewport))
            }
            GeneratedContentImages::Full(images) => (images, RenderCompState::Complete),
        };
        match RenderedImage::try_from_images(images) {
            Ok(mut images) => {
                // Crops share the same page preview. Keep its GPU texture ID
                // so scrolling doesn't upload the preview again for every crop.
                if images.len() == 2
                    && let Some(old) = self.images.first()
                {
                    let new = &mut images[0];
                    if std::sync::Arc::ptr_eq(&old.image.data, &new.image.data)
                        && old.image.pixel_width == new.image.pixel_width
                        && old.image.pixel_height == new.image.pixel_height
                    {
                        new.texture = old.texture.clone();
                    }
                }
                self.images = images;
                self.live_ink = false;
                self.live_painter = None;
                self.state = state;
            }
            Err(e) => {
                self.state = RenderCompState::Dirty;
                error!("Creating textures failed while replacing rendering images, Err: {e:?}");
            }
        }
    }

    fn append_images(&mut self, images: Vec<Image>) {
        match RenderedImage::try_from_images(images) {
            Ok(mut images) => self.images.append(&mut images),
            Err(e) => {
                self.state = RenderCompState::Dirty;
                error!("Creating textures failed while appending rendering images, Err: {e:?}");
            }
        }
    }

    fn paint_last_segments(
        &mut self,
        path: &PenPath,
        options: &TexturedOptions,
        n_last_segments: usize,
        image_scale: f64,
    ) -> anyhow::Result<()> {
        let reusable = self
            .live_painter
            .take()
            .filter(|live| live.image_scale == image_scale);
        let first_new = path.segments.len().saturating_sub(n_last_segments);
        let (mut live, new_segments) = match reusable {
            Some(live) => (live, &path.segments[first_new..]),
            None => {
                self.images.clear();
                let painter =
                    MediumPainter::new(path.start, options, Vector2::ZERO, image_scale, None);
                let live = LivePainter {
                    painter,
                    image_scale,
                    tiles: HashMap::new(),
                };
                (Box::new(live), &path.segments[..])
            }
        };
        live.painter.append(new_segments);
        for (tile, painted) in live.painter.take_changed() {
            let image = Image::from(painted);
            let rendered = RenderedImage {
                texture: image.to_texture()?,
                image,
            };
            match live.tiles.get(&tile) {
                Some(&i) => self.images[i] = rendered,
                None => {
                    live.tiles.insert(tile, self.images.len());
                    self.images.push(rendered);
                }
            }
        }
        self.live_painter = Some(live);
        Ok(())
    }

    fn set_dirty(&mut self) {
        self.state = RenderCompState::Dirty;
        self.running_task = None;
    }

    /// Marks the component as busy. The returned task renders the stroke, unless the result became
    /// useless before it was started.
    fn start_task(
        &mut self,
        tasks_tx: EngineTaskSender,
        key: StrokeKey,
        stroke: Arc<Stroke>,
        viewport: Aabb,
        image_scale: f64,
    ) -> impl FnOnce() + Send + use<> {
        self.state = RenderCompState::BusyRenderingInTask;
        self.generation += 1;
        let generation = self.generation;
        let running = Arc::new(());
        let wanted = Arc::downgrade(&running);
        self.running_task = Some(running);

        move || {
            if wanted.strong_count() == 0 {
                return;
            }
            match stroke.gen_images(viewport, image_scale) {
                Ok(images) => tasks_tx.send(EngineTask::UpdateStrokeWithImages {
                    key,
                    images,
                    image_scale,
                    generation,
                }),
                Err(e) => {
                    error!("Generating images for stroke with key {key:?} failed, Err: {e:?}");
                }
            }
        }
    }

    fn clear(&mut self) {
        self.live_ink = false;
        self.live_painter = None;
        self.images.clear();
        self.set_dirty();
    }
}

impl StrokeStore {
    /// Rebuild the slotmap with empty render components with the keys returned from the stroke components.
    pub(crate) fn rebuild_render_components_slotmap(&mut self) {
        self.render_components = slotmap::SecondaryMap::new();
        self.stroke_components.keys().for_each(|key| {
            self.render_components
                .insert(key, RenderComponent::default());
        });
    }

    /// Rebuild the render components slotmap while retaining the components for all currently stored strokes
    pub(crate) fn rebuild_retain_valid_keys_render_components(&mut self) {
        self.render_components
            .retain(|k, _| self.stroke_components.contains_key(k));
        self.stroke_components.keys().for_each(|k| {
            if !self.render_components.contains_key(k) {
                self.render_components.insert(k, RenderComponent::default());
            }
        });
    }

    /// Ability if rendering is supported.
    #[allow(unused)]
    pub(crate) fn can_render(&self, key: StrokeKey) -> bool {
        self.render_components.get(key).is_some()
    }

    pub(crate) fn render_comp_state(&self, key: StrokeKey) -> Option<RenderCompState> {
        self.render_components
            .get(key)
            .map(|render_comp| render_comp.state)
    }

    pub(crate) fn render_generation(&self, key: StrokeKey) -> Option<u64> {
        self.render_components.get(key).map(|c| c.generation)
    }

    pub(crate) fn set_rendering_dirty(&mut self, key: StrokeKey) {
        if let Some(render_comp) = self.render_components.get_mut(key) {
            render_comp.set_dirty();
        }
    }

    pub(crate) fn set_rendering_dirty_for_strokes(&mut self, keys: &[StrokeKey]) {
        keys.iter().for_each(|&key| self.set_rendering_dirty(key));
    }

    #[allow(unused)]
    pub(crate) fn holds_images(&self, key: StrokeKey) -> bool {
        self.render_components
            .get(key)
            .map(|s| !s.images.is_empty())
            .unwrap_or(false)
    }

    pub(crate) fn regenerate_rendering_for_stroke(
        &mut self,
        key: StrokeKey,
        viewport: Aabb,
        image_scale: f64,
    ) {
        if let Some(stroke) = self.stroke_components.get(key)
            && let Some(render_comp) = self.render_components.get_mut(key)
        {
            if render_comp.state == RenderCompState::BusyRenderingInTask {
                return;
            }

            let viewport_extended =
                viewport.extend_by(viewport.extents() * VIEWPORT_EXTENTS_MARGIN_FACTOR);

            match stroke.gen_images(viewport_extended, image_scale) {
                Ok(images) => render_comp.replace_images(images),
                Err(e) => {
                    render_comp.state = RenderCompState::Dirty;
                    error!("Generating images for stroke with key {key:?} failed, Err: {e:?}");
                }
            }
        }
    }

    pub(crate) fn regenerate_rendering_for_strokes(
        &mut self,
        keys: &[StrokeKey],
        viewport: Aabb,
        image_scale: f64,
    ) {
        for &key in keys {
            self.regenerate_rendering_for_stroke(key, viewport, image_scale);
        }
    }

    pub(crate) fn regenerate_rendering_for_stroke_threaded(
        &mut self,
        tasks_tx: EngineTaskSender,
        key: StrokeKey,
        viewport: Aabb,
        image_scale: f64,
    ) {
        if let Some(stroke) = self.stroke_components.get(key)
            && let Some(render_comp) = self.render_components.get_mut(key)
        {
            if render_comp.state == RenderCompState::BusyRenderingInTask {
                return;
            }

            let viewport_extended =
                viewport.extend_by(viewport.extents() * VIEWPORT_EXTENTS_MARGIN_FACTOR);
            rayon::spawn(render_comp.start_task(
                tasks_tx,
                key,
                stroke.clone(),
                viewport_extended,
                image_scale,
            ));
        }
    }

    pub(crate) fn regenerate_rendering_for_strokes_threaded(
        &mut self,
        tasks_tx: EngineTaskSender,
        keys: &[StrokeKey],
        viewport: Aabb,
        image_scale: f64,
    ) {
        for &key in keys {
            self.regenerate_rendering_for_stroke_threaded(
                tasks_tx.clone(),
                key,
                viewport,
                image_scale,
            );
        }
    }

    /// Regenerate the rendering of all keys for the given viewport that need to be rerendered.
    pub(crate) fn regenerate_rendering_in_viewport_threaded(
        &mut self,
        tasks_tx: EngineTaskSender,
        force_regenerate: bool,
        viewport: Aabb,
        image_scale: f64,
    ) {
        let margin = viewport.extents() * VIEWPORT_EXTENTS_MARGIN_FACTOR;
        let extended = viewport.extend_by(margin);
        // Start nearby full pages before they reach the screen. Limit the
        // additional distance to one screen or 1536 physical pixels.
        let mut ahead = margin;
        ahead.y = ahead.y.max(viewport.extents().y.min(1536. / image_scale));
        let prefetch = viewport.extend_by(ahead);
        let lead = self.scroll_lead(viewport, Instant::now());
        let prefetch = prefetch.merged(&prefetch.translated(lead));
        let mut tasks = vec![];
        for (key, render_comp) in self.render_components.iter_mut() {
            let Some(stroke_bounds) = self.key_tree.bounds(key) else {
                continue;
            };
            // Contains the smaller region of strokes that aren't full pages
            if !prefetch.intersects(&stroke_bounds) {
                render_comp.clear();
                continue;
            }
            if let Some(stroke) = self.stroke_components.get(key) {
                let pdf = matches!(
                    stroke.as_ref(),
                    Stroke::VectorImage(_) | Stroke::BitmapImage(_)
                ) && self
                    .chrono_components
                    .get(key)
                    .is_some_and(|c| c.layer == super::chrono_comp::StrokeLayer::Document);
                let full_page = pdf && {
                    let pixels = (stroke_bounds.extents() * image_scale).ceil();
                    pixels.max_element() <= 4096. && pixels.element_product() <= 4_194_304.
                };
                let region = if full_page { prefetch } else { extended };
                if !region.intersects(&stroke_bounds) {
                    render_comp.clear();
                    continue;
                }
                let viewport_extended = if full_page { stroke_bounds } else { extended };

                // only check if rerendering is not forced
                if !force_regenerate {
                    match render_comp.state {
                        RenderCompState::Complete | RenderCompState::BusyRenderingInTask => {
                            continue;
                        }
                        RenderCompState::ForViewport(old_viewport) => {
                            /// This factor is applied on top of the viewport extents margin factor,
                            /// so that rerendering is started a bit earlier to reaching
                            /// the edges of the viewport of the current rendered images.
                            const VIEWPORT_EXTENTS_MARGIN_RERENDER_THRESHOLD: f64 = 0.7;

                            let needed = viewport
                                .extend_by(margin * VIEWPORT_EXTENTS_MARGIN_RERENDER_THRESHOLD);
                            // Panning across the margin outside a page doesn't
                            // expose any additional pixels on that page.
                            if old_viewport.contains(&needed)
                                || (pdf
                                    && needed
                                        .intersection(&stroke_bounds)
                                        .is_none_or(|visible| old_viewport.contains(&visible)))
                            {
                                continue;
                            }
                        }
                        RenderCompState::Dirty => {}
                    }
                }

                let gap = (stroke_bounds.mins - viewport.maxs)
                    .max(viewport.mins - stroke_bounds.maxs)
                    .max(Vector2::ZERO);
                let task = render_comp.start_task(
                    tasks_tx.clone(),
                    key,
                    stroke.clone(),
                    viewport_extended,
                    image_scale,
                );
                tasks.push((gap.length(), task));
            }
        }
        if tasks.is_empty() {
            return;
        }
        tasks.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        // Waking a thread takes time, so the UI thread does it once for all of the strokes.
        rayon::spawn(move || {
            for (_, task) in tasks {
                rayon::spawn_fifo(task);
            }
        });
    }

    /// How far the view will have moved by the time a page that is started now is rendered.
    fn scroll_lead(&mut self, viewport: Aabb, now: Instant) -> Vector2 {
        const RENDER_TIME: f64 = 0.25;
        const MAX_VIEWPORTS: f64 = 6.;
        const SCROLL_PAUSE: Duration = Duration::from_millis(250);

        let Some((at, last)) = self.last_viewport.replace((now, viewport)) else {
            return Vector2::ZERO;
        };
        let elapsed = now.saturating_duration_since(at);
        let resized = (last.extents() - viewport.extents()).abs().max_element() > 1e-3;
        if resized || elapsed > SCROLL_PAUSE || elapsed.is_zero() {
            return Vector2::ZERO;
        }
        let max = viewport.extents() * MAX_VIEWPORTS;
        ((viewport.mins - last.mins) * (RENDER_TIME / elapsed.as_secs_f64())).clamp(-max, max)
    }

    /// Takes what an eraser covers between two positions out of the images, until they are
    /// painted anew.
    pub(crate) fn erase_from_images(
        &mut self,
        key: StrokeKey,
        from: Vector2,
        to: Vector2,
        radius: f64,
    ) {
        let Some(render_comp) = self.render_components.get_mut(key) else {
            return;
        };
        for rendered in &mut render_comp.images {
            if !rendered.image.erase(from, to, radius) {
                continue;
            }
            match rendered.image.to_texture() {
                Ok(texture) => rendered.texture = texture,
                Err(e) => error!("Erasing from the image of a stroke failed, Err: {e:?}"),
            }
        }
    }

    /// Clear all rendering for all strokes.
    pub(crate) fn clear_rendering(&mut self) {
        for render_comp in self.render_components.values_mut() {
            render_comp.clear();
        }
    }

    /// Generate images and appends them to the render component for the last segments of brushstrokes.
    ///
    /// For other strokes the rendering is regenerated completely.
    pub(crate) fn append_rendering_last_segments(
        &mut self,
        tasks_tx: EngineTaskSender,
        key: StrokeKey,
        n_last_segments: usize,
        viewport: Aabb,
        image_scale: f64,
    ) {
        if let Some(stroke) = self.stroke_components.get(key)
            && let Some(render_comp) = self.render_components.get_mut(key)
        {
            match stroke.as_ref() {
                Stroke::BrushStroke(brushstroke) => {
                    if let Style::Textured(options) = &brushstroke.style
                        && options.medium == Medium::Watercolor
                    {
                        return;
                    }
                    if let Style::Textured(options) = &brushstroke.style
                        && options.medium != Medium::Dots
                    {
                        if let Err(e) = render_comp.paint_last_segments(
                            &brushstroke.path,
                            options,
                            n_last_segments,
                            image_scale,
                        ) {
                            render_comp.state = RenderCompState::Dirty;
                            error!("Painting the last segments failed, Err: {e:?}");
                        }
                        return;
                    }
                    // Individual round caps overlap along the stroke. Alpha compositing
                    // these small images makes every join darker while the pen is down.
                    if crate::strokes::BrushStroke::needs_single_fill(&brushstroke.style) {
                        render_comp.live_ink = true;
                        return;
                    }
                    match brushstroke.gen_image_for_last_segments(n_last_segments, image_scale) {
                        Ok(Some(image)) => {
                            render_comp.append_images(vec![image]);
                        }

                        Ok(None) => {}
                        Err(e) => {
                            render_comp.state = RenderCompState::Dirty;
                            error!(
                                "Failed to generate image while appending last segments rendering, Err: {e:?}"
                            );
                        }
                    }
                }
                // regenerate everything for strokes that don't support generating svgs for the last added elements
                Stroke::ShapeStroke(_)
                | Stroke::TextStroke(_)
                | Stroke::VectorImage(_)
                | Stroke::BitmapImage(_)
                | Stroke::DiagramNode(_)
                | Stroke::DiagramConnector(_)
                | Stroke::FillStroke(_) => {
                    self.regenerate_rendering_for_stroke_threaded(
                        tasks_tx,
                        key,
                        viewport,
                        image_scale,
                    );
                }
            }
        }
    }

    /// Replace the entire current rendering with the given new images.
    ///
    /// Also updates the render component state.
    pub(crate) fn replace_rendering_with_images(
        &mut self,
        key: StrokeKey,
        images: GeneratedContentImages,
    ) {
        if let Some(render_comp) = self.render_components.get_mut(key) {
            render_comp.replace_images(images);
        }
    }

    /// Appends the images to the render component of the stroke.
    ///
    /// Not modifying the render component state, that is the responsibility of the caller.
    pub(crate) fn append_rendering_images(
        &mut self,
        key: StrokeKey,
        images: GeneratedContentImages,
    ) {
        if let Some(render_comp) = self.render_components.get_mut(key) {
            match images {
                GeneratedContentImages::Partial { images, .. }
                | GeneratedContentImages::Full(images) => render_comp.append_images(images),
            }
        }
    }

    pub(crate) fn has_live_ink(&self, key: StrokeKey) -> bool {
        self.render_components
            .get(key)
            .is_some_and(|render| render.live_ink)
    }

    pub(crate) fn push_stroke_key_to_frame(
        &self,
        frame: &mut Frame,
        key: StrokeKey,
        transform: Affine,
        blend: Blend,
    ) {
        if let Some(stroke) = self.stroke_components.get(key)
            && let Some(render_comp) = self.render_components.get(key)
        {
            // if the stroke currently does not have a rendering and is will create one,
            // draw a placeholder filled rect
            if render_comp.images.is_empty()
                && matches!(
                    render_comp.state,
                    RenderCompState::Dirty | RenderCompState::BusyRenderingInTask
                )
            {
                push_fill(
                    frame,
                    stroke.bounds(),
                    transform,
                    color::GNOME_BRIGHTS[1].with_alpha(0.13).into(),
                );
            }

            for rendered in render_comp.images.iter() {
                push_image(frame, &rendered.image, &rendered.texture, transform, blend);
            }
        }
    }

    /// Draw the strokes for the given keys on the [piet::RenderContext].
    ///
    /// This always draws all strokes for the given keys, even trashed ones.
    #[allow(unused)]
    pub(crate) fn draw_keys_immediate(
        &self,
        keys: &[StrokeKey],
        piet_cx: &mut impl piet::RenderContext,
        image_scale: f64,
    ) -> anyhow::Result<()> {
        for &key in keys {
            if let Some(stroke) = self.stroke_components.get(key) {
                stroke.draw(piet_cx, image_scale)?;
            }
        }

        Ok(())
    }

    /// Draw all strokes intersecting the viewport on the [piet::RenderContext].
    ///
    /// Immediate without any cached images.
    #[allow(unused)]
    pub(crate) fn draw_strokes_immediate(
        &self,
        piet_cx: &mut impl piet::RenderContext,
        _doc_bounds: Aabb,
        viewport: Aabb,
        image_scale: f64,
    ) {
        for key in self.stroke_keys_as_rendered_intersecting_bounds(viewport) {
            if let Some(stroke) = self.stroke_components.get(key)
                && let Err(e) = stroke.draw(piet_cx, image_scale)
            {
                error!("Drawing stroke immediate on piet RenderContext failed , Err: {e:?}");
            }
        }
    }

    /// Draw bounds, positions, etc. for all strokes for visual debugging purposes.
    pub(crate) fn push_debug_to_frame(
        &self,
        frame: &mut Frame,
        border_widths: f64,
        transform: Affine,
    ) {
        use crate::engine::visual_debug::{self, push_pos};

        let mut keys = self.keys_unordered();
        self.sort_keys_chrono(&mut keys);
        for key in keys {
            if let Some(stroke) = self.stroke_components.get(key)
                && let Some(trash_comp) = self.trash_components.get(key)
            {
                // strokes which are normally hidden are faded
                let opacity = if trash_comp.trashed { 0.2 } else { 1.0 };
                let faded = |color: Color| Color {
                    a: color.a * opacity,
                    ..color
                };

                if let Some(render_comp) = self.render_components.get(key) {
                    match render_comp.state {
                        RenderCompState::Dirty => push_fill(
                            frame,
                            stroke.bounds(),
                            transform,
                            faded(visual_debug::COLOR_STROKE_RENDERING_DIRTY),
                        ),
                        RenderCompState::BusyRenderingInTask => push_fill(
                            frame,
                            stroke.bounds(),
                            transform,
                            faded(visual_debug::COLOR_STROKE_RENDERING_BUSY),
                        ),
                        _ => {}
                    }
                    for rendered in render_comp.images.iter() {
                        push_border(
                            frame,
                            // a little tightened not to overlap with other bounds
                            rendered
                                .image
                                .rectangle
                                .bounds()
                                .tightened(2.0 * border_widths),
                            border_widths,
                            transform,
                            faded(visual_debug::COLOR_IMAGE_BOUNDS),
                        );
                    }
                }

                for hitbox_elem in stroke.hitboxes() {
                    push_border(
                        frame,
                        hitbox_elem,
                        border_widths,
                        transform,
                        faded(visual_debug::COLOR_STROKE_HITBOX),
                    );
                }

                push_border(
                    frame,
                    stroke.bounds(),
                    border_widths,
                    transform,
                    faded(visual_debug::COLOR_STROKE_BOUNDS),
                );

                if let Stroke::BrushStroke(brushstroke) = stroke.as_ref() {
                    for element in brushstroke.path.clone().into_elements().iter() {
                        push_pos(
                            frame,
                            element.pos,
                            faded(visual_debug::COLOR_POS),
                            border_widths * 4.0,
                            transform,
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Engine;
    use crate::strokes::BrushStroke;
    use futures::FutureExt;
    use rnote_compose::penpath::Element;

    #[test]
    fn a_task_whose_result_is_not_wanted_anymore_renders_nothing() {
        let mut engine = Engine::default();
        let mut tasks = engine.take_engine_tasks_rx().unwrap();
        let path = PenPath::try_from_elements(
            [Vector2::ZERO, Vector2::splat(20.)].map(|pos| Element::new(pos, 0.5)),
        )
        .unwrap();
        let stroke = Stroke::BrushStroke(BrushStroke::from_penpath(path, Style::default()));
        let key = engine.store.insert_stroke(stroke, None);
        let stroke = engine.store.get_stroke_arc(key).unwrap();
        let viewport = Aabb::new(Vector2::ZERO, Vector2::splat(100.));
        let mut component = RenderComponent::default();
        let mut start = |component: &mut RenderComponent| {
            component.start_task(engine.engine_tasks_tx(), key, stroke.clone(), viewport, 1.)
        };

        let superseded = start(&mut component);
        let cleared = start(&mut component);
        superseded();
        component.clear();
        cleared();
        assert!(tasks.recv().now_or_never().is_none());

        start(&mut component)();
        let task = tasks.recv().now_or_never().flatten();
        assert!(matches!(
            task,
            Some(EngineTask::UpdateStrokeWithImages { generation: 3, .. })
        ));
    }

    #[test]
    fn pages_are_rendered_ahead_only_while_scrolling() {
        let mut store = StrokeStore::default();
        let at = |y: f64| Aabb::new(Vector2::new(0., y), Vector2::new(800., y + 600.));
        let start = Instant::now();
        let time = |ms| start + Duration::from_millis(ms);
        assert_eq!(store.scroll_lead(at(0.), time(0)), Vector2::ZERO);
        let lead = store.scroll_lead(at(200.), time(50));
        assert!((lead - Vector2::new(0., 1000.)).length() < 1e-6);
        // Backwards, and not further than some screens
        assert_eq!(store.scroll_lead(at(-9000.), time(100)).y, -3600.);
        assert_eq!(store.scroll_lead(at(0.), time(2000)), Vector2::ZERO);
    }
}
