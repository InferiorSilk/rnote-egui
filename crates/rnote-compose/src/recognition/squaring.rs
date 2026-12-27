//! Straightens open polylines which are meant to have right angles and sides of the same length.

use super::shape::AXIS_SNAP;
use p2d::math::Vector2;
use std::f64::consts::FRAC_PI_2;

/// Corners this close to a right angle are meant as one.
const RIGHT_ANGLE_TOLERANCE: f64 = 15.0 * std::f64::consts::PI / 180.0;
/// Parallel sides whose lengths have at least this ratio are meant to be equal.
const EQUAL_RATIO: f64 = 0.85;

/// The orientation of edges at right angles to each other, as the length weighted mean of their
/// angles, which repeat every 90°. Snapped to horizontal if close.
pub(super) fn common_orientation(edges: &[Vector2]) -> f64 {
    let (sin, cos) = edges.iter().fold((0.0, 0.0), |(sin, cos), edge| {
        let quadrupled = 4.0 * edge.y.atan2(edge.x);
        (
            sin + edge.length() * quadrupled.sin(),
            cos + edge.length() * quadrupled.cos(),
        )
    });
    let angle = f64::atan2(sin, cos) / 4.0;
    if angle.abs() < AXIS_SNAP { 0.0 } else { angle }
}

/// The polyline with exact right angles where it almost has them, and equal lengths of the
/// parallel sides between them. The first corner stays in place.
pub(super) fn square_up(corners: &[Vector2]) -> Vec<Vector2> {
    let mut edges: Vec<Vector2> = corners.windows(2).map(|w| w[1] - w[0]).collect();
    for run in
        edges.chunk_by_mut(|a, b| (a.angle_to(*b).abs() - FRAC_PI_2).abs() < RIGHT_ANGLE_TOLERANCE)
    {
        if run.len() > 1 {
            square_run(run);
        }
    }
    let mut corner = corners[0];
    std::iter::once(corner)
        .chain(edges.into_iter().map(|edge| {
            corner += edge;
            corner
        }))
        .collect()
}

fn square_run(edges: &mut [Vector2]) {
    let orientation = common_orientation(edges);
    for edge in edges.iter_mut() {
        let angle = edge.y.atan2(edge.x) - orientation;
        let squared = (angle / FRAC_PI_2).round() * FRAC_PI_2 + orientation;
        *edge = Vector2::new(squared.cos(), squared.sin()) * edge.length();
    }
    for first in 0..2 {
        let mut sides: Vec<&mut Vector2> = edges.iter_mut().skip(first).step_by(2).collect();
        sides.sort_by(|a, b| b.length().total_cmp(&a.length()));
        let mut rest = &mut sides[..];
        while let Some(longest) = rest.first().map(|side| side.length()) {
            let equal = rest.partition_point(|side| side.length() >= longest * EQUAL_RATIO);
            let (group, shorter) = rest.split_at_mut(equal);
            let length = group.iter().map(|side| side.length()).sum::<f64>() / equal as f64;
            for side in group {
                **side = side.normalize() * length;
            }
            rest = shorter;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn squared(corners: &[(f64, f64)]) -> Vec<Vector2> {
        let corners: Vec<Vector2> = corners.iter().map(|&(x, y)| Vector2::new(x, y)).collect();
        square_up(&corners)
    }

    fn assert_close(found: &[Vector2], expected: &[(f64, f64)]) {
        assert_eq!(found.len(), expected.len());
        for (p, &(x, y)) in found.iter().zip(expected) {
            assert!(p.distance(Vector2::new(x, y)) < 1.0, "{found:?}");
        }
    }

    #[test]
    fn brackets_get_right_angles_and_equal_legs() {
        // A bracket with sloping top and uneven legs.
        let bracket = squared(&[(342., 228.), (336., 78.), (885., 92.), (879., 235.)]);
        assert_close(
            &bracket,
            &[(342., 228.), (342., 81.5), (891., 81.5), (891., 228.)],
        );
        assert_eq!(bracket[1].y, bracket[2].y);
        assert!((bracket[0].y - bracket[3].y).abs() < 1e-9);
    }

    #[test]
    fn legs_of_different_lengths_stay_different() {
        let hook = squared(&[(0., 100.), (2., 0.), (300., 3.), (302., 60.)]);
        assert!((hook[3].y - hook[2].y - 57.).abs() < 1.0, "{hook:?}");
    }

    #[test]
    fn tilted_brackets_stay_tilted() {
        let bracket = squared(&[(0., 0.), (70., -70.), (275., 125.), (205., 200.)]);
        let edges: Vec<Vector2> = bracket.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(edges[0].dot(edges[1]).abs() < 1e-6 && edges[1].dot(edges[2]).abs() < 1e-6);
        assert!((edges[0].y / edges[0].x + 1.).abs() < 0.1, "{edges:?}");
    }

    #[test]
    fn zigzags_are_left_alone() {
        let zigzag = [(0., 0.), (50., 80.), (100., 0.), (150., 80.)];
        assert_close(&squared(&zigzag), &zigzag);
    }
}
