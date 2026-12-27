// Imports
use crate::document::Background;
use crate::document::paper::PaperLayer;
use crate::store::LayerId;
use crate::store::chrono_comp::StrokeLayer;
use crate::strokes::Content;
use crate::strokes::Stroke;
use crate::{Image, Svg};
use anyhow::Context;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::Color;
use rnote_compose::shapes::Shapeable;
use rnote_frame::Blend;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename = "layered_stroke")]
pub struct LayeredStroke {
    #[serde(rename = "stroke")]
    pub stroke: Arc<Stroke>,
    #[serde(rename = "layer")]
    pub layer: StrokeLayer,
    #[serde(
        rename = "drawing_layer",
        default,
        skip_serializing_if = "LayerId::is_base"
    )]
    pub drawing_layer: LayerId,
}

/// Stroke content.
///
/// Used when exporting and pasting/copying/cutting from/into the clipboard.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename = "stroke_content")]
pub struct StrokeContent {
    #[serde(rename = "strokes")]
    pub strokes: Vec<LayeredStroke>,
    #[serde(rename = "bounds")]
    pub bounds: Option<Aabb>,
    #[serde(rename = "background")]
    pub background: Option<Background>,
}

impl StrokeContent {
    pub const MIME_TYPE: &'static str = "application/rnote-stroke-content";
    pub const CLIPBOARD_EXPORT_MARGIN: f64 = 6.0;

    pub fn with_bounds(mut self, bounds: Aabb) -> Self {
        self.bounds = Some(bounds);
        self
    }

    pub fn with_strokes(mut self, strokes: Vec<LayeredStroke>) -> Self {
        self.strokes = strokes;
        self
    }

    pub fn with_background(mut self, background: Background) -> Self {
        self.background = Some(background);
        self
    }

    pub fn bounds(&self) -> Option<Aabb> {
        if self.bounds.is_some() {
            return self.bounds;
        }
        if self.strokes.is_empty() {
            return None;
        }
        Some(
            self.strokes
                .iter()
                .map(|stroke_content_stroke| stroke_content_stroke.stroke.bounds())
                .fold(Aabb::new_invalid(), |acc, x| acc.merged(&x)),
        )
    }

    /// The strokes of each drawing layer from the bottom to the top, at least one empty slice.
    pub(super) fn drawing_layers(&self) -> impl Iterator<Item = &[LayeredStroke]> {
        let empty = self.strokes.is_empty().then_some(&self.strokes[..]);
        self.strokes
            .chunk_by(|a, b| a.drawing_layer == b.drawing_layer)
            .chain(empty)
    }

    pub fn size(&self) -> Option<Vector2> {
        self.bounds().map(|b| b.extents())
    }

    /// Generate a Svg from the content.
    ///
    /// Moves the bounds to mins: [0.0, 0.0], maxs: extents.
    ///
    /// Returns Ok(None) if there is no content stored.
    pub fn gen_svg(
        &self,
        draw_background: bool,
        draw_pattern: bool,
        optimize_printing: bool,
        margin: f64,
    ) -> anyhow::Result<Option<Svg>> {
        let Some(bounds) = self.bounds() else {
            return Ok(None);
        };
        let bounds_loosened = bounds.loosened(margin);
        let image_bounds = self.image_bounds();

        let mut svg = Svg {
            svg_data: String::new(),
            bounds: bounds_loosened,
        };
        if draw_background && let Some(background) = &self.background {
            svg.merge([background.gen_svg(bounds_loosened, draw_pattern, optimize_printing)?]);
        }
        for (i, strokes) in self.drawing_layers().enumerate() {
            let mut fragment = Svg {
                svg_data: String::new(),
                bounds: bounds_loosened,
            };
            let below = if i == 0 { &mut svg } else { &mut fragment };
            self.append_layer_svg(
                below,
                strokes,
                &image_bounds,
                bounds,
                draw_background,
                optimize_printing,
            )?;
            if i > 0 {
                svg.svg_data.push('\n');
                svg.svg_data.push_str(&fragment.svg_data);
            }
        }

        Ok(Some(svg))
    }

    /// Adds the strokes of a drawing layer to what is below, which may only be a page background.
    fn append_layer_svg(
        &self,
        svg: &mut Svg,
        strokes: &[LayeredStroke],
        image_bounds: &[Aabb],
        bounds: Aabb,
        draw_background: bool,
        optimize_printing: bool,
    ) -> anyhow::Result<()> {
        let bounds_loosened = svg.bounds;
        let (watercolor_strokes, other_strokes): (Vec<_>, Vec<_>) = strokes
            .iter()
            .partition(|s| super::watercolor::is_watercolor(&s.stroke));
        let (highlighter_strokes, back_strokes): (Vec<_>, Vec<_>) = other_strokes
            .into_iter()
            .partition(|s| s.layer == StrokeLayer::Highlighter);

        svg.merge([Self::gen_strokes_svg(
            &back_strokes,
            image_bounds,
            bounds,
            bounds_loosened,
            optimize_printing,
        )?]);
        svg.simplify()
            .context("simplifying the non-highlighter Svg fragment failed")?;

        if !watercolor_strokes.is_empty() {
            let wash = super::watercolor::paint(watercolor_strokes.iter().map(|s| &*s.stroke));
            let painted = Svg::gen_with_piet(
                |cx| {
                    wash.draw(cx);
                    Ok(())
                },
                bounds,
            )?
            .clipped(bounds_loosened)?;
            let background = self.background.as_ref().filter(|_| draw_background);
            let blend = super::watercolor::blend(background.map_or(Color::WHITE, |b| b.color));
            // Simplifying has moved everything else to the origin.
            svg.svg_data.push_str(&format!(
                "\n<g style=\"mix-blend-mode:{}\" transform=\"translate({} {})\">{}</g>",
                match blend {
                    Blend::Multiply => "multiply",
                    _ => "normal",
                },
                -bounds_loosened.mins.x,
                -bounds_loosened.mins.y,
                painted.svg_data
            ));
        }

        // The highlighter strokes are drawn into separate Svgs and blended multiplicatively with the content
        // below through `mix-blend-mode`. This is widely supported and falls back to plain source-over compositing where it isn't.
        for stroke in highlighter_strokes {
            let mut fragment = Self::gen_strokes_svg(
                &[stroke],
                image_bounds,
                bounds,
                bounds_loosened,
                optimize_printing,
            )?;
            // Each usvg pass assigns its own random id prefix (so IDs can't collide) and puts everything into the same coordinate space.
            fragment
                .simplify()
                .context("simplifying a highlighter stroke Svg fragment failed")?;

            svg.svg_data.push_str(&format!(
                "\n<g style=\"mix-blend-mode:multiply\">{}</g>",
                fragment.svg_data
            ));
        }

        Ok(())
    }

    /// [Self::gen_svg] with the paper of the background laid over it.
    pub fn gen_svg_on_paper(
        &self,
        draw_background: bool,
        draw_pattern: bool,
        optimize_printing: bool,
        margin: f64,
    ) -> anyhow::Result<Option<Svg>> {
        let mut svg = self.gen_svg(draw_background, draw_pattern, optimize_printing, margin)?;
        if let Some(svg) = &mut svg
            && let Some((paper, origin)) = self.paper(draw_background, optimize_printing, margin)
        {
            paper.draw_on_svg(svg, origin)?;
        }
        Ok(svg)
    }

    /// Generate an image with the paper of the background laid over it.
    pub fn gen_image_on_paper(
        &self,
        draw_background: bool,
        draw_pattern: bool,
        optimize_printing: bool,
        margin: f64,
        image_scale: f64,
    ) -> anyhow::Result<Option<Image>> {
        let Some(svg) = self.gen_svg(draw_background, draw_pattern, optimize_printing, margin)?
        else {
            return Ok(None);
        };
        let mut image = svg.gen_image(image_scale)?;
        if let Some((paper, origin)) = self.paper(draw_background, optimize_printing, margin) {
            paper.draw_on_image(&mut image, origin, image_scale);
        }
        Ok(Some(image))
    }

    /// The paper and where generated Svgs start in the document. Printers have real paper.
    fn paper(
        &self,
        draw_background: bool,
        optimize_printing: bool,
        margin: f64,
    ) -> Option<(PaperLayer, Vector2)> {
        let background = self
            .background
            .filter(|_| draw_background && !optimize_printing)?;
        let origin = self.bounds()?.loosened(margin).mins;
        Some((background.paper_layer()?, origin))
    }

    /// Generate a Svg of the strokes clipped to `clip_bounds`, spanning `bounds`.
    fn gen_strokes_svg(
        strokes: &[&LayeredStroke],
        image_bounds: &[Aabb],
        clip_bounds: Aabb,
        bounds: Aabb,
        optimize_printing: bool,
    ) -> anyhow::Result<Svg> {
        let mut svg = Svg {
            svg_data: String::new(),
            bounds,
        };
        let mut merged = Vec::new();
        for stroke in strokes {
            if super::highlights::merged(&stroke.stroke) {
                merged.push(stroke.stroke.clone());
                continue;
            }
            svg.merge([Self::gen_layered_stroke_svg(
                stroke,
                image_bounds,
                optimize_printing,
            )?]);
        }
        if !merged.is_empty() {
            svg.merge([Svg::gen_with_piet(
                |cx| {
                    super::highlights::draw(cx, &merged);
                    Ok(())
                },
                bounds,
            )?]);
        }
        let mut clipped = svg.clipped(clip_bounds)?;
        clipped.bounds = bounds;
        Ok(clipped)
    }

    fn gen_layered_stroke_svg(
        stroke_content_stroke: &LayeredStroke,
        image_bounds: &[Aabb],
        optimize_printing: bool,
    ) -> anyhow::Result<Svg> {
        let stroke_bounds = stroke_content_stroke.stroke.bounds();

        if optimize_printing
            && image_bounds
                .iter()
                .all(|bounds| !bounds.contains(&stroke_bounds))
        {
            // Using the stroke's bounds instead of hitboxes works for inclusion.
            // If this is changed to intersection, all hitboxes must be checked individually.

            let mut darkest_color_stroke = stroke_content_stroke.stroke.as_ref().clone();
            darkest_color_stroke.set_to_darkest_color();

            darkest_color_stroke.gen_svg()
        } else {
            stroke_content_stroke.stroke.gen_svg()
        }
    }

    /// Bounds of the bitmap / vector image strokes.
    fn image_bounds(&self) -> Vec<Aabb> {
        self.strokes
            .iter()
            .filter_map(
                |stroke_content_stroke| match stroke_content_stroke.stroke.as_ref() {
                    Stroke::BitmapImage(image) => Some(image.rectangle.bounds()),
                    Stroke::VectorImage(image) => Some(image.rectangle.bounds()),
                    _ => None,
                },
            )
            .collect::<Vec<Aabb>>()
    }
}
