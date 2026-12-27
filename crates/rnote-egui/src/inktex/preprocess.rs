//! Turns pen strokes into the inputs of InkTeX, as its own Python code does.
//!
//! Ported from <https://github.com/Wosca/inktex>, MIT License, Copyright (c) 2026 Oscar Laredo.

use std::f64::consts::SQRT_2;

use resvg::tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

pub type Point = (f64, f64);

pub const CHUNK: usize = 8;
const HOP: usize = 7;
const CHUNK_BUCKETS: [usize; 4] = [128, 256, 512, 768];
const SPACING: f64 = 0.05;
const CLIP: f64 = 32.0;
/// How many numbers describe each point.
pub const FEATURES: usize = 20;
/// How many numbers describe each chunk of points.
pub const META: usize = 10;
pub const HEIGHT: usize = 192;
const WIDTHS: [usize; 5] = [256, 512, 768, 1024, 1536];
const GLYPH: f64 = 40.0;
const PADDING: f64 = 12.0;
const SUPERSAMPLE: usize = 3;

pub struct Chunks {
    pub count: usize,
    pub points: Vec<f32>,
    pub point_mask: Vec<bool>,
    pub meta: Vec<f32>,
    pub mask: Vec<bool>,
}

pub struct Strip {
    pub width: usize,
    pub content_width: usize,
    pub pixels: Vec<f32>, // ink channel then stroke order channel
}

fn range(values: impl Iterator<Item = f64>) -> (f64, f64) {
    values.fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

fn extent(stroke: &[Point]) -> (f64, f64) {
    let (x0, x1) = range(stroke.iter().map(|p| p.0));
    let (y0, y1) = range(stroke.iter().map(|p| p.1));
    (x1 - x0, y1 - y0)
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    (values[(n - 1) / 2] + values[n / 2]) * 0.5
}

fn glyph_scale(strokes: &[Vec<Point>]) -> f64 {
    let all: Vec<Point> = strokes.concat();
    let (width, height) = extent(&all);
    let largest = height.max(width).max(1e-6);
    let sizes: Vec<f64> = strokes
        .iter()
        .map(|s| {
            let (w, h) = extent(s);
            h.max(0.5 * w)
        })
        .filter(|&v| v > 1e-6 * largest)
        .collect();
    if sizes.is_empty() {
        return largest;
    }
    let low = if height > 1e-6 { 0.08 * height } else { 1e-6 }.max(1e-6);
    let high = height.max(largest * 0.5).max(1e-6).max(low);
    median(sizes).clamp(low, high)
}

fn arc_lengths(stroke: &[Point]) -> Vec<f64> {
    let mut total = 0.0;
    let mut lengths = vec![0.0];
    for pair in stroke.windows(2) {
        total += (pair[1].0 - pair[0].0).hypot(pair[1].1 - pair[0].1);
        lengths.push(total);
    }
    lengths
}

fn interpolate(stroke: &[Point], lengths: &[f64], at: f64) -> Point {
    let i = lengths
        .partition_point(|&l| l <= at)
        .clamp(1, stroke.len() - 1);
    let span = lengths[i] - lengths[i - 1];
    let t = if span > 0.0 {
        ((at - lengths[i - 1]) / span).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let (a, b) = (stroke[i - 1], stroke[i]);
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn dedupe(stroke: Vec<Point>) -> Vec<Point> {
    if stroke.len() <= 2 {
        return stroke;
    }
    let mut kept = vec![stroke[0]];
    for &p in &stroke[1..stroke.len() - 1] {
        let last = kept[kept.len() - 1];
        if (p.0 - last.0).hypot(p.1 - last.1) >= 1e-3 {
            kept.push(p);
        }
    }
    kept.push(stroke[stroke.len() - 1]);
    kept
}

fn resample(stroke: &[Point], spacing: f64) -> (Vec<Point>, f64) {
    if stroke.len() <= 1 {
        return (stroke.to_vec(), 0.0);
    }
    let lengths = arc_lengths(stroke);
    let total = lengths[lengths.len() - 1];
    if total <= 1e-9 {
        return (stroke[..1].to_vec(), 0.0);
    }
    let steps = (total / spacing).floor() as usize;
    let mut targets: Vec<f64> = (0..=steps).map(|i| i as f64 * spacing).collect();
    if steps == 0 || total - targets[steps] > 1e-6 * total.max(1.0) {
        targets.push(total);
    } else {
        targets[steps] = total;
    }
    (
        targets
            .iter()
            .map(|&t| interpolate(stroke, &lengths, t))
            .collect(),
        total,
    )
}

fn headings(xy: &[Point], threshold: f64) -> (Vec<(f64, f64)>, Vec<(f64, f64)>) {
    let n = xy.len();
    let mut heading = vec![(0.0, 1.0); n];
    let mut last = (0.0, 1.0);
    for i in 1..n {
        let (dx, dy) = (xy[i].0 - xy[i - 1].0, xy[i].1 - xy[i - 1].1);
        if dx.hypot(dy) > threshold {
            last = dy.atan2(dx).sin_cos();
        }
        heading[i] = last;
    }
    if n > 1 {
        heading[0] = heading[1];
    }
    let mut turn = vec![(0.0, 1.0); n];
    for i in 2..n {
        let ((s, c), (ps, pc)) = (heading[i], heading[i - 1]);
        turn[i] = (s * pc - c * ps, c * pc + s * ps);
    }
    (heading, turn)
}

fn chunk_count(len: usize) -> usize {
    if len <= CHUNK {
        1
    } else {
        1 + (len - CHUNK).div_ceil(HOP)
    }
}

pub fn chunks(strokes: &[Vec<Point>]) -> Chunks {
    let h = glyph_scale(strokes);
    let all: Vec<Point> = strokes.concat();
    let (x0, x1) = range(all.iter().map(|p| p.0));
    let origin_x = 0.5 * (x0 + x1);
    let origin_y = median(
        strokes
            .iter()
            .map(|s| {
                let (a, b) = range(s.iter().map(|p| p.1));
                0.5 * (a + b)
            })
            .collect(),
    );
    let normalized: Vec<Vec<Point>> = strokes
        .iter()
        .map(|s| {
            dedupe(
                s.iter()
                    .map(|p| ((p.0 - origin_x) / h, (p.1 - origin_y) / h))
                    .collect(),
            )
        })
        .collect();

    let mut spacing = SPACING;
    let mut resampled: Vec<(Vec<Point>, f64)> =
        normalized.iter().map(|s| resample(s, spacing)).collect();
    for factor in [1.35, 1.8, 2.5, 3.5, 5.0, 7.5] {
        if resampled
            .iter()
            .map(|(s, _)| chunk_count(s.len()))
            .sum::<usize>()
            <= CHUNK_BUCKETS[3]
        {
            break;
        }
        spacing = SPACING * factor;
        resampled = normalized.iter().map(|s| resample(s, spacing)).collect();
    }

    let total_points = resampled.iter().map(|(s, _)| s.len()).sum::<usize>().max(1);
    let mut points = Vec::new();
    let mut point_mask = Vec::new();
    let mut meta = Vec::new();
    let mut count = 0;
    let mut cursor = 0;
    let mut previous_end: Option<Point> = None;
    for (stroke_index, (stroke, arc)) in resampled.iter().enumerate() {
        let n = stroke.len();
        let (sx0, sx1) = range(stroke.iter().map(|p| p.0));
        let (sy0, sy1) = range(stroke.iter().map(|p| p.1));
        let scale = (sx1 - sx0).max(sy1 - sy0).max(1e-4);
        let (heading, turn) = headings(stroke, 1e-9);
        let index_norm = (stroke_index as f64).ln_1p() / 5.0;
        let features: Vec<[f32; FEATURES]> = (0..n)
            .map(|i| {
                let p = stroke[i];
                let (dx, dy) = if i > 0 {
                    (p.0 - stroke[i - 1].0, p.1 - stroke[i - 1].1)
                } else {
                    (0.0, 0.0)
                };
                let progress = if n > 1 {
                    i as f64 / (n - 1) as f64
                } else {
                    0.0
                };
                let jump = match previous_end {
                    Some(end) if i == 0 => (
                        (p.0 - end.0).clamp(-CLIP, CLIP),
                        (p.1 - end.1).clamp(-CLIP, CLIP),
                    ),
                    _ => (0.0, 0.0),
                };
                [
                    p.0.clamp(-CLIP, CLIP),
                    p.1.clamp(-CLIP, CLIP),
                    (p.0 - 0.5 * (sx0 + sx1)) / scale,
                    (p.1 - 0.5 * (sy0 + sy1)) / scale,
                    dx.clamp(-CLIP, CLIP),
                    dy.clamp(-CLIP, CLIP),
                    heading[i].0,
                    heading[i].1,
                    turn[i].0,
                    turn[i].1,
                    (dx.hypot(dy) / spacing).ln_1p(),
                    progress,
                    index_norm,
                    (cursor + i) as f64 / (total_points - 1).max(1) as f64,
                    f64::from(u8::from(i == 0)),
                    f64::from(u8::from(i == n - 1)),
                    // Rnote does not send when the points were drawn.
                    0.,
                    0.,
                    jump.0,
                    jump.1,
                ]
                .map(|v| v as f32)
            })
            .collect();
        cursor += n;
        previous_end = Some(stroke[n - 1]);

        let dot = n == 1 || ((sx1 - sx0).max(sy1 - sy0) < 0.22 && *arc < 0.30);
        for local in 0..chunk_count(n) {
            if count == CHUNK_BUCKETS[3] {
                break;
            }
            let start = local * HOP;
            let end = (start + CHUNK).min(n);
            for k in 0..CHUNK {
                let valid = start + k < end;
                points.extend_from_slice(&if valid {
                    features[start + k]
                } else {
                    [0.0; FEATURES]
                });
                point_mask.push(!valid);
            }
            let part = &stroke[start..end];
            let (w, hh) = extent(part);
            let mean = |f: fn(&Point) -> f64| part.iter().map(f).sum::<f64>() / part.len() as f64;
            meta.extend(
                [
                    mean(|p| p.0).clamp(-CLIP, CLIP),
                    mean(|p| p.1).clamp(-CLIP, CLIP),
                    w.ln_1p(),
                    hh.ln_1p(),
                    arc_lengths(part)[part.len() - 1].ln_1p(),
                    f64::from(features[start][11]),
                    f64::from(features[end - 1][11]),
                    index_norm,
                    (local as f64).ln_1p() / 4.0,
                    f64::from(u8::from(dot)),
                ]
                .map(|v| v as f32),
            );
            count += 1;
        }
    }

    let bucket = CHUNK_BUCKETS
        .into_iter()
        .find(|&b| count <= b)
        .unwrap_or(CHUNK_BUCKETS[3]);
    points.resize(bucket * CHUNK * FEATURES, 0.0);
    point_mask.resize(bucket * CHUNK, true);
    meta.resize(bucket * META, 0.0);
    let mut mask = vec![false; count];
    mask.resize(bucket, true);
    Chunks {
        count: bucket,
        points,
        point_mask,
        meta,
        mask,
    }
}

pub fn strip(strokes: &[Vec<Point>]) -> Strip {
    let all: Vec<Point> = strokes.concat();
    let (low_x, _) = range(all.iter().map(|p| p.0));
    let (low_y, _) = range(all.iter().map(|p| p.1));
    let (w, h) = extent(&all);
    let glyph = GLYPH / glyph_scale(strokes).max(1e-6);
    let fit_h = if h > 1e-9 {
        (HEIGHT as f64 - 2.0 * PADDING) / h
    } else {
        glyph
    };
    let fit_w = if w > 1e-9 {
        (WIDTHS[4] as f64 - 2.0 * PADDING) / w
    } else {
        glyph
    };
    let scale = glyph.min(fit_h).min(fit_w);
    let used = (w * scale + 2.0 * PADDING).ceil() as usize;
    let width = WIDTHS.into_iter().find(|&b| used <= b).unwrap_or(WIDTHS[4]);
    let content_width = used.max(16).min(width);
    let offset = (
        PADDING - low_x * scale,
        (HEIGHT as f64 - h * scale) / 2.0 - low_y * scale,
    );

    let ss = SUPERSAMPLE as f64;
    let line = ((GLYPH / 14.0).clamp(1.6, 3.6) * ss).round() as f32;
    let new_canvas =
        || Pixmap::new((width * SUPERSAMPLE) as u32, (HEIGHT * SUPERSAMPLE) as u32).unwrap();
    let (mut ink, mut order) = (new_canvas(), new_canvas());
    let denominator = (all.len().max(2) - 1) as f64;
    let mut start = 0;
    for stroke in strokes {
        let mapped: Vec<(f32, f32)> = stroke
            .iter()
            .map(|p| {
                (
                    ((p.0 * scale + offset.0) * ss) as f32,
                    ((p.1 * scale + offset.1) * ss) as f32,
                )
            })
            .collect();
        let mut previous: Option<(f32, f32)> = None;
        for (i, &(x, y)) in mapped.iter().enumerate() {
            if let Some((px, py)) = previous
                && i != mapped.len() - 1
                && (x - px).abs().max((y - py).abs()) < 1.0
            {
                continue;
            }
            let progress = 1 + (254.0 * (start + i) as f64 / denominator).round_ties_even() as u32;
            for (canvas, value) in [(&mut ink, 255), (&mut order, progress.min(255) as u8)] {
                let mut paint = Paint::default();
                paint.set_color_rgba8(value, value, value, 255);
                paint.anti_alias = false;
                if let Some((px, py)) = previous {
                    let mut path = PathBuilder::new();
                    path.move_to(px, py);
                    path.line_to(x, y);
                    if let Some(path) = path.finish() {
                        let stroke = Stroke {
                            width: line,
                            ..Default::default()
                        };
                        canvas.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
                    }
                }
                let radius = line / 2.0 + (SQRT_2 as f32 - 1.0) * 0.25;
                if let Some(dot) = PathBuilder::from_circle(x, y, radius) {
                    canvas.fill_path(&dot, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            previous = Some((x, y));
        }
        start += stroke.len();
    }

    let mut pixels = vec![0.0f32; 2 * HEIGHT * width];
    for y in 0..HEIGHT {
        for x in 0..width {
            let (mut sum, mut latest) = (0u32, 0u8);
            for dy in 0..SUPERSAMPLE {
                for dx in 0..SUPERSAMPLE {
                    let at =
                        ((y * SUPERSAMPLE + dy) * width * SUPERSAMPLE + x * SUPERSAMPLE + dx) * 4;
                    sum += u32::from(ink.data()[at]);
                    latest = latest.max(order.data()[at]);
                }
            }
            let level = (f64::from(sum) / 9.0).round() as u8;
            let latest = if level > 0 { latest.max(1) } else { 0 };
            pixels[y * width + x] = f32::from(level) / 255.0;
            pixels[HEIGHT * width + y * width + x] = f32::from(latest) / 255.0;
        }
    }
    Strip {
        width,
        content_width,
        pixels,
    }
}
