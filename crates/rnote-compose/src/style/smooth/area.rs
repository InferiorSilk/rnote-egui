//! Filling an area with a flat color.
use crate::Color;
use crate::ext::AabbExt;
use crate::style::textured::PaintedImage;
use kurbo::{Affine, BezPath, Shape};
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use piet::RenderContext;

/// Edge length of the images in pixels. Small, so that editing a part of the area is cheap.
const TILE: f64 = 512.0;

/// Paints the inside of the path, by the even-odd rule, with `image_scale` pixels per document
/// unit. Only the images that reach into the region are painted. They don't overlap, and their
/// pixels lie on a grid fixed to the document.
pub fn paint_area(
    area: &BezPath,
    color: Color,
    image_scale: f64,
    region: Option<Aabb>,
) -> Vec<PaintedImage> {
    let bounds = Aabb::from_kurbo_rect(area.bounding_box());
    let bounds = region.map_or(Some(bounds), |region| region.intersection(&bounds));
    let Some(bounds) = bounds.filter(|_| !area.is_empty() && image_scale.is_normal()) else {
        return vec![];
    };
    let first = (bounds.mins * image_scale / TILE).floor();
    let end = (bounds.maxs * image_scale / TILE).ceil();
    let mut images = vec![];
    let mut y = first.y;
    while y < end.y {
        let mut x = first.x;
        while x < end.x {
            images.extend(paint_tile(area, color, image_scale, Vector2::new(x, y)));
            x += 1.0;
        }
        y += 1.0;
    }
    images
}

fn paint_tile(area: &BezPath, color: Color, scale: f64, tile: Vector2) -> Option<PaintedImage> {
    let origin = tile * TILE;
    let transform = Affine::translate((-origin.x, -origin.y)) * Affine::scale(scale);
    let pixels = rnote_render::render_raster(TILE as u32, TILE as u32, transform, |cx| {
        cx.fill_even_odd(area, &piet::Color::from(color));
        Ok(())
    })
    .ok()?;
    pixels
        .data
        .iter()
        .any(|&value| value != 0)
        .then(|| PaintedImage {
            bounds: Aabb::new(origin / scale, (origin + TILE) / scale),
            width: pixels.width,
            height: pixels.height,
            pixels: pixels.data,
        })
}
