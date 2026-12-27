// Imports
use super::Content;
use super::content::GeneratedContentImages;
use crate::{Drawable, Image};
use geo::{
    Area, BooleanOps, ConvexHull, Coord, Distance, Euclidean, LineString, MultiPoint, MultiPolygon,
    OpType, Point, Polygon, Simplify,
};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::glamx::prelude::DPose2;
use p2d::math::Vector2;
use rnote_compose::ext::DPose2Ext;
use rnote_compose::shapes::Shapeable;
use rnote_compose::style::textured::PaintedImage;
use rnote_compose::style::{smooth, textured};
use rnote_compose::{Style, Transformable};
use rnote_render::Pixels;
use serde::{Deserialize, Serialize};

/// An area filled with the medium of a brush. Its color is the stroke color of the style.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename = "fillstroke")]
pub struct FillStroke {
    /// Closed outlines of the area and of the holes in it. What is inside an odd number of them is
    /// filled.
    #[serde(rename = "rings", with = "rings_dp3")]
    rings: Vec<Vec<Vector2>>,
    #[serde(rename = "style")]
    pub style: Style,
    /// Clipped pen ink still bounds a bucket fill and must not be recolored as one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) is_ink: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) texture_path: Option<Box<rnote_compose::PenPath>>,
    #[serde(skip)]
    hitboxes: Vec<Aabb>,
}

impl Content for FillStroke {
    fn gen_images(
        &self,
        viewport: Aabb,
        image_scale: f64,
    ) -> Result<GeneratedContentImages, anyhow::Error> {
        let path = self.outline_path();
        let images = match &self.style {
            Style::Textured(options) => {
                self.textured_images(&path, options, image_scale, Some(viewport))?
            }
            Style::Smooth(_) | Style::Rough(_) => {
                self.style.stroke_color().map_or_else(Vec::new, |color| {
                    smooth::paint_area(&path, color, image_scale, Some(viewport))
                })
            }
        };
        let images = images.into_iter().map(Image::from).collect();
        Ok(if viewport.contains(&self.bounds()) {
            GeneratedContentImages::Full(images)
        } else {
            GeneratedContentImages::Partial { images, viewport }
        })
    }

    fn update_geometry(&mut self) {
        self.hitboxes = self.gen_hitboxes();
    }
}

impl Drawable for FillStroke {
    fn draw(&self, cx: &mut impl piet::RenderContext, _image_scale: f64) -> anyhow::Result<()> {
        let path = self.outline_path();
        let Style::Textured(options) = &self.style else {
            if let Some(color) = self.style.stroke_color() {
                cx.fill_even_odd(path, &piet::Color::from(color));
            }
            return Ok(());
        };
        let device_scale = cx.current_transform().determinant().abs().sqrt();
        // Resolve supersampling before applying the budget. A cut must not turn a
        // crisp screen into a blurred strip when the SVG transform is the identity.
        let scale = textured::export_scale(options, device_scale, self.bounds());
        let parts = self.textured_images(&path, options, scale, None)?;
        joined(&parts).map_or(Ok(()), |image| image.draw(cx, scale))
    }
}

impl Shapeable for FillStroke {
    fn bounds(&self) -> Aabb {
        let mut points = self.rings.iter().flatten();
        let first = points.next().copied().unwrap_or(Vector2::ZERO);
        points.fold(Aabb::new(first, first), |mut bounds, point| {
            bounds.take_point(*point);
            bounds
        })
    }

    fn hitboxes(&self) -> Vec<Aabb> {
        self.hitboxes.clone()
    }

    fn outline_path(&self) -> kurbo::BezPath {
        let mut path = kurbo::BezPath::new();
        for ring in &self.rings {
            for (i, point) in ring.iter().enumerate() {
                match i {
                    0 => path.move_to((point.x, point.y)),
                    _ => path.line_to((point.x, point.y)),
                }
            }
            if !ring.is_empty() {
                path.close_path();
            }
        }
        path
    }
}

impl Transformable for FillStroke {
    fn translate(&mut self, offset: Vector2) {
        if let Some(path) = &mut self.texture_path {
            path.translate(offset);
        }
        self.transform(|p| p + offset);
    }

    fn rotate(&mut self, angle: f64, center: Vector2) {
        if let Some(path) = &mut self.texture_path {
            path.rotate(angle, center);
        }
        let pose = DPose2::from_rotation_wrt_center(angle, center);
        self.transform(|p| pose.transform_point(p));
    }

    fn scale(&mut self, scale: Vector2) {
        if let Some(path) = &mut self.texture_path {
            path.scale(scale);
        }
        self.transform(|p| p * scale);
        self.style
            .set_stroke_width(self.style.stroke_width() * (scale.x * scale.y).abs().sqrt());
    }
}

impl FillStroke {
    /// More points are neither needed for a good outline nor accepted from peers.
    pub(crate) const POINTS_MAX: usize = 50_000;

    pub fn new(rings: Vec<Vec<Vector2>>, style: Style) -> Self {
        let mut fill = Self {
            rings,
            style,
            is_ink: false,
            texture_path: None,
            hitboxes: vec![],
        };
        fill.update_geometry();
        fill
    }

    /// Keep the original pressure, bristle direction and halftone phase. Repainting an
    /// erased pen as a uniform bucket fill would change its texture even far from the cut.
    fn textured_images(
        &self,
        outline: &kurbo::BezPath,
        options: &textured::TexturedOptions,
        scale: f64,
        viewport: Option<Aabb>,
    ) -> anyhow::Result<Vec<PaintedImage>> {
        let Some(source) = &self.texture_path else {
            return Ok(if viewport.is_none() {
                textured::paint_area_with_scale(outline, options, scale, None)
            } else {
                textured::paint_area(outline, options, scale, viewport)
            });
        };
        use piet::RenderContext;
        let mut parts = if let Some(viewport) = viewport {
            let Some(visible) = self.bounds().intersection(&viewport) else {
                return Ok(Vec::new());
            };
            let mut painter = textured::MediumPainter::new(
                source.start,
                options,
                Vector2::ZERO,
                scale,
                Some(visible),
            );
            painter.append(&source.segments);
            painter.images()
        } else {
            textured::MediumPainter::export(
                source,
                options,
                Vector2::ZERO,
                scale,
                Some(self.bounds()),
            )
            .into_iter()
            .collect()
        };
        for part in &mut parts {
            let origin = -part.bounds.mins;
            let density = f64::from(part.width) / part.bounds.extents().x;
            let transform =
                kurbo::Affine::scale(density) * kurbo::Affine::translate((origin.x, origin.y));
            let mask = rnote_render::render_raster(part.width, part.height, transform, |cx| {
                cx.fill_even_odd(outline, &piet::Color::WHITE);
                Ok(())
            })?;
            for (rgba, alpha) in part
                .pixels
                .chunks_exact_mut(4)
                .zip(mask.data.iter().skip(3).step_by(4))
            {
                if *alpha != 255 {
                    for channel in rgba {
                        *channel = ((u16::from(*channel) * u16::from(*alpha) + 127) / 255) as u8;
                    }
                }
            }
        }
        parts.retain(|p| p.pixels.iter().skip(3).step_by(4).any(|&a| a > 0));
        Ok(parts)
    }

    /// Pen segments overlap at their joins. Resolve nonzero winding before converting to
    /// the even-odd rings used by the bucket. Otherwise joins become transparent holes.
    pub(crate) fn from_paint(path: kurbo::BezPath, style: Style, is_ink: bool) -> Self {
        use geo::algorithm::bool_ops::FillRule;
        let mut polygons = Vec::new();
        for subpath in path.subpaths() {
            let mut points = Vec::new();
            kurbo::flatten(subpath.iter().copied(), 0.02, |el| {
                if let kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) = el {
                    points.push(Coord { x: p.x, y: p.y });
                }
            });
            if points.len() >= 3 {
                polygons.push(Polygon::new(LineString(points), vec![]));
            }
        }
        let area = MultiPolygon::new(polygons)
            .union_with_fill_rule(&MultiPolygon::new(Vec::new()), FillRule::NonZero);
        let mut fill = Self::new(Vec::new(), style);
        fill.is_ink = is_ink;
        fill.set_polygons(&area);
        fill
    }

    pub(crate) fn rings(&self) -> &[Vec<Vector2>] {
        &self.rings
    }

    fn transform(&mut self, f: impl Fn(Vector2) -> Vector2) {
        for point in self.rings.iter_mut().flatten() {
            *point = f(*point);
        }
    }

    /// A thin strip or an erased hole can be smaller than a row of cached hitboxes.
    pub(crate) fn intersects_path(&self, path: &LineString) -> bool {
        use geo::Intersects;
        path.0.first().is_some_and(|p| {
            self.touches_circle(Vector2::new(p.x, p.y), 0.0)
                || self.rings.iter().any(|ring| path.intersects(&closed(ring)))
        })
    }

    pub(crate) fn enclosed_by(&self, lasso: &Polygon) -> bool {
        use geo::Contains;
        !self.is_empty() && self.rings.iter().all(|ring| lasso.contains(&closed(ring)))
    }

    /// Whether the circle reaches the filled area.
    pub(crate) fn touches_circle(&self, center: Vector2, radius: f64) -> bool {
        let point = Point::new(center.x, center.y);
        self.crossings(center.y).iter().any(|span| {
            // Exact, unlike the hitboxes.
            span.0 <= center.x && center.x <= span.1
        }) || self
            .rings
            .iter()
            .any(|ring| Euclidean.distance(&point, &closed(ring)) <= radius)
    }

    /// Cuts out what a round eraser covers between two positions. Returns false if it does not
    /// reach the area. Nothing is left if the area [Self::is_empty] afterwards.
    pub(crate) fn erase(&mut self, from: Vector2, to: Vector2, radius: f64) -> bool {
        /// Smaller pieces look like dirt that was forgotten.
        const CRUMB_AREA: f64 = 2.0;

        let sweep = sweep(from, to, radius);
        // Every ring on its own, the even-odd rule makes holes of the inner ones.
        let area = MultiPolygon::new(
            self.rings
                .iter()
                .map(|ring| Polygon::new(closed(ring), vec![]))
                .collect(),
        );
        if area
            .boolean_op(&sweep, OpType::Intersection)
            .unsigned_area()
            <= 0.0
        {
            return false;
        }
        let mut rest = area.boolean_op(&sweep, OpType::Difference);
        // A dotted line can contain small, perfectly intentional specks.
        if !self.is_ink {
            rest.0.retain(|piece| piece.unsigned_area() > CRUMB_AREA);
        }
        self.set_polygons(&rest);
        true
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.rings.is_empty()
    }

    fn set_polygons(&mut self, polygons: &MultiPolygon) {
        self.rings = polygons
            .iter()
            .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
            .map(open)
            .collect();
        self.rings = simplified(std::mem::take(&mut self.rings), 0.0);
        self.update_geometry();
    }

    /// The filled spans along a horizontal line.
    fn crossings(&self, y: f64) -> Vec<(f64, f64)> {
        let mut xs = vec![];
        for ring in &self.rings {
            let ends = ring.iter().skip(1).chain(ring.first());
            for (a, b) in ring.iter().zip(ends) {
                if (a.y <= y) != (b.y <= y) {
                    xs.push(a.x + (b.x - a.x) * (y - a.y) / (b.y - a.y));
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        xs.chunks_exact(2).map(|span| (span[0], span[1])).collect()
    }

    /// Boxes covering the area in rows.
    fn gen_hitboxes(&self) -> Vec<Aabb> {
        const ROWS: usize = 32;
        if self.is_empty() {
            return vec![];
        }
        let bounds = self.bounds();
        let height = bounds.extents().y / ROWS as f64;
        (0..ROWS)
            .flat_map(|row| {
                let top = bounds.mins.y + row as f64 * height;
                self.crossings(top + height * 0.5)
                    .into_iter()
                    .map(move |(left, right)| {
                        Aabb::new(Vector2::new(left, top), Vector2::new(right, top + height))
                    })
            })
            .collect()
    }
}

/// A single image, as the edges of several would be visible between the pixels of an export.
fn joined(parts: &[PaintedImage]) -> Option<Image> {
    let first = parts.first()?;
    let scale = f64::from(first.width) / first.bounds.extents().x;
    let bounds = parts
        .iter()
        .map(|part| part.bounds)
        .reduce(|a, b| a.merged(&b))?;
    let size = (bounds.extents() * scale).round();
    let (width, height) = (size.x as usize, size.y as usize);
    let mut data = vec![0; 4 * width * height];
    for part in parts {
        let offset = ((part.bounds.mins - bounds.mins) * scale).round();
        let left = (offset.x as usize).min(width);
        let row_len = 4 * (part.width as usize).min(width - left);
        let rows = data.chunks_exact_mut(4 * width).skip(offset.y as usize);
        for (row, pixels) in rows.zip(part.pixels.chunks_exact(4 * part.width as usize)) {
            row[4 * left..4 * left + row_len].copy_from_slice(&pixels[..row_len]);
        }
    }
    let pixels = Pixels {
        width: width as u32,
        height: height as u32,
        data,
    };
    Some(Image::from_pixels(pixels, bounds))
}

fn closed(ring: &[Vector2]) -> LineString {
    let mut line: LineString = ring.iter().map(|p| Coord { x: p.x, y: p.y }).collect();
    line.close();
    line
}

fn open(line: &LineString) -> Vec<Vector2> {
    let points = line.0.split_last().map_or(&[][..], |(_, points)| points);
    points.iter().map(|c| Vector2::new(c.x, c.y)).collect()
}

/// Leaves out points closer to the outline than the tolerance, and more if there are too many.
pub(crate) fn simplified(mut rings: Vec<Vec<Vector2>>, mut tolerance: f64) -> Vec<Vec<Vector2>> {
    loop {
        if tolerance > 0.0 {
            for ring in &mut rings {
                *ring = open(&closed(ring).simplify(tolerance));
            }
        }
        rings.retain(|ring| ring.len() >= 3);
        if rings.iter().map(Vec::len).sum::<usize>() <= FillStroke::POINTS_MAX {
            return rings;
        }
        tolerance = (tolerance * 2.0).max(0.1);
    }
}

/// The area a circle covers on its way. The circles at the ends are the same for every sweep
/// through a point, so that nothing remains between two of them.
fn sweep(from: Vector2, to: Vector2, radius: f64) -> Polygon {
    /// How far the polygon is off the circle.
    const TOLERANCE: f64 = 0.02;
    let sides = (std::f64::consts::PI / (2.0 * TOLERANCE / radius).min(1.0).sqrt()).clamp(8., 256.);
    let sides = sides.ceil() as usize;
    let points = [from, to].into_iter().flat_map(|center| {
        (0..sides).map(move |i| {
            let angle = std::f64::consts::TAU * i as f64 / sides as f64;
            Point::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            )
        })
    });
    MultiPoint::from_iter(points).convex_hull()
}

/// Rings as arrays of coordinates rounded to 3 decimal places.
mod rings_dp3 {
    use p2d::math::Vector2;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(rings: &[Vec<Vector2>], s: S) -> Result<S::Ok, S::Error> {
        let round = |v: f64| (v * 1000.0).round() / 1000.0;
        rings
            .iter()
            .map(|ring| ring.iter().map(|p| [round(p.x), round(p.y)]).collect())
            .collect::<Vec<Vec<[f64; 2]>>>()
            .serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Vec<Vector2>>, D::Error> {
        let rings = Vec::<Vec<[f64; 2]>>::deserialize(d)?;
        Ok(rings
            .into_iter()
            .map(|ring| ring.into_iter().map(|[x, y]| Vector2::new(x, y)).collect())
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strokes::BrushStroke;
    use rnote_compose::penpath::{Element, Segment};
    use rnote_compose::style::textured::{Medium, TexturedOptions};
    use rnote_compose::{Color, PenPath};

    #[test]
    fn exported_strokes_cover_as_much_as_on_the_zoomed_in_canvas() {
        let options = TexturedOptions {
            medium: Medium::Gouache,
            stroke_width: 4.0,
            stroke_color: Some(Color::BLACK),
            ..Default::default()
        };
        let path = PenPath::new_w_segments(
            Element::new(Vector2::new(10.0, 10.0), 0.6),
            [Segment::LineTo {
                end: Element::new(Vector2::new(610.0, 10.0), 0.6),
            }],
        );
        let stroke = BrushStroke::from_penpath(path, Style::Textured(options));
        let covered = |images: &[Image]| -> f64 {
            let area = |image: &Image| {
                let pixels = f64::from(image.pixel_width * image.pixel_height);
                let alphas = image.data.iter().skip(3).step_by(4);
                alphas.map(|&a| f64::from(a) / 255.0).sum::<f64>()
                    * image.rectangle.bounds().volume()
                    / pixels
            };
            images.iter().map(area).sum()
        };
        let GeneratedContentImages::Full(canvas) = stroke.gen_images(stroke.bounds(), 8.0).unwrap()
        else {
            panic!("only a part of the stroke was painted");
        };
        let svg = stroke.gen_svg().unwrap();
        // The edges of several images would show.
        assert_eq!(svg.svg_data.matches("<image").count(), 1);
        let (canvas, exported) = (covered(&canvas), covered(&[svg.gen_image(4.0).unwrap()]));
        assert!(
            (exported / canvas - 1.0).abs() < 0.03,
            "{exported} instead of {canvas}"
        );
    }

    #[test]
    fn exported_images_are_whole_at_every_scale() {
        let corners = [(0.0, 0.0), (900.0, 0.0), (900.0, 700.0), (0.0, 700.0)];
        let ring = corners.map(|(x, y)| Vector2::new(x, y)).to_vec();
        let options = TexturedOptions {
            medium: Medium::Gouache,
            ..Default::default()
        };
        let fill = FillStroke::new(vec![ring], Style::Textured(options.clone()));
        for scale in [0.5, 1.0, 1.8, 3.0] {
            let parts = textured::paint_area(&fill.outline_path(), &options, scale, None);
            let image = joined(&parts).unwrap();
            let pixels = (image.pixel_width * image.pixel_height) as usize;
            let painted = image.data.chunks_exact(4).filter(|p| p[3] > 0).count();
            assert!(
                painted as f64 > 0.97 * pixels as f64,
                "{painted} at {scale}"
            );
        }
    }
}
