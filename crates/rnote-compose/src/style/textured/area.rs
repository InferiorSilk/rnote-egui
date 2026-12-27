// Imports
use super::TexturedOptions;
use super::medium::{PaintedImage, Shading, painting_scale};
use crate::ext::AabbExt;
use kurbo::Shape;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rayon::prelude::*;

/// Edge length of the images in pixels.
const IMAGE_SIZE: i32 = 1024;
/// Lines per pixel on which the area is measured.
const LINES: i32 = 5;

/// Fills the area as if it was evenly pressed on with the medium, with images of one or two
/// times `image_scale` pixels per document unit. Overlapping parts of it are holes.
/// Images outside of the region are left out.
///
/// The texture is the one strokes of the same medium have at the same place.
pub fn paint_area(
    area: &kurbo::BezPath,
    options: &TexturedOptions,
    image_scale: f64,
    region: Option<Aabb>,
) -> Vec<PaintedImage> {
    // Zoomed out, more pixels of a large area would take too much memory.
    let scale = painting_scale(options.medium, image_scale).min(image_scale * 2.);
    paint_area_with_scale(area, options, scale, region)
}

/// Paint on a grid whose resolution has already been limited by the export budget.
pub fn paint_area_with_scale(
    area: &kurbo::BezPath,
    options: &TexturedOptions,
    scale: f64,
    region: Option<Aabb>,
) -> Vec<PaintedImage> {
    if area.is_empty() || options.stroke_color.is_none() || !scale.is_normal() || scale <= 0. {
        return vec![];
    }
    let shading = Shading::new(options, Vector2::ZERO, scale);
    let outline = roughened(area, &shading);
    let bounds = Aabb::from_kurbo_rect(outline.bounding_box());
    let Some(bounds) = region.map_or(Some(bounds), |region| region.intersection(&bounds)) else {
        return vec![];
    };
    let mins = (bounds.mins * scale).floor();
    let maxs = (bounds.maxs * scale).ceil();
    let (left, top) = (mins.x as i32, mins.y as i32);
    let (right, bottom) = (maxs.x as i32, maxs.y as i32);
    let crossings = crossings(&outline, scale, top, bottom);

    let blocks = (top.div_euclid(IMAGE_SIZE)..=bottom.div_euclid(IMAGE_SIZE))
        .flat_map(|y| {
            (left.div_euclid(IMAGE_SIZE)..=right.div_euclid(IMAGE_SIZE)).map(move |x| (x, y))
        })
        .collect::<Vec<_>>();
    blocks
        .into_par_iter()
        .filter_map(|(x, y)| {
            let (x0, y0) = (left.max(x * IMAGE_SIZE), top.max(y * IMAGE_SIZE));
            let (x1, y1) = (
                right.min((x + 1) * IMAGE_SIZE),
                bottom.min((y + 1) * IMAGE_SIZE),
            );
            if x0 >= x1 || y0 >= y1 {
                return None;
            }
            let width = (x1 - x0) as usize;
            let mut pixels = vec![0; width * (y1 - y0) as usize * 4];
            let painted = pixels
                .par_chunks_exact_mut(width * 4)
                .zip(y0..y1)
                .map(|(row, y)| {
                    let lines = ((y - top) * LINES) as usize;
                    let lines = &crossings[lines..lines + LINES as usize];
                    let mut painted = false;
                    for (i, covered) in coverage(lines, x0, width).into_iter().enumerate() {
                        if covered > 0. {
                            painted = true;
                            row[i * 4..i * 4 + 4].copy_from_slice(&shading.fill(
                                x0 + i as i32,
                                y,
                                covered,
                            ));
                        }
                    }
                    painted
                })
                .reduce(|| false, |a, b| a | b);
            let corner = |x: i32, y: i32| Vector2::new(f64::from(x), f64::from(y)) / scale;
            painted.then(|| PaintedImage {
                bounds: Aabb::new(corner(x0, y0), corner(x1, y1)),
                width: width as u32,
                height: (y1 - y0) as u32,
                pixels,
            })
        })
        .collect()
}

/// The outline as the medium leaves it, made of lines.
fn roughened(area: &kurbo::BezPath, shading: &Shading) -> kurbo::BezPath {
    /// Length of the lines in document units.
    const STEP: f64 = 0.7;
    let moved = |p: kurbo::Point| kurbo::Point::from(shading.roughen(p.x, p.y));
    let mut outline = kurbo::BezPath::new();
    let (mut first, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
    kurbo::flatten(area, 0.05, |el| {
        let to = match el {
            kurbo::PathEl::MoveTo(to) => {
                (first, last) = (to, to);
                return outline.move_to(moved(to));
            }
            kurbo::PathEl::LineTo(to) => to,
            _ => first,
        };
        let steps = ((to - last).hypot() / STEP).ceil().clamp(1., 10_000.);
        for i in 1..=steps as usize {
            outline.line_to(moved(last.lerp(to, i as f64 / steps)));
        }
        last = to;
    });
    outline
}

/// Where the lines through the pixels from `top` to `bottom` enter and leave the area, in pixels.
fn crossings(area: &kurbo::BezPath, scale: f64, top: i32, bottom: i32) -> Vec<Vec<f32>> {
    let mut crossings = vec![vec![]; ((bottom - top) * LINES) as usize];
    let to_line = |y: f64| (y * scale - f64::from(top)) * f64::from(LINES) - 0.5;
    let mut add = |from: kurbo::Point, to: kurbo::Point| {
        let (from, to) = if from.y < to.y {
            (from, to)
        } else {
            (to, from)
        };
        let (start, end) = (to_line(from.y), to_line(to.y));
        let slope = (to.x - from.x) / (end - start);
        let lines =
            start.ceil().max(0.) as usize..(end.ceil().max(0.) as usize).min(crossings.len());
        for line in lines {
            let x = from.x + (line as f64 - start) * slope;
            crossings[line].push((x * scale) as f32);
        }
    };
    let (mut first, mut last) = (kurbo::Point::ZERO, kurbo::Point::ZERO);
    area.iter().for_each(|el| match el {
        kurbo::PathEl::MoveTo(to) => {
            add(last, first);
            (first, last) = (to, to);
        }
        kurbo::PathEl::LineTo(to) => {
            add(last, to);
            last = to;
        }
        _ => {
            add(last, first);
            last = first;
        }
    });
    add(last, first);
    for line in &mut crossings {
        line.sort_unstable_by(f32::total_cmp);
    }
    crossings
}

/// How much of every pixel in a row from `left` is within the area.
fn coverage(lines: &[Vec<f32>], left: i32, width: usize) -> Vec<f32> {
    // Changes from pixel to pixel, so that wide areas don't take longer.
    let mut changes = vec![0.; width + 2];
    let mut change = |x: f32, by: f32| {
        let x = (x - left as f32).clamp(0., width as f32);
        let part = x.fract();
        changes[x as usize] += by * (1. - part);
        changes[x as usize + 1] += by * part;
    };
    for span in lines.iter().flat_map(|line| line.chunks_exact(2)) {
        change(span[0], 1.);
        change(span[1], -1.);
    }
    let mut sum = 0.;
    changes.truncate(width);
    for value in &mut changes {
        sum += *value;
        // What remains of rounding is not a part of the area.
        *value = if sum > 1e-3 {
            (sum / lines.len() as f32).min(1.)
        } else {
            0.
        };
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::super::{Medium, MediumPainter};
    use super::*;
    use crate::penpath::{Element, Segment};
    use kurbo::Rect;
    use std::collections::HashMap;

    /// The alpha of all painted pixels.
    fn alphas(images: Vec<PaintedImage>) -> HashMap<(i32, i32), u8> {
        let mut alphas = HashMap::new();
        for image in images {
            let scale = f64::from(image.width) / image.bounds.extents().x;
            let left = (image.bounds.mins.x * scale).round() as i32;
            let top = (image.bounds.mins.y * scale).round() as i32;
            for (i, pixel) in image.pixels.chunks_exact(4).enumerate() {
                let (x, y) = (i as i32 % image.width as i32, i as i32 / image.width as i32);
                if pixel[3] > 0 {
                    let twice = alphas.insert((left + x, top + y), pixel[3]);
                    assert!(twice.is_none(), "the images overlap");
                }
            }
        }
        alphas
    }

    fn options(medium: Medium) -> TexturedOptions {
        TexturedOptions {
            medium,
            stroke_width: 40.,
            ..Default::default()
        }
    }

    #[test]
    fn holes_and_partly_covered_pixels_are_respected() {
        let mut area = Rect::new(-10., 10., 610., 40.25).to_path(0.1);
        area.extend(Rect::new(100., 20., 200., 30.).path_elements(0.1));
        let painted = alphas(paint_area(&area, &options(Medium::Airbrush), 2., None));
        assert_eq!(painted.get(&(-20, 20)), Some(&255));
        assert_eq!(painted.get(&(1219, 79)), Some(&255));
        assert_eq!(painted.get(&(-21, 40)), None);
        assert_eq!(painted.get(&(300, 50)), None);
        assert!(painted[&(300, 80)].abs_diff(128) < 30);
        assert_eq!(painted.len(), 1240 * 61 - 200 * 20);
    }

    #[test]
    fn a_region_does_not_change_the_texture() {
        let area = kurbo::Circle::new((300., 300.), 250.).to_path(0.1);
        let region = Aabb::new(Vector2::new(133.3, 50.1), Vector2::new(300., 321.));
        for medium in [Medium::Halftone, Medium::Gouache, Medium::Crayon] {
            let whole = alphas(paint_area(&area, &options(medium), 2.5, None));
            let part = alphas(paint_area(&area, &options(medium), 2.5, Some(region)));
            assert!(part.len() > 10_000);
            for (at, alpha) in part {
                assert!(whole[&at].abs_diff(alpha) <= 1, "{medium:?} at {at:?}");
            }
        }
    }

    #[test]
    fn strokes_have_the_same_texture() {
        let start = Element::new(Vector2::new(0., 50.), 1.);
        let end = Element::new(Vector2::new(200., 50.), 1.);
        let area = Rect::new(20., 45., 180., 55.).to_path(0.1);
        for medium in [Medium::Gouache, Medium::DryInk] {
            let mut painter = MediumPainter::new(start, &options(medium), Vector2::ZERO, 2., None);
            painter.append(&[Segment::LineTo { end }]);
            let stroke = alphas(painter.images());
            let inside = alphas(paint_area(&area, &options(medium), 2., None))
                .into_iter()
                .filter(|((x, y), _)| (45..355).contains(x) && (95..105).contains(y));
            for (at, alpha) in inside {
                assert!(stroke[&at].abs_diff(alpha) <= 1, "{medium:?} at {at:?}");
            }
        }
    }
}
