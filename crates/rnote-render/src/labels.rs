//! Maps telling which shape is on top at every pixel.
use crate::raster::{new_pixmap, to_path, to_transform};
use kurbo::{Affine, BezPath, Point};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, Pixmap, Stroke};

/// What covers a part of the map.
#[derive(Debug, Clone, PartialEq)]
pub enum LabelShape {
    /// The inside of a path by the nonzero rule.
    NonZero(BezPath),
    /// The inside of a path by the even-odd rule.
    EvenOdd(BezPath),
    /// A path with a round stroke of the given width, at least one pixel wide.
    Stroke(BezPath, f64),
    /// Straight lines through points with a width each. They have no holes, even where they are
    /// thinner than a pixel.
    Line(Vec<(Point, f64)>),
}

/// The largest label.
const LABEL_MAX: u32 = 0x00ff_ffff;

/// Paints the shapes on top of each other without antialiasing. Every pixel of the result holds the
/// label of the topmost shape, or 0. Shapes with a label of 0 or beyond 24 bits are left out.
pub fn render_labels(
    width: u32,
    height: u32,
    transform: Affine,
    shapes: impl IntoIterator<Item = (LabelShape, u32)>,
) -> anyhow::Result<Vec<u32>> {
    let mut pixmap = new_pixmap(width, height)?;
    for (shape, label) in shapes {
        if (1..=LABEL_MAX).contains(&label) {
            paint(&mut pixmap, &shape, label, transform);
        }
    }
    Ok(pixmap
        .data()
        .chunks_exact(4)
        .map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]]))
        .collect())
}

fn paint(pixmap: &mut Pixmap, shape: &LabelShape, label: u32, transform: Affine) {
    let [_, r, g, b] = label.to_be_bytes();
    let mut paint = Paint {
        anti_alias: false,
        ..Default::default()
    };
    paint.set_color_rgba8(r, g, b, 255);
    let ts = to_transform(transform);
    let scale = transform.determinant().abs().sqrt();
    match shape {
        LabelShape::NonZero(path) => {
            if let Some(path) = to_path(path) {
                pixmap.fill_path(&path, &paint, FillRule::Winding, ts, None);
            }
        }
        LabelShape::EvenOdd(path) => {
            if let Some(path) = to_path(path) {
                pixmap.fill_path(&path, &paint, FillRule::EvenOdd, ts, None);
            }
        }
        LabelShape::Stroke(path, width) => {
            let stroke = Stroke {
                width: width.max(1.0 / scale) as f32,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            if let Some(path) = to_path(path) {
                pixmap.stroke_path(&path, &paint, &stroke, ts, None);
            }
        }
        LabelShape::Line(points) => {
            let ends = points.iter().skip(1).chain(points.last());
            for (start, end) in points.iter().zip(ends) {
                let [start, end] = [start, end].map(|(p, w)| (transform * *p, w * 0.5 * scale));
                paint_line(pixmap, start, end, [r, g, b, 255]);
            }
        }
    }
}

/// Paints a line with a radius at each end, in pixels.
fn paint_line(pixmap: &mut Pixmap, start: (Point, f64), end: (Point, f64), color: [u8; 4]) {
    /// Lines are painted in parts, as all pixels of the box around a part are looked at.
    const PART_LEN: f64 = 16.0;
    /// Every row or column has a pixel this close to a line.
    const RADIUS_MIN: f64 = 0.75;

    let (width, height) = (pixmap.width() as usize, pixmap.height() as usize);
    let way = end.0 - start.0;
    let radius = |t: f64| (start.1 + (end.1 - start.1) * t).max(RADIUS_MIN);
    let thickest = radius(0.0).max(radius(1.0));
    let bounds = kurbo::Rect::from_points(start.0, end.0).inflate(thickest, thickest);
    let size = kurbo::Rect::new(0.0, 0.0, width as f64, height as f64);
    if !way.is_finite() || !thickest.is_finite() || !bounds.overlaps(size) {
        return;
    }
    let n_parts = (way.hypot() / PART_LEN).ceil().clamp(1.0, 1.0e4);
    let len2 = way.hypot2().max(f64::MIN_POSITIVE);
    for part in 0..n_parts as usize {
        let [from, to] = [part, part + 1].map(|i| start.0 + way * (i as f64 / n_parts));
        let bounds = kurbo::Rect::from_points(from, to)
            .inflate(thickest, thickest)
            .intersect(size);
        for y in bounds.y0.floor() as usize..height.min(bounds.y1.ceil() as usize) {
            let row = &mut pixmap.data_mut()[4 * y * width..][..4 * width];
            for x in bounds.x0.floor() as usize..width.min(bounds.x1.ceil() as usize) {
                let pos = Point::new(x as f64 + 0.5, y as f64 + 0.5) - start.0;
                let t = (pos.dot(way) / len2).clamp(0.0, 1.0);
                if (pos - way * t).hypot2() <= radius(t).powi(2) {
                    row[4 * x..4 * x + 4].copy_from_slice(&color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Rect, Shape};

    #[test]
    fn labels_are_kept_exactly() {
        let labels = [1, 0x7f_80_81, LABEL_MAX];
        let shapes = labels.iter().enumerate().map(|(i, label)| {
            let x = i as f64 * 4.0;
            let rect = Rect::new(x, 0.3, x + 4.0, 7.6).to_path(0.1);
            (LabelShape::NonZero(rect), *label)
        });
        let map = render_labels(12, 8, Affine::IDENTITY, shapes).unwrap();
        for (x, label) in map[4 * 12..5 * 12].iter().enumerate() {
            assert_eq!(*label, labels[x / 4]);
        }
    }

    #[test]
    fn thin_lines_have_no_holes() {
        for end in [(39.0, 13.0), (39.0, 37.0), (17.0, 39.0)] {
            let line = LabelShape::Line(vec![(Point::new(0.3, 0.7), 0.1), (end.into(), 0.1)]);
            let map = render_labels(40, 40, Affine::IDENTITY, [(line, 1)]).unwrap();
            let is_crossed = |lane: usize| {
                (0..40).any(|i| map[lane * 40 + i] == 1) || (0..40).any(|i| map[i * 40 + lane] == 1)
            };
            assert!((0..39).all(is_crossed), "{end:?}");
        }
    }

    #[test]
    fn lines_outside_of_the_map_are_left_out() {
        let points = [(-1.0e9, 4.0), (1.0e9, 4.0), (1.0e9, f64::NAN)];
        let line = LabelShape::Line(points.map(|p| (Point::from(p), 2.0)).to_vec());
        let far = [(4.0, 4.0), (90.0, 90.0)].map(|p| (Point::from(p), 2.0));
        let map = render_labels(
            8,
            8,
            Affine::IDENTITY,
            [(LabelShape::Line(far.to_vec()), 1), (line, 2)],
        )
        .unwrap();
        assert_eq!(map[0], 0);
        assert_eq!(map[63], 1);
    }
}
