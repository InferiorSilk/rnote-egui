use crate::context::{Backend, FillRule, Image};
use crate::{Pixels, RenderCx};
use kurbo::{Affine, BezPath, PathEl, Rect, Size};
use piet::{Color, InterpolationMode, LineCap, LineJoin, StrokeStyle};
use rayon::iter::{IndexedParallelIterator, ParallelIterator};
use rayon::slice::ParallelSliceMut;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tiny_skia::{Mask, Paint, Pixmap, PixmapMut, PixmapPaint, PixmapRef, Transform};

/// Renders `draw` into a new transparent pixel buffer of `width` x `height`,
/// with `transform` mapping user space to pixels.
pub fn render_raster(
    width: u32,
    height: u32,
    transform: Affine,
    draw: impl FnOnce(&mut RenderCx) -> anyhow::Result<()>,
) -> anyhow::Result<Pixels> {
    let mut pixmap = new_pixmap(width, height)?;
    let mut backend = RasterBackend {
        pixmap: pixmap.as_mut(),
        clip: None,
        saved: Vec::new(),
    };
    draw(&mut RenderCx::new(&mut backend, transform))?;
    Ok(into_pixels(pixmap))
}

/// Rasterizes a complete SVG document at its intrinsic size multiplied by `scale`.
pub fn rasterize_svg(svg: &str, scale: f64) -> anyhow::Result<Pixels> {
    let tree = crate::parse_svg(svg)?;
    let size = tree.size();
    let width = (size.width() as f64 * scale).round().max(1.0) as u32;
    let height = (size.height() as f64 * scale).round().max(1.0) as u32;
    let mut pixmap = new_pixmap(width, height)?;
    resvg::render(
        &tree,
        Transform::from_scale(scale as f32, scale as f32),
        &mut pixmap.as_mut(),
    );
    Ok(into_pixels(pixmap))
}

/// Rasterizes the part of a bitmap that `transform` maps onto `width` x `height` pixels.
///
/// `data` are the tightly packed premultiplied RGBA8 pixels of the bitmap, which fills `dst`.
pub fn rasterize_bitmap(
    data: &[u8],
    (data_width, data_height): (u32, u32),
    dst: Rect,
    transform: Affine,
    width: u32,
    height: u32,
) -> anyhow::Result<Pixels> {
    let bitmap = PixmapRef::from_bytes(data, data_width, data_height)
        .ok_or_else(|| anyhow::anyhow!("invalid bitmap size {data_width}x{data_height}"))?;
    let src = Rect::new(0.0, 0.0, data_width as f64, data_height as f64);
    paint_in_bands(width, height, |canvas, y| {
        let transform = Affine::translate((0.0, -f64::from(y))) * transform;
        draw_bitmap(
            canvas,
            bitmap,
            src,
            dst,
            tiny_skia::FilterQuality::Bilinear,
            transform,
            None,
        );
    })
}

/// Rows painted by one task. Small enough to share a page between all cores, large enough that
/// walking the content once per band costs nothing.
const BAND_ROWS: usize = 128;
/// Rows painted above and below a band and thrown away, because tiny-skia dims hairlines on the
/// first and last row of a buffer.
const BAND_OVERLAP: usize = 2;

/// Paints horizontal bands of a new buffer concurrently. `paint` gets a buffer for the band and
/// the row of the whole image it starts at.
fn paint_in_bands(
    width: u32,
    height: u32,
    paint: impl Fn(&mut PixmapMut, f32) + Sync,
) -> anyhow::Result<Pixels> {
    let mut pixmap = new_pixmap(width, height)?;
    if height as usize <= BAND_ROWS {
        paint(&mut pixmap.as_mut(), 0.);
        return Ok(into_pixels(pixmap));
    }
    let row_len = width as usize * tiny_skia::BYTES_PER_PIXEL;
    pixmap
        .data_mut()
        .par_chunks_mut(row_len * BAND_ROWS)
        .enumerate()
        .for_each(|(i, band)| paint_band(width, i * BAND_ROWS, band, &paint));
    Ok(into_pixels(pixmap))
}

/// Paints onto the pixels of the band that starts at the row `y`.
fn paint_band(width: u32, y: usize, band: &mut [u8], paint: impl Fn(&mut PixmapMut, f32)) {
    let row_len = width as usize * tiny_skia::BYTES_PER_PIXEL;
    let rows = band.len() / row_len + 2 * BAND_OVERLAP;
    let mut buffer =
        Pixmap::new(width, rows as u32).expect("bands are smaller than the whole image");
    let kept = BAND_OVERLAP * row_len..BAND_OVERLAP * row_len + band.len();
    buffer.data_mut()[kept.clone()].copy_from_slice(band);
    let first_row = y as f32 - BAND_OVERLAP as f32;
    paint(&mut buffer.as_mut(), first_row);
    band.copy_from_slice(&buffer.data()[kept]);
}

/// Decoded PNGs by the address of their encoded data, which the tree of the scene keeps alive.
type DecodedImages = HashMap<usize, Pixmap>;

/// A parsed SVG with its embedded PNGs decoded, so that panning repeats neither.
pub struct SvgScene {
    tree: usvg::Tree,
    images: DecodedImages,
}

impl SvgScene {
    pub fn new(tree: usvg::Tree) -> Self {
        let mut images = HashMap::new();
        let mut budget = MAX_PIXELS;
        decode_pngs(tree.root(), &mut images, &mut budget);
        Self { tree, images }
    }

    pub fn tree(&self) -> &usvg::Tree {
        &self.tree
    }

    /// Memory taken by the decoded images.
    pub fn image_bytes(&self) -> usize {
        self.images.values().map(|image| image.data().len()).sum()
    }

    /// Rasterizes a region given in the user coordinates of the tree.
    pub fn rasterize_region(
        &self,
        scale: f64,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> anyhow::Result<Pixels> {
        let width_px = (width * scale).ceil().max(1.0) as u32;
        let height_px = (height * scale).ceil().max(1.0) as u32;
        let scale = scale as f32;
        let transform = Transform::from_scale(scale, scale)
            .post_translate(-(x as f32) * scale, -(y as f32) * scale);
        let root = self.tree.root();
        if walkable(root) && self.bandable(root) {
            return paint_in_bands(width_px, height_px, |canvas, y| {
                let ts = transform.post_translate(0., -y);
                self.render_group(root, ts, canvas);
            });
        }
        let mut pixmap = new_pixmap(width_px, height_px)?;
        if walkable(root) {
            self.render_group(root, transform, &mut pixmap.as_mut());
        } else {
            resvg::render(&self.tree, transform, &mut pixmap.as_mut());
        }
        Ok(into_pixels(pixmap))
    }

    /// Whether no node needs work that would be repeated for every band: resvg sizes the layers of
    /// masks, filters and blend modes up to 5x the canvas and decodes images on every call.
    fn bandable(&self, group: &usvg::Group) -> bool {
        group.children().iter().all(|node| match node {
            usvg::Node::Group(group) => {
                (!group.should_isolate() || is_clip_layer(group)) && self.bandable(group)
            }
            usvg::Node::Image(image) => self.decoded(image).is_some(),
            _ => true,
        })
    }

    fn decoded(&self, image: &usvg::Image) -> Option<&Pixmap> {
        self.images.get(&png_data(image)?.as_ptr().addr())
    }

    /// Draws the children that touch the canvas.
    ///
    /// resvg sizes an isolated layer up to 5x the canvas on each axis, so a crop of a page-wide
    /// clipped group costs up to 25x the crop. Clip and opacity are per-pixel, so those layers
    /// are cut to the canvas here. Every other isolated subtree is handed to resvg whole.
    fn render_group(&self, group: &usvg::Group, ts: Transform, canvas: &mut PixmapMut) {
        for node in group.children() {
            if !touches_canvas(node, ts, canvas) {
                continue;
            }
            if let usvg::Node::Image(image) = node
                && let Some(pixels) = self.decoded(image)
            {
                draw_decoded_image(image, pixels, ts, canvas);
                continue;
            }
            match node {
                usvg::Node::Group(group) if !group.should_isolate() => {
                    self.render_group(group, ts.pre_concat(group.transform()), canvas)
                }
                usvg::Node::Group(group) if is_clip_layer(group) => {
                    self.render_layer(group, ts.pre_concat(group.transform()), canvas)
                }
                usvg::Node::Path(path) if is_solid(path) => draw_solid_path(path, ts, canvas),
                node => {
                    // render_node shifts by the node's absolute bounds; cancel that to keep `ts`.
                    // The parent is walkable, so the bounds exist.
                    if let Some(bounds) = node.abs_layer_bounding_box() {
                        resvg::render_node(node, ts.pre_translate(bounds.x(), bounds.y()), canvas);
                    }
                }
            }
        }
    }

    fn render_layer(&self, group: &usvg::Group, ts: Transform, canvas: &mut PixmapMut) {
        let Some(bounds) = group.layer_bounding_box().transform(ts) else {
            return;
        };
        let x0 = (bounds.left().floor() - ANTIALIAS_MARGIN).max(0.);
        let y0 = (bounds.top().floor() - ANTIALIAS_MARGIN).max(0.);
        let x1 = (bounds.right().ceil() + ANTIALIAS_MARGIN).min(canvas.width() as f32);
        let y1 = (bounds.bottom().ceil() + ANTIALIAS_MARGIN).min(canvas.height() as f32);
        let Some(mut layer) = (x1 > x0 && y1 > y0)
            .then(|| Pixmap::new((x1 - x0) as u32, (y1 - y0) as u32))
            .flatten()
        else {
            return;
        };
        let ts = ts.post_translate(-x0, -y0);
        self.render_group(group, ts, &mut layer.as_mut());
        if let Some(clip) = group.clip_path() {
            apply_plain_clip(clip, ts, &mut layer);
        }
        let paint = PixmapPaint {
            opacity: group.opacity().get(),
            ..PixmapPaint::default()
        };
        canvas.draw_pixmap(
            x0 as i32,
            y0 as i32,
            layer.as_ref(),
            &paint,
            Transform::identity(),
            None,
        );
    }
}

/// Same margin as resvg around the bounds of a node, for anti-aliased edges.
const ANTIALIAS_MARGIN: f32 = 2.;

fn png_data(image: &usvg::Image) -> Option<&[u8]> {
    match image.kind() {
        usvg::ImageKind::PNG(data) => Some(data),
        _ => None,
    }
}

/// Decodes the images until `budget` pixels are used up, the remaining ones are left to resvg.
fn decode_pngs(group: &usvg::Group, images: &mut DecodedImages, budget: &mut u64) {
    for node in group.children() {
        match node {
            usvg::Node::Group(group) => decode_pngs(group, images, budget),
            usvg::Node::Image(image) => {
                let Some(data) = png_data(image) else {
                    continue;
                };
                let address = data.as_ptr().addr();
                let pixels = (image.size().width() * image.size().height()) as u64;
                if pixels > *budget || images.contains_key(&address) {
                    continue;
                }
                if let Ok(pixmap) = Pixmap::decode_png(data) {
                    *budget -= pixels;
                    images.insert(address, pixmap);
                }
            }
            _ => {}
        }
    }
}

/// Uses the local bounds, because usvg applies the transform of a `<use>` twice in the absolute ones.
fn touches_canvas(node: &usvg::Node, ts: Transform, canvas: &PixmapMut) -> bool {
    let bounds = match node {
        usvg::Node::Group(group) => group
            .layer_bounding_box()
            .to_rect()
            .transform(ts.pre_concat(group.transform())),
        node => node.stroke_bounding_box().transform(ts),
    };
    bounds.is_none_or(|bounds| {
        bounds.right() > -ANTIALIAS_MARGIN
            && bounds.bottom() > -ANTIALIAS_MARGIN
            && bounds.left() < canvas.width() as f32 + ANTIALIAS_MARGIN
            && bounds.top() < canvas.height() as f32 + ANTIALIAS_MARGIN
    })
}

/// Whether resvg::render_node is only needed for nodes it can draw: it skips horizontal and
/// vertical paths, which have no fill bounds.
fn walkable(group: &usvg::Group) -> bool {
    group.children().iter().all(|node| match node {
        usvg::Node::Group(group) if !group.should_isolate() => walkable(group),
        usvg::Node::Path(path) if is_solid(path) => true,
        node => node.abs_layer_bounding_box().is_some(),
    })
}

fn is_clip_layer(group: &usvg::Group) -> bool {
    group.should_isolate()
        && group.filters().is_empty()
        && group.mask().is_none()
        && group.blend_mode() == usvg::BlendMode::Normal
        && group.clip_path().is_none_or(is_plain_clip)
        && walkable(group)
}

fn is_plain_clip(clip: &usvg::ClipPath) -> bool {
    clip.clip_path().is_none_or(is_plain_clip)
        && clip.root().children().iter().all(|node| {
            matches!(node, usvg::Node::Path(path)
                if path.fill().is_none_or(|fill| matches!(fill.paint(), usvg::Paint::Color(_))))
        })
}

fn is_solid(path: &usvg::Path) -> bool {
    let fill = path.fill().map(|fill| fill.paint());
    let stroke = path.stroke().map(|stroke| stroke.paint());
    [fill, stroke]
        .into_iter()
        .flatten()
        .all(|paint| matches!(paint, usvg::Paint::Color(_)))
}

fn draw_solid_path(path: &usvg::Path, ts: Transform, canvas: &mut PixmapMut) {
    if !path.is_visible() {
        return;
    }
    let source_over = tiny_skia::BlendMode::SourceOver;
    if path.paint_order() == usvg::PaintOrder::FillAndStroke {
        fill_solid_path(path, source_over, ts, canvas);
        stroke_solid_path(path, ts, canvas);
    } else {
        stroke_solid_path(path, ts, canvas);
        fill_solid_path(path, source_over, ts, canvas);
    }
}

fn fill_solid_path(
    path: &usvg::Path,
    blend_mode: tiny_skia::BlendMode,
    ts: Transform,
    canvas: &mut PixmapMut,
) {
    let Some(fill) = path.fill() else { return };
    let bounds = path.data().bounds();
    if bounds.width() == 0. || bounds.height() == 0. {
        return;
    }
    let Some(mut paint) = solid_path_paint(path, fill.paint(), fill.opacity()) else {
        return;
    };
    paint.blend_mode = blend_mode;
    let rule = match fill.rule() {
        usvg::FillRule::NonZero => tiny_skia::FillRule::Winding,
        usvg::FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
    };
    canvas.fill_path(path.data(), &paint, rule, ts, None);
}

fn stroke_solid_path(path: &usvg::Path, ts: Transform, canvas: &mut PixmapMut) {
    if let Some(stroke) = path.stroke()
        && let Some(paint) = solid_path_paint(path, stroke.paint(), stroke.opacity())
    {
        canvas.stroke_path(path.data(), &paint, &stroke.to_tiny_skia(), ts, None);
    }
}

fn solid_path_paint(
    path: &usvg::Path,
    paint: &usvg::Paint,
    opacity: usvg::Opacity,
) -> Option<Paint<'static>> {
    let usvg::Paint::Color(c) = paint else {
        return None;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(c.red, c.green, c.blue, opacity.to_u8());
    paint.anti_alias = path.rendering_mode().use_shape_antialiasing();
    Some(paint)
}

fn draw_decoded_image(image: &usvg::Image, pixels: &Pixmap, ts: Transform, canvas: &mut PixmapMut) {
    if !image.is_visible() {
        return;
    }
    let quality = match image.rendering_mode() {
        usvg::ImageRendering::OptimizeQuality | usvg::ImageRendering::HighQuality => {
            tiny_skia::FilterQuality::Bicubic
        }
        usvg::ImageRendering::Smooth => tiny_skia::FilterQuality::Bilinear,
        usvg::ImageRendering::OptimizeSpeed
        | usvg::ImageRendering::CrispEdges
        | usvg::ImageRendering::Pixelated => tiny_skia::FilterQuality::Nearest,
    };
    let paint = Paint {
        shader: tiny_skia::Pattern::new(
            pixels.as_ref(),
            tiny_skia::SpreadMode::Pad,
            quality,
            1.0,
            Transform::identity(),
        ),
        ..Default::default()
    };
    let size = (pixels.width() as f32, pixels.height() as f32);
    if let Some(rect) = tiny_skia::Rect::from_xywh(0., 0., size.0, size.1) {
        canvas.fill_rect(rect, &paint, ts, None);
    }
}

/// resvg's clip algorithm, on a layer-sized buffer.
fn apply_plain_clip(clip: &usvg::ClipPath, ts: Transform, layer: &mut Pixmap) {
    let Some(mut clip_pixmap) = Pixmap::new(layer.width(), layer.height()) else {
        return;
    };
    clip_pixmap.fill(tiny_skia::Color::BLACK);
    let clip_ts = ts.pre_concat(clip.transform());
    for node in clip.root().children() {
        if let usvg::Node::Path(path) = node
            && path.is_visible()
        {
            fill_solid_path(
                path,
                tiny_skia::BlendMode::Clear,
                clip_ts,
                &mut clip_pixmap.as_mut(),
            );
        }
    }
    if let Some(inner) = clip.clip_path() {
        apply_plain_clip(inner, ts, layer);
    }
    let mut mask = Mask::from_pixmap(clip_pixmap.as_ref(), tiny_skia::MaskType::Alpha);
    mask.invert();
    layer.apply_mask(&mask);
}

/// Largest pixel buffer ever allocated (256 MiB of RGBA8), so hostile sizes fail instead of aborting.
const MAX_PIXELS: u64 = 1 << 26;

pub(crate) fn new_pixmap(width: u32, height: u32) -> anyhow::Result<Pixmap> {
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        anyhow::bail!("pixel buffer size {width}x{height} exceeds the limit");
    }
    Pixmap::new(width, height)
        .ok_or_else(|| anyhow::anyhow!("invalid pixel buffer size {width}x{height}"))
}

fn into_pixels(pixmap: Pixmap) -> Pixels {
    Pixels {
        width: pixmap.width(),
        height: pixmap.height(),
        data: pixmap.take(),
    }
}

struct RasterBackend<'p> {
    pixmap: PixmapMut<'p>,
    clip: Option<Arc<Mask>>,
    saved: Vec<Option<Arc<Mask>>>,
}

impl Backend for RasterBackend<'_> {
    fn save(&mut self) {
        self.saved.push(self.clip.clone());
    }

    fn restore(&mut self) {
        if let Some(clip) = self.saved.pop() {
            self.clip = clip;
        }
    }

    fn clip(&mut self, path: &BezPath, transform: Affine) {
        let mut mask = match &self.clip {
            Some(mask) => Mask::clone(mask),
            None => {
                let Some(mut mask) = Mask::new(self.pixmap.width(), self.pixmap.height()) else {
                    return;
                };
                mask.data_mut().fill(255);
                mask
            }
        };
        match to_path(path) {
            Some(path) => mask.intersect_path(
                &path,
                tiny_skia::FillRule::Winding,
                true,
                to_transform(transform),
            ),
            None => mask.data_mut().fill(0),
        }
        self.clip = Some(Arc::new(mask));
    }

    fn fill(&mut self, path: &BezPath, color: Color, rule: FillRule, transform: Affine) {
        let Some(path) = to_path(path) else { return };
        let rule = match rule {
            FillRule::NonZero => tiny_skia::FillRule::Winding,
            FillRule::EvenOdd => tiny_skia::FillRule::EvenOdd,
        };
        let paint = solid_paint(color);
        self.pixmap.fill_path(
            &path,
            &paint,
            rule,
            to_transform(transform),
            self.clip.as_deref(),
        );
    }

    fn stroke(
        &mut self,
        path: &BezPath,
        color: Color,
        width: f64,
        style: &StrokeStyle,
        transform: Affine,
    ) {
        let Some(path) = to_path(path) else { return };
        let paint = solid_paint(color);
        let stroke = to_stroke(width, style);
        self.pixmap.stroke_path(
            &path,
            &paint,
            &stroke,
            to_transform(transform),
            self.clip.as_deref(),
        );
    }

    fn draw_image(
        &mut self,
        image: &Image,
        src: Rect,
        dst: Rect,
        interp: InterpolationMode,
        transform: Affine,
    ) {
        draw_bitmap(
            &mut self.pixmap,
            image.0.as_ref().as_ref(),
            src,
            dst,
            match interp {
                InterpolationMode::NearestNeighbor => tiny_skia::FilterQuality::Nearest,
                InterpolationMode::Bilinear => tiny_skia::FilterQuality::Bilinear,
            },
            transform,
            self.clip.as_deref(),
        );
    }

    fn draw_svg(&mut self, svg: &str, dst: Rect, transform: Affine) -> anyhow::Result<()> {
        let tree = crate::parse_svg(svg)?;
        let size = tree.size();
        let fit = Affine::translate(dst.origin().to_vec2())
            * Affine::scale_non_uniform(
                dst.width() / size.width() as f64,
                dst.height() / size.height() as f64,
            );
        let ts = to_transform(transform * fit);
        match self.clip.as_deref() {
            None => resvg::render(&tree, ts, &mut self.pixmap),
            Some(mask) => {
                let mut layer = new_pixmap(self.pixmap.width(), self.pixmap.height())?;
                resvg::render(&tree, ts, &mut layer.as_mut());
                self.pixmap.draw_pixmap(
                    0,
                    0,
                    layer.as_ref(),
                    &PixmapPaint::default(),
                    Transform::identity(),
                    Some(mask),
                );
            }
        }
        Ok(())
    }

    fn draw_bands(&mut self, draw: &(dyn Fn(&mut dyn Backend, Affine, Size) + Sync)) -> bool {
        if self.clip.is_some() {
            return false;
        }
        let width = self.pixmap.width();
        let row_len = width as usize * tiny_skia::BYTES_PER_PIXEL;
        let bands = Mutex::new(
            self.pixmap
                .data_mut()
                .chunks_mut(row_len * BAND_ROWS)
                .enumerate(),
        );
        let paint = |canvas: &mut PixmapMut, first_row: f32| {
            let (width, height) = (canvas.width(), canvas.height());
            let mut backend = RasterBackend {
                pixmap: PixmapMut::from_bytes(canvas.data_mut(), width, height)
                    .expect("the pixels of a valid pixmap"),
                clip: None,
                saved: Vec::new(),
            };
            let to_band = Affine::translate((0., -f64::from(first_row)));
            let size = Size::new(f64::from(width), f64::from(height));
            draw(&mut backend, to_band, size);
        };
        let paint_remaining = || {
            loop {
                let band = bands.lock().unwrap().next();
                let Some((i, band)) = band else { return };
                paint_band(width, i * BAND_ROWS, band, paint);
            }
        };
        // Not on the pool of rayon, the frame would wait for the strokes rendered there.
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        std::thread::scope(|scope| {
            for _ in 1..threads {
                scope.spawn(paint_remaining);
            }
            paint_remaining();
        });
        true
    }

    fn clear(&mut self, region: Option<Rect>, color: Color) {
        let (r, g, b, a) = color.as_rgba8();
        let color = tiny_skia::Color::from_rgba8(r, g, b, a);
        match region {
            None => self.pixmap.fill(color),
            Some(region) => {
                let Some(rect) = to_rect(region) else { return };
                let mut paint = Paint::default();
                paint.set_color(color);
                paint.blend_mode = tiny_skia::BlendMode::Source;
                self.pixmap
                    .fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
    }
}

/// Draws the area `src` of the bitmap stretched over `dst`.
fn draw_bitmap(
    canvas: &mut PixmapMut,
    bitmap: PixmapRef,
    src: Rect,
    dst: Rect,
    quality: tiny_skia::FilterQuality,
    transform: Affine,
    clip: Option<&Mask>,
) {
    let (Some(dst_rect), false) = (to_rect(dst), src.is_zero_area()) else {
        return;
    };
    let image_to_dst = Affine::translate(dst.origin().to_vec2())
        * Affine::scale_non_uniform(dst.width() / src.width(), dst.height() / src.height())
        * Affine::translate(-src.origin().to_vec2());
    let paint = Paint {
        shader: tiny_skia::Pattern::new(
            bitmap,
            tiny_skia::SpreadMode::Pad,
            quality,
            1.0,
            to_transform(image_to_dst),
        ),
        ..Default::default()
    };
    canvas.fill_rect(dst_rect, &paint, to_transform(transform), clip);
}

fn solid_paint(color: Color) -> Paint<'static> {
    let (r, g, b, a) = color.as_rgba8();
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint
}

pub(crate) fn to_transform(a: Affine) -> Transform {
    let [sx, ky, kx, sy, tx, ty] = a.as_coeffs().map(|c| c as f32);
    Transform::from_row(sx, ky, kx, sy, tx, ty)
}

fn to_rect(rect: Rect) -> Option<tiny_skia::Rect> {
    let rect = rect.abs();
    tiny_skia::Rect::from_ltrb(
        rect.x0 as f32,
        rect.y0 as f32,
        rect.x1 as f32,
        rect.y1 as f32,
    )
}

pub(crate) fn to_path(path: &BezPath) -> Option<tiny_skia::Path> {
    let mut pb = tiny_skia::PathBuilder::new();
    let p = |p: kurbo::Point| (p.x as f32, p.y as f32);
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(a) => {
                let (x, y) = p(a);
                pb.move_to(x, y)
            }
            PathEl::LineTo(a) => {
                let (x, y) = p(a);
                pb.line_to(x, y)
            }
            PathEl::QuadTo(a, b) => {
                let ((x1, y1), (x, y)) = (p(a), p(b));
                pb.quad_to(x1, y1, x, y)
            }
            PathEl::CurveTo(a, b, c) => {
                let ((x1, y1), (x2, y2), (x, y)) = (p(a), p(b), p(c));
                pb.cubic_to(x1, y1, x2, y2, x, y)
            }
            PathEl::ClosePath => pb.close(),
        }
    }
    pb.finish()
}

fn to_stroke(width: f64, style: &StrokeStyle) -> tiny_skia::Stroke {
    let (line_join, miter_limit) = match style.line_join {
        LineJoin::Miter { limit } => (tiny_skia::LineJoin::Miter, limit as f32),
        LineJoin::Round => (
            tiny_skia::LineJoin::Round,
            LineJoin::DEFAULT_MITER_LIMIT as f32,
        ),
        LineJoin::Bevel => (
            tiny_skia::LineJoin::Bevel,
            LineJoin::DEFAULT_MITER_LIMIT as f32,
        ),
    };
    let line_cap = match style.line_cap {
        LineCap::Butt => tiny_skia::LineCap::Butt,
        LineCap::Round => tiny_skia::LineCap::Round,
        LineCap::Square => tiny_skia::LineCap::Square,
    };
    let mut dashes: Vec<f32> = style.dash_pattern.iter().map(|d| *d as f32).collect();
    if dashes.len() % 2 == 1 {
        dashes.extend_from_within(..);
    }
    tiny_skia::Stroke {
        width: width as f32,
        miter_limit,
        line_cap,
        line_join,
        dash: tiny_skia::StrokeDash::new(dashes, style.dash_offset as f32),
    }
}
