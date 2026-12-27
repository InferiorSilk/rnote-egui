// Modules
mod element;
mod segment;

// Re-exports
pub use element::Element;
pub use segment::Segment;

// Imports
use crate::Transformable;
use crate::ext::{KurboShapeExt, Vector2Ext};
use crate::shapes::{CubicBezier, Line, QuadraticBezier, Shapeable};
use kurbo::Shape;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename = "pen_path")]
/// a pen path, consisting of segments of pen input elements
pub struct PenPath {
    /// The path start
    #[serde(rename = "start")]
    pub start: Element,
    /// The segments
    #[serde(rename = "segments")]
    pub segments: Vec<Segment>,
}

impl Shapeable for PenPath {
    fn bounds(&self) -> Aabb {
        let mut bounds = Aabb::from_points(std::iter::once(self.start.pos));

        let mut prev = self.start;
        for seg in self.segments.iter() {
            match seg {
                Segment::LineTo { end } => {
                    bounds.take_point(end.pos);

                    prev = *end;
                }
                Segment::QuadBezTo { cp, end } => {
                    let quadbez = QuadraticBezier {
                        start: prev.pos,
                        cp: *cp,
                        end: end.pos,
                    };

                    bounds.merge(&quadbez.outline_path().bounding_box().bounds_to_p2d_aabb());
                    prev = *end;
                }
                Segment::CubBezTo { cp1, cp2, end } => {
                    let cubbez = CubicBezier {
                        start: prev.pos,
                        cp1: *cp1,
                        cp2: *cp2,
                        end: end.pos,
                    };

                    bounds.merge(&cubbez.outline_path().bounding_box().bounds_to_p2d_aabb());
                    prev = *end;
                }
            }
        }

        bounds
    }

    fn hitboxes(&self) -> Vec<Aabb> {
        self.hitboxes_w_segs_indices()
            .into_iter()
            .flat_map(|(_, hb)| hb)
            .collect()
    }

    fn outline_path(&self) -> kurbo::BezPath {
        kurbo::BezPath::from_iter(self.to_kurbo_el_iter())
    }
}

impl Transformable for PenPath {
    fn translate(&mut self, offset: Vector2) {
        self.start.translate(offset);
        self.segments.iter_mut().for_each(|segment| {
            segment.translate(offset);
        });
    }

    fn rotate(&mut self, angle: f64, center: Vector2) {
        self.start.rotate(angle, center);
        self.segments.iter_mut().for_each(|segment| {
            segment.rotate(angle, center);
        });
    }

    fn scale(&mut self, scale: Vector2) {
        self.start.scale(scale);
        self.segments.iter_mut().for_each(|segment| {
            segment.scale(scale);
        });
    }
}

impl PenPath {
    /// A new pen path
    pub fn new(start: Element) -> Self {
        Self {
            start,
            segments: Vec::default(),
        }
    }

    /// A new pen path with segments
    pub fn new_w_segments(start: Element, segments: impl IntoIterator<Item = Segment>) -> Self {
        Self {
            start,
            segments: segments.into_iter().collect(),
        }
    }

    /// extracts the elements from the path. the path shape will be lost, as only the actual input elements are returned.
    pub fn into_elements(self) -> Vec<Element> {
        let mut elements = vec![self.start];

        elements.extend(self.segments.into_iter().map(|seg| match seg {
            Segment::LineTo { end } => end,
            Segment::QuadBezTo { end, .. } => end,
            Segment::CubBezTo { end, .. } => end,
        }));

        elements
    }

    /// Try to create a pen path from the elements. the first element will be the start
    pub fn try_from_elements(elements_iter: impl IntoIterator<Item = Element>) -> Option<Self> {
        let mut elements_iter = elements_iter.into_iter();

        let start = elements_iter.next()?;
        let segments = elements_iter
            .map(|el| Segment::LineTo { end: el })
            .collect::<Vec<Segment>>();

        Some(Self { start, segments })
    }

    /// Checks whether bounds collide with the path. If it does, it returns the indices of the colliding segments
    ///
    /// `loosened` loosens the segments hitboxes by the value
    pub fn hittest(&self, hit: &Aabb, loosened: f64) -> Vec<usize> {
        self.hitboxes_w_segs_indices()
            .into_iter()
            .filter_map(|(i, seg_hitboxes)| {
                seg_hitboxes
                    .into_iter()
                    .any(|hitbox| hitbox.loosened(loosened).intersects(hit))
                    .then_some(i?)
            })
            .collect()
    }

    /// Returns segment indices whose hitboxes intersect a circle of `radius` around `center`,
    /// accounting for `loosened` stroke half-width with Euclidean distance.
    pub fn hittest_circle(&self, center: Vector2, radius: f64, loosened: f64) -> Vec<usize> {
        /// Covers the rounding errors of the points on curves.
        const ROUNDING_MARGIN: f64 = 1e-6;
        let total_r = radius + loosened;
        let is_hit = |hitbox: &Aabb| {
            let dx = center[0] - center[0].clamp(hitbox.mins[0], hitbox.maxs[0]);
            let dy = center[1] - center[1].clamp(hitbox.mins[1], hitbox.maxs[1]);
            dx * dx + dy * dy <= total_r.powi(2)
        };
        let mut start = self.start;
        self.segments
            .iter()
            .enumerate()
            .filter_map(|(i, seg)| {
                let from = std::mem::replace(&mut start, seg.end());
                // The hitboxes are only generated for the few segments close to the circle.
                let is_close = seg
                    .control_bounds(from.pos)
                    .loosened(total_r + ROUNDING_MARGIN)
                    .contains_local_point(center);
                (is_close && seg.hitboxes(from.pos).iter().any(is_hit)).then_some(i)
            })
            .collect()
    }

    fn hitboxes_w_segs_indices(&self) -> Vec<(Option<usize>, Vec<Aabb>)> {
        let mut hitboxes = Vec::with_capacity(self.segments.len());
        if self.segments.is_empty() {
            return vec![(
                None,
                vec![Aabb::from_half_extents(
                    self.start.pos,
                    Vector2::splat(self.start.pressure),
                )],
            )];
        }

        let mut prev = self.start;
        for (i, seg) in self.segments.iter().enumerate() {
            hitboxes.push((Some(i), seg.hitboxes(prev.pos)));
            prev = seg.end();
        }

        hitboxes
    }

    /// Convert to [kurbo::BezPath], flattened to the given precision.
    pub fn to_kurbo_flattened(&self, tolerance: f64) -> kurbo::BezPath {
        let elements = self.to_kurbo_el_iter();

        let mut bezpath = kurbo::BezPath::new();
        kurbo::flatten(elements, tolerance, |el| bezpath.push(el));

        bezpath
    }

    fn to_kurbo_el_iter(&self) -> impl Iterator<Item = kurbo::PathEl> + '_ {
        std::iter::once(kurbo::PathEl::MoveTo(self.start.pos.to_kurbo_point())).chain(
            self.segments.iter().map(|s| match s {
                Segment::LineTo { end } => kurbo::PathEl::LineTo(end.pos.to_kurbo_point()),
                Segment::QuadBezTo { cp, end } => {
                    kurbo::PathEl::QuadTo(cp.to_kurbo_point(), end.pos.to_kurbo_point())
                }
                Segment::CubBezTo { cp1, cp2, end } => kurbo::PathEl::CurveTo(
                    cp1.to_kurbo_point(),
                    cp2.to_kurbo_point(),
                    end.pos.to_kurbo_point(),
                ),
            }),
        )
    }
}

/// The length of traced segments. Short ones are drawn smoothly and can be erased precisely.
const TRACE_SEGMENT_LENGTH: f64 = 1.0;
/// The precision in document units to which curves are traced.
const TRACE_TOLERANCE: f64 = 0.1;

impl PenPath {
    /// Pen paths of constant pressure following every part of the path.
    pub fn trace(path: kurbo::BezPath) -> Vec<Self> {
        let mut parts: Vec<Vec<kurbo::Point>> = Vec::new();
        kurbo::flatten(path, TRACE_TOLERANCE, |element| {
            let end = match element {
                kurbo::PathEl::MoveTo(start) => return parts.push(vec![start]),
                kurbo::PathEl::ClosePath => parts.last().and_then(|points| points.first()).copied(),
                element => element.end_point(),
            };
            let Some((points, end)) = parts.last_mut().zip(end) else {
                return;
            };
            let Some(&from) = points.last() else {
                return;
            };
            let steps = (from.distance(end) / TRACE_SEGMENT_LENGTH).ceil().max(1.0);
            points.extend((1..=steps as usize).map(|step| from.lerp(end, step as f64 / steps)));
        });
        parts
            .into_iter()
            .filter_map(|points| {
                Self::try_from_elements(points.into_iter().map(|point| {
                    Element::new(Vector2::from_kurbo_point(point), Element::PRESSURE_DEFAULT)
                }))
            })
            .collect()
    }
}

impl Segment {
    /// The bounds of all points defining the segment, which contain it.
    fn control_bounds(&self, start: Vector2) -> Aabb {
        match self {
            Segment::LineTo { end } => Aabb::from_points([start, end.pos]),
            Segment::QuadBezTo { cp, end } => Aabb::from_points([start, *cp, end.pos]),
            Segment::CubBezTo { cp1, cp2, end } => Aabb::from_points([start, *cp1, *cp2, end.pos]),
        }
    }

    fn hitboxes(&self, start: Vector2) -> Vec<Aabb> {
        let lines = match self {
            Segment::LineTo { end } => {
                let line = Line {
                    start,
                    end: end.pos,
                };
                line.split(no_subsegments_for_segment_len((end.pos - start).length()))
            }
            Segment::QuadBezTo { cp, end } => {
                let quadbez = QuadraticBezier {
                    start,
                    cp: *cp,
                    end: end.pos,
                };
                quadbez.approx_with_lines(no_subsegments_for_segment_len(
                    quadbez.outline_path().perimeter(0.25),
                ))
            }
            Segment::CubBezTo { cp1, cp2, end } => {
                let cubbez = CubicBezier {
                    start,
                    cp1: *cp1,
                    cp2: *cp2,
                    end: end.pos,
                };
                cubbez.approx_with_lines(no_subsegments_for_segment_len(
                    cubbez.outline_path().perimeter(0.25),
                ))
            }
        };
        lines.into_iter().map(|line| line.bounds()).collect()
    }
}

impl Extend<Segment> for PenPath {
    fn extend<T: IntoIterator<Item = Segment>>(&mut self, iter: T) {
        self.segments.extend(iter);
    }
}

/// Calculates the number subsegment elements (for hitboxes/ flattening of bezier curve)
/// for the given segment length, capped with a maximum no of hitbox elements
pub(crate) fn no_subsegments_for_segment_len(len: f64) -> i32 {
    // Maximum hitbox diagonal ( below the threshold )
    const MAX_HITBOX_DIAGONAL: f64 = 15.0;
    const MAX_SUBSEGMENT_ELEMENTS: i32 = 5;

    if len < MAX_HITBOX_DIAGONAL * f64::from(MAX_SUBSEGMENT_ELEMENTS) {
        ((len / MAX_HITBOX_DIAGONAL).ceil() as i32).max(1)
    } else {
        // capping the no of elements for bigger len's,
        // avoiding huge amounts of hitboxes for large strokes that are drawn when zoomed out
        MAX_SUBSEGMENT_ELEMENTS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_circle_hits_the_segments_whose_hitboxes_it_reaches() {
        let el = |x: f64, y: f64| Element::new(Vector2::new(x, y), 0.5);
        let segments = (0..200).map(|i| {
            let x = f64::from(i) * 7.;
            let y = (x * 0.05).sin() * 60.;
            let end = el(x + 7., y);
            match i % 3 {
                0 => Segment::LineTo { end },
                1 => Segment::QuadBezTo {
                    cp: Vector2::new(x + 3., y + 25.),
                    end,
                },
                _ => Segment::CubBezTo {
                    cp1: Vector2::new(x - 20., y - 30.),
                    cp2: Vector2::new(x + 25., y + 40.),
                    end,
                },
            }
        });
        let path = PenPath::new_w_segments(el(0., 0.), segments);
        for i in 0..400 {
            let center = Vector2::new(f64::from(i) * 3.5, f64::from(i % 40) * 4. - 80.);
            let expected: Vec<usize> = path
                .hitboxes_w_segs_indices()
                .into_iter()
                .filter(|(_, hitboxes)| {
                    hitboxes.iter().any(|hitbox| {
                        center.distance_squared(center.clamp(hitbox.mins, hitbox.maxs)) <= 81.
                    })
                })
                .filter_map(|(i, _)| i)
                .collect();
            assert_eq!(path.hittest_circle(center, 8., 1.), expected);
        }
    }
}
