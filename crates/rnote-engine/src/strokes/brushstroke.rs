// Imports
use super::Content;
use super::content::GeneratedContentImages;
use crate::Drawable;
use crate::Image;
use crate::strokes::content;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::Transformable;
use rnote_compose::ext::AabbExt;
use rnote_compose::penpath::{Element, Segment};
use rnote_compose::shapes::Shapeable;
use rnote_compose::style::Composer;
use rnote_compose::style::textured::{Medium, MediumPainter};
use rnote_compose::{PenPath, Style};
use serde::{Deserialize, Serialize};
use tracing::error;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename = "brushstroke")]
pub struct BrushStroke {
    #[serde(rename = "path")]
    pub path: PenPath,
    #[serde(default, rename = "style")]
    pub style: Style,
    // since the path can have many hitboxes, we store them here and update them when the stroke geometry changes
    #[serde(skip)]
    hitboxes: Vec<Aabb>,
    /// Segment index and distance before the latest batch, then total distance.
    #[serde(skip)]
    dash_progress: Option<(usize, f64, f64)>,
    /// The number of segments and the bounds of the path without the stroke width.
    #[serde(skip)]
    path_bounds: Option<(usize, Aabb)>,
}

impl Content for BrushStroke {
    fn gen_images(
        &self,
        viewport: Aabb,
        image_scale: f64,
    ) -> Result<GeneratedContentImages, anyhow::Error> {
        /// The threshold of the image size on either axis.
        /// When below it the stroke is rendered as a single image
        const IMAGES_SIZE_THRESHOLD: f64 = 1000.0;
        /// The threshold of the stroke width in relation to either bound axis.
        /// When above it the stroke is rendered as a single image
        const IMAGES_STROKE_WIDTH_BOUNDS_THRESHOLD: f64 = 0.2;

        let bounds = self.bounds();
        let partial = !viewport.contains(&bounds);
        let Some(bounds) = viewport.intersection(&bounds) else {
            return Ok(GeneratedContentImages::Partial {
                images: vec![],
                viewport,
            });
        };
        if let Style::Textured(options) = &self.style
            && options.medium != Medium::Dots
        {
            let mut painter = MediumPainter::new(
                self.path.start,
                options,
                Vector2::ZERO,
                image_scale,
                Some(bounds),
            );
            painter.append(&self.path.segments);
            let images = painter.images().into_iter().map(Image::from).collect();
            return Ok(if partial {
                GeneratedContentImages::Partial { images, viewport }
            } else {
                GeneratedContentImages::Full(images)
            });
        }
        let bounds_extents = bounds.extents();

        let image_size_condition = bounds_extents[0] < IMAGES_SIZE_THRESHOLD / image_scale
            && bounds_extents[1] < IMAGES_SIZE_THRESHOLD / image_scale;

        let stroke_width_condition = self.style.stroke_width()
            > IMAGES_STROKE_WIDTH_BOUNDS_THRESHOLD * bounds_extents[0]
            || self.style.stroke_width() > IMAGES_STROKE_WIDTH_BOUNDS_THRESHOLD * bounds_extents[1];

        let stroke_opacity_condition = self.style.stroke_color().is_some_and(|color| color.a < 1.0);

        // if these conditions evaluate true the stroke is rendered as a single image
        let patterned = matches!(&self.style, Style::Smooth(o) if o.line_style != rnote_compose::style::smooth::LineStyle::Solid);
        let images = if patterned
            || image_size_condition
            || stroke_width_condition
            || stroke_opacity_condition
            || Self::needs_single_fill(&self.style)
        {
            // generate a single image when bounds are smaller than threshold
            match &self.style {
                Style::Smooth(options) => {
                    let image = Image::gen_with_piet(
                        |piet_cx| {
                            self.path.draw_composed(piet_cx, options);
                            Ok(())
                        },
                        bounds,
                        image_scale,
                    );

                    match image {
                        Ok(image) => vec![image],
                        Err(e) => {
                            error!("Generating images for brushstroke failed , Err: {e:?}");
                            vec![]
                        }
                    }
                }
                Style::Rough(_options) => {
                    // Unsupported
                    vec![]
                }
                Style::Textured(options) => {
                    let image = Image::gen_with_piet(
                        |piet_cx| {
                            self.path.draw_composed(piet_cx, options);
                            Ok(())
                        },
                        bounds,
                        image_scale,
                    );

                    match image {
                        Ok(image) => vec![image],
                        Err(e) => {
                            error!("Generating images for brushstroke failed , Err: {e:?}");
                            vec![]
                        }
                    }
                }
            }
        } else {
            match &self.style {
                Style::Smooth(options) => {
                    let mut images = Vec::with_capacity(self.path.segments.len());

                    let mut prev = self.path.start;
                    for seg in self.path.segments.iter() {
                        let seg_path = PenPath::new_w_segments(prev, [*seg]);
                        let image = Image::gen_with_piet(
                            |piet_cx| {
                                seg_path.draw_composed(piet_cx, options);
                                Ok(())
                            },
                            seg_path.composed_bounds(options),
                            image_scale,
                        );
                        match image {
                            Ok(image) => images.push(image),
                            Err(e) => {
                                error!("generating images for brushstroke failed , Err: {e:?}");
                            }
                        }

                        prev = seg.end();
                    }

                    images
                }
                Style::Rough(_) => {
                    // Unsupported
                    vec![]
                }
                Style::Textured(options) => {
                    let mut options = options.clone();
                    let mut images = Vec::with_capacity(self.path.segments.len());

                    let mut prev = self.path.start;
                    for seg in self.path.segments.iter() {
                        let seg_path = PenPath::new_w_segments(prev, [*seg]);
                        let image = Image::gen_with_piet(
                            |piet_cx| {
                                seg_path.draw_composed(piet_cx, &options);
                                Ok(())
                            },
                            seg_path.composed_bounds(&options),
                            image_scale,
                        );
                        match image {
                            Ok(image) => images.push(image),
                            Err(e) => {
                                error!("generating images for brushstroke failed , Err: {e:?}");
                            }
                        }

                        options.advance_seed();

                        prev = seg.end();
                    }

                    images
                }
            }
        };

        if partial {
            Ok(GeneratedContentImages::Partial { images, viewport })
        } else {
            Ok(GeneratedContentImages::Full(images))
        }
    }

    fn draw_highlight(
        &self,
        cx: &mut impl piet::RenderContext,
        total_zoom: f64,
    ) -> anyhow::Result<()> {
        const PATH_HIGHLIGHT_MIN_STROKE_WIDTH: f64 = 5.0;
        const DRAW_BOUNDS_THRESHOLD_AREA: f64 = 10_u32.pow(2) as f64;

        let bounds = self.bounds();

        if bounds.scale(total_zoom).volume() < DRAW_BOUNDS_THRESHOLD_AREA {
            cx.fill(bounds.to_kurbo_rect(), &content::CONTENT_HIGHLIGHT_COLOR);
        } else {
            cx.stroke_styled(
                self.outline_path(),
                &content::CONTENT_HIGHLIGHT_COLOR,
                (PATH_HIGHLIGHT_MIN_STROKE_WIDTH / total_zoom)
                    .max(self.style.stroke_width() + 3.0 / total_zoom),
                &piet::StrokeStyle::new()
                    .line_join(piet::LineJoin::Round)
                    .line_cap(piet::LineCap::Round),
            );
        }
        Ok(())
    }

    fn update_geometry(&mut self) {
        self.dash_progress = None;
        self.update_path_bounds();
        self.hitboxes = self.gen_hitboxes_int();
    }
}

impl Drawable for BrushStroke {
    fn draw(&self, cx: &mut impl piet::RenderContext, _image_scale: f64) -> anyhow::Result<()> {
        cx.save().map_err(|e| anyhow::anyhow!("{e:?}"))?;

        match &self.style {
            Style::Smooth(options) => self.path.draw_composed(cx, options),
            Style::Rough(_) => {
                // Rough style currently unsupported for pen paths
                unimplemented!()
            }
            Style::Textured(options) => self.path.draw_composed(cx, options),
        };

        cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        Ok(())
    }
}

impl Shapeable for BrushStroke {
    fn bounds(&self) -> Aabb {
        let path_bounds = match self.path_bounds {
            Some((n_segments, bounds)) if n_segments == self.path.segments.len() => bounds,
            _ => self.path.bounds(),
        };
        match &self.style {
            Style::Smooth(options) => path_bounds.loosened(options.stroke_width * 0.5),
            Style::Rough(_options) => unimplemented!(),
            Style::Textured(options) => path_bounds.loosened(options.bounds_margin()),
        }
    }

    fn hitboxes(&self) -> Vec<Aabb> {
        self.hitboxes.clone()
    }

    fn outline_path(&self) -> kurbo::BezPath {
        self.path.outline_path()
    }
}

impl Transformable for BrushStroke {
    fn translate(&mut self, offset: Vector2) {
        self.path.translate(offset);
        if let Some((_, bounds)) = &mut self.path_bounds {
            *bounds = bounds.translate(offset);
        }
    }
    fn rotate(&mut self, angle: f64, center: Vector2) {
        self.path.rotate(angle, center);
        self.update_path_bounds();
        if let Style::Smooth(options) = &mut self.style
            && let Some(nib) = &mut options.nib
        {
            nib.angle += angle;
        }
    }
    fn scale(&mut self, scale: Vector2) {
        self.path.scale(scale);
        if let Some((_, bounds)) = &mut self.path_bounds {
            *bounds = Aabb::new_positive(bounds.mins * scale, bounds.maxs * scale);
        }
        // Using the geometric mean behaves the best when scaling non-uniformly.
        let scale_scalar = (scale[0] * scale[1]).sqrt();
        self.style
            .set_stroke_width(self.style.stroke_width() * scale_scalar);
    }
}

impl BrushStroke {
    pub fn new(start: Element, style: Style) -> Self {
        let path = PenPath::new(start);

        Self::from_penpath(path, style)
    }

    /// Construct from the given pen path and style.
    pub fn from_penpath(path: PenPath, style: Style) -> Self {
        let mut new_brushstroke = Self {
            path,
            style,
            hitboxes: vec![],
            dash_progress: None,
            path_bounds: None,
        };
        new_brushstroke.update_geometry();

        new_brushstroke
    }

    pub fn push_segment(&mut self, segment: Segment) {
        self.extend_w_segments([segment]);
    }

    pub fn extend_w_segments(&mut self, segments: impl IntoIterator<Item = Segment>) {
        let start = self.path.segments.len();
        let end = self
            .path
            .segments
            .last()
            .map_or(self.path.start, Segment::end);
        self.path.extend(segments);
        if let Some((n_segments, bounds)) = &mut self.path_bounds
            && *n_segments == start
        {
            let added = PenPath::new_w_segments(end, self.path.segments[start..].iter().copied());
            bounds.merge(&added.bounds());
            *n_segments = self.path.segments.len();
        } else {
            self.path_bounds = None;
        }
        if let Style::Smooth(options) = &self.style
            && !options.piet_stroke_style.dash_pattern.is_empty()
        {
            let before = self
                .dash_progress
                .map(|(_, _, d)| d)
                .unwrap_or_else(|| self.path.dash_distance(0..start, options));
            self.dash_progress = Some((
                start,
                before,
                before
                    + self
                        .path
                        .dash_distance(start..self.path.segments.len(), options),
            ));
        }
    }

    pub(crate) fn needs_single_fill(style: &Style) -> bool {
        match style {
            Style::Smooth(options) => {
                options.merge_highlights || options.stroke_color.is_some_and(|color| color.a < 1.)
            }
            // The marks of a medium depend on everything drawn before in the stroke.
            Style::Textured(options) => options.medium != Medium::Dots,
            Style::Rough(_) => false,
        }
    }

    pub(crate) fn dash_distance(&self) -> f64 {
        self.dash_progress.map_or(0., |(_, _, total)| total)
    }

    /// Replace the current path with the given new one. the new path must not be empty.
    pub fn replace_path(&mut self, path: PenPath) {
        self.path = path;
        self.update_geometry();
    }

    fn update_path_bounds(&mut self) {
        self.path_bounds = Some((self.path.segments.len(), self.path.bounds()));
    }

    // internal method generating the current hitboxes.
    fn gen_hitboxes_int(&self) -> Vec<Aabb> {
        let stroke_width = self.style.stroke_width();

        self.path
            .hitboxes()
            .into_iter()
            .map(|hb| hb.loosened(stroke_width * 0.5))
            .collect()
    }

    pub fn gen_image_for_last_segments(
        &self,
        n_last_segments: usize,
        image_scale: f64,
    ) -> Result<Option<Image>, anyhow::Error> {
        let image = match &self.style {
            Style::Smooth(options) => {
                let path_len = self.path.segments.len();

                let start_el = self
                    .path
                    .segments
                    .get(path_len.saturating_sub(n_last_segments).saturating_sub(1))
                    .map(|s| s.end())
                    .unwrap_or(self.path.start);

                let range_path = PenPath::new_w_segments(
                    start_el,
                    self.path.segments[path_len.saturating_sub(n_last_segments)..]
                        .iter()
                        .copied(),
                );

                let mut phased = options.clone();
                if !options.piet_stroke_style.dash_pattern.is_empty() {
                    let start = path_len.saturating_sub(n_last_segments);
                    phased.piet_stroke_style.dash_offset = self
                        .dash_progress
                        .filter(|(i, _, _)| *i == start)
                        .map(|(_, before, _)| before)
                        .unwrap_or_else(|| self.path.dash_distance(0..start, options));
                }
                let image = Image::gen_with_piet(
                    |piet_cx| {
                        range_path.draw_composed(piet_cx, &phased);
                        Ok(())
                    },
                    range_path.composed_bounds(options),
                    image_scale,
                )?;

                Some(image)
            }
            Style::Rough(_) => None,
            Style::Textured(options) => {
                let mut options = options.clone();
                let path_len = self.path.segments.len();

                (0..path_len.saturating_sub(n_last_segments)).for_each(|_| {
                    options.advance_seed();
                });

                let start_el = self
                    .path
                    .segments
                    .get(path_len.saturating_sub(n_last_segments).saturating_sub(1))
                    .map(|s| s.end())
                    .unwrap_or(self.path.start);

                let range_path = PenPath::new_w_segments(
                    start_el,
                    self.path.segments[path_len.saturating_sub(n_last_segments)..]
                        .iter()
                        .copied(),
                );

                let image = Image::gen_with_piet(
                    |piet_cx| {
                        range_path.draw_composed(piet_cx, &options);
                        Ok(())
                    },
                    range_path.composed_bounds(&options),
                    image_scale,
                )?;

                Some(image)
            }
        };

        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kept_bounds_follow_every_change_of_the_path() {
        let segments = |from: u32| {
            (from..from + 5).map(|i| {
                let x = f64::from(i);
                Segment::CubBezTo {
                    cp1: Vector2::new(x * 9., -x),
                    cp2: Vector2::new(x * 11., x * 3.),
                    end: Element::new(Vector2::new(x * 10., (x * 2.).sin() * 30.), 0.5),
                }
            })
        };
        let start = Element::new(Vector2::new(1., 2.), 0.5);
        let mut stroke = BrushStroke::new(start, Style::default());
        let check = |stroke: &BrushStroke| {
            let fresh = BrushStroke::from_penpath(stroke.path.clone(), stroke.style.clone());
            let (kept, fresh) = (stroke.bounds(), fresh.bounds());
            assert!((kept.mins - fresh.mins).abs().max_element() < 1e-9);
            assert!((kept.maxs - fresh.maxs).abs().max_element() < 1e-9);
        };
        stroke.extend_w_segments(segments(0));
        check(&stroke);
        stroke.extend_w_segments(segments(5));
        check(&stroke);
        stroke.translate(Vector2::new(30., -7.));
        check(&stroke);
        stroke.rotate(0.7, Vector2::new(5., 5.));
        check(&stroke);
        stroke.scale(Vector2::new(2., 0.5));
        check(&stroke);
        stroke.path.segments.clear();
        check(&stroke);
        stroke.extend_w_segments(segments(20).chain(segments(25)));
        check(&stroke);
    }
}
