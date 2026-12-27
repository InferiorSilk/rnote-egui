//! Patterns of dots that are fixed to the document. All sizes are in document units.

// Imports
use super::medium::{floor, hash_bits, lerp, smoothstep};
use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2, PI};
use std::sync::LazyLock;

/// The dots of a halftone screen, up to one half round dots and above round holes.
/// `tone` is the part of the area to cover, `scale` the number of pixels per document unit.
pub(super) fn halftone(tone: f32, spacing: f32, x: f32, y: f32, scale: f32) -> f32 {
    let tone = tone.clamp(0., 1.);
    if tone <= 0.01 || tone >= 0.995 {
        return tone.round();
    }
    let period = spacing * scale;
    let turned = FRAC_1_SQRT_2 / spacing;
    let (sin_u, cos_u) = wave((x + y) * turned);
    let (sin_v, cos_v) = wave((x - y) * turned);
    let height = 0.5 - (cos_u + cos_v) * 0.25;
    // Cutting at this height covers the wanted area.
    let cut = |tone: f32| tone * (FRAC_PI_2 - tone * (PI - 2.));
    let level = if tone < 0.5 {
        cut(tone)
    } else {
        1. - cut(1. - tone)
    };
    // The slope vanishes in the middle of dots and holes, but not within half a pixel of it.
    let slope =
        FRAC_PI_2 / period * (sin_u * sin_u + sin_v * sin_v + 4. / (period * period)).sqrt();
    let dots = ((level - height) / slope + 0.5).clamp(0., 1.);
    // Dots smaller than the pixels would interfere with them.
    lerp(tone, dots, smoothstep(2.5, 4.5, period))
}

/// Vary ink uptake at the edges of printed dots. Keep noise in document space
/// so two passes line up, and filter it out before dots become subpixel.
pub(super) fn printed_dots(tone: f32, spacing: f32, x: f32, y: f32, scale: f32, wear: f32) -> f32 {
    let strength = wear * smoothstep(2.5, 6., spacing * scale);
    if strength <= 0. || !(0.01..0.995).contains(&tone) {
        return halftone(tone, spacing, x, y, scale);
    }
    let frequency = 5. / spacing;
    let tooth = super::medium::noise(x * frequency, y * frequency, 91) - 0.5;
    let gain = 0.72 * strength * tone.min(1. - tone);
    halftone(tone + gain * tooth, spacing, x, y, scale)
}

/// Sine and cosine of `turns` full turns.
#[inline]
fn wave(turns: f32) -> (f32, f32) {
    let sine = |turns: f32| {
        let t = turns - floor(turns + 0.5).0;
        let parabola = t * (8. - 16. * t.abs());
        parabola * (0.775 + 0.225 * parabola.abs())
    };
    (sine(turns), sine(turns + 0.25))
}

/// Irregular specks that get more and larger with the tone.
pub(super) fn stipple(tone: f32, spacing: f32, x: f32, y: f32, scale: f32) -> f32 {
    /// Radius of the largest specks relative to the spacing.
    const RADIUS: f32 = 0.62;
    if tone <= 0. {
        return 0.;
    }
    let pixels = spacing * scale;
    let (u, v) = (
        (x * 0.9205 + y * 0.3907) / spacing,
        (y * 0.9205 - x * 0.3907) / spacing,
    );
    let ((u0, column), (v0, row)) = (floor(u), floor(v));
    let mut covered = 0_f32;
    // Specks reach less than one cell away from the middle of their own.
    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let (column, row) = (column + dx, row + dy);
        let grown = (tone - rank(column, row) * 0.94) * 5.;
        if grown <= 0. {
            continue;
        }
        let bits = hash_bits(column, row, 7);
        let part = |shift: u32| ((bits >> shift) & 0xff) as f32 / 255.;
        let center = |v0: f32, d: i32, shift| v0 + d as f32 + (part(shift) - 0.5) * 0.7;
        let (du, dv) = (u - center(u0, dx, 0), v - center(v0, dy, 8));
        let radius = RADIUS * lerp(0.55, 1., part(16)) * grown.min(1.).sqrt();
        let distance = (du * du + dv * dv).sqrt();
        covered = covered.max(((radius - distance) * pixels + 0.5).min(1.));
    }
    let mean = 1. - (-tone * 0.95).exp();
    lerp(mean, covered, smoothstep(1., 1.8, pixels))
}

/// The tone from which on the speck of a cell shows, so that those of every tone are well spread.
fn rank(column: i32, row: i32) -> f32 {
    RANKS[((row & (RANKS_SIZE - 1)) * RANKS_SIZE + (column & (RANKS_SIZE - 1))) as usize]
}

const RANKS_SIZE: i32 = 64;

/// Fills one empty cell after the other, always the one that is farthest from the full ones
/// (after Ulichney's void-and-cluster method).
static RANKS: LazyLock<Vec<f32>> = LazyLock::new(|| {
    const REACH: i32 = 6;
    let count = RANKS_SIZE * RANKS_SIZE;
    let mut crowding = (0..count)
        .map(|i| hash_bits(i, 0, 3) as f32 / u32::MAX as f32 * 0.01)
        .collect::<Vec<_>>();
    let mut ranks = vec![0.; count as usize];
    for n in 0..count {
        let (next, _) = crowding
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(b.1))
            .expect("there are cells");
        ranks[next] = n as f32 / count as f32;
        crowding[next] = f32::INFINITY;
        let (x, y) = (next as i32 % RANKS_SIZE, next as i32 / RANKS_SIZE);
        for dy in -REACH..=REACH {
            for dx in -REACH..=REACH {
                let near =
                    (y + dy).rem_euclid(RANKS_SIZE) * RANKS_SIZE + (x + dx).rem_euclid(RANKS_SIZE);
                crowding[near as usize] += (-((dx * dx + dy * dy) as f32) / 4.5).exp();
            }
        }
    }
    ranks
});

#[cfg(test)]
mod tests {
    use super::*;

    fn mean(pattern: impl Fn(f32, f32) -> f32) -> f32 {
        let samples = 400;
        let at = |i| i as f32 * 0.173;
        (0..samples * samples)
            .map(|i| pattern(at(i % samples), at(i / samples)))
            .sum::<f32>()
            / (samples * samples) as f32
    }

    #[test]
    fn halftone_covers_the_wanted_part_at_every_zoom() {
        for tone in [0.05, 0.2, 0.5, 0.8, 0.95] {
            for scale in [0.2, 0.7, 2., 8.] {
                let covered = mean(|x, y| halftone(tone, 4., x, y, scale));
                assert!(
                    (covered - tone).abs() < 0.03,
                    "{tone} at {scale}: {covered}"
                );
            }
        }
    }

    #[test]
    fn worn_dots_keep_their_density_and_filter_out_at_small_scales() {
        for tone in [0.15, 0.35, 0.6, 0.85] {
            let printed = |x, y| printed_dots(tone, 4., x, y, 3., 1.);
            assert!((mean(printed) - tone).abs() < 0.04);
            assert!(mean(|x, y| (printed(x, y) - halftone(tone, 4., x, y, 3.)).abs()) > 0.01);
            assert_eq!(printed_dots(tone, 4., 1., 2., 0.5, 1.), tone);
            assert_eq!(
                printed_dots(tone, 4., 1., 2., 3., 0.),
                halftone(tone, 4., 1., 2., 3.)
            );
        }
    }

    #[test]
    fn stipple_gets_denser_with_the_tone_at_every_zoom() {
        for scale in [0.2, 2., 8.] {
            let covered = [0.1, 0.3, 0.6, 1.].map(|t| mean(|x, y| stipple(t, 1.5, x, y, scale)));
            assert!(
                covered.is_sorted_by(|a, b| b - a > 0.05),
                "{scale}: {covered:?}"
            );
            assert!(covered[0] > 0.01, "{scale}: {covered:?}");
        }
    }
}
