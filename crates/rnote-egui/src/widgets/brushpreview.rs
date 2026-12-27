//! A sample stroke drawn like the brush draws on the canvas.

use eframe::egui::{self, ColorImage, Rect, TextureHandle, TextureOptions, Ui, vec2};
use parry2d_f64::math::Vector2;
use rnote_compose::penpath::Element;
use rnote_compose::style::Composer;
use rnote_compose::{Color, PenPath, Style};

const HEIGHT: f32 = 64.0;
/// Wider strokes would hide the shape of the sample.
const STROKE_WIDTH_MAX: f64 = 20.0;

pub fn show(ui: &mut Ui, style: Style) {
    let size = vec2(ui.available_width(), HEIGHT);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
    paint(ui, "settings", rect, style, STROKE_WIDTH_MAX);
}

/// Paints a sample into `rect`. The last sample of every `slot` is kept.
pub fn paint(
    ui: &Ui,
    slot: impl std::hash::Hash + std::fmt::Debug,
    rect: Rect,
    mut style: Style,
    width_max: f64,
) {
    style.set_stroke_width(style.stroke_width().min(width_max));
    let [r, g, b, _] = ui
        .visuals()
        .text_color()
        .to_array()
        .map(|c| f64::from(c) / 255.0);
    let alpha = style.stroke_color().map_or(1.0, |color| color.a);
    style.set_stroke_color(Color::new(r, g, b, alpha));
    if let Style::Textured(options) = &mut style {
        options.seed = Some(0);
        // Nothing would be left to see of a sponge.
        options.sponge = false;
    }

    if let Some(texture) = texture(ui.ctx(), slot, &style, rect.size()) {
        egui::Image::new(&texture).paint_at(ui, rect);
    }
}

fn texture(
    ctx: &egui::Context,
    slot: impl std::hash::Hash + std::fmt::Debug,
    style: &Style,
    size: egui::Vec2,
) -> Option<TextureHandle> {
    let id = egui::Id::unique(("brush-preview", slot));
    let scale = ctx.pixels_per_point();
    let key = format!("{style:?} {size:?} {scale}");
    if let Some((cached, texture)) = ctx.data(|d| d.get_temp::<(String, TextureHandle)>(id))
        && cached == key
    {
        return Some(texture);
    }
    let image = rasterize(style, size, scale)
        .inspect_err(|e| tracing::error!("rendering the brush preview failed, Err: {e:?}"))
        .ok()?;
    let texture = ctx.load_texture("brush-preview", image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, (key, texture.clone())));
    Some(texture)
}

fn rasterize(style: &Style, size: egui::Vec2, scale: f32) -> anyhow::Result<ColorImage> {
    let [width, height] = [size.x, size.y].map(|v| (v * scale).round() as u32);
    let path = sample_path(size);
    let pixels = rnote_render::render_raster(
        width,
        height,
        kurbo::Affine::scale(f64::from(scale)),
        |cx| {
            path.draw_composed(cx, style);
            Ok(())
        },
    )?;
    Ok(ColorImage::from_rgba_premultiplied(
        [pixels.width as usize, pixels.height as usize],
        &pixels.data,
    ))
}

/// Waves show the stroke in every direction, the pressure rises and falls along them.
fn sample_path(size: egui::Vec2) -> PenPath {
    const POINTS: u32 = 96;
    const MARGIN: f64 = 0.12;
    let (width, height) = (f64::from(size.x), f64::from(size.y));
    let waves = (width / height * 0.5).clamp(1.0, 2.5);
    PenPath::try_from_elements((0..=POINTS).map(|i| {
        let t = f64::from(i) / f64::from(POINTS);
        let wave = (t * waves * std::f64::consts::TAU).sin();
        Element::new(
            Vector2::new(
                width * (MARGIN + t * (1.0 - 2.0 * MARGIN)),
                height * 0.5 - wave * height * 0.27,
            ),
            0.2 + 0.8 * (t * std::f64::consts::PI).sin(),
        )
    }))
    .expect("the sample has points")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::widgets::choice::Choice;
    use rnote_engine::pens::pensconfig::BrushConfig;
    use rnote_engine::pens::pensconfig::brushconfig::BrushStyle;

    #[test]
    fn every_brush_style_leaves_ink() {
        for style in BrushStyle::ALL.iter().filter(|s| s.paint() == **s) {
            let config = BrushConfig::default();
            let image = rasterize(&config.style_for(*style), vec2(336.0, 64.0), 1.0).unwrap();
            let painted = image.pixels().iter().filter(|p| p.a() > 0).count();
            assert!(painted > 300, "{style:?}: only {painted} pixels");
        }
    }
}
