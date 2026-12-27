//! The papers to choose from, each shown as a piece of it with some dark paint on.

use super::choice::Choice;
use crate::theme;
use eframe::egui::{
    self, Color32, ColorImage, Response, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions,
    Ui, Vec2, vec2,
};
use rnote_engine::document::Paper;
use rnote_engine::document::paper::on_paper;

const SIZE: Vec2 = vec2(44.0, 30.0);
const ROUNDING: f32 = 5.0;
const PAINT: Color32 = Color32::from_rgb(0x6B, 0x40, 0x30);

/// One button per paper in the page `color`. The strength is the one of the document.
pub fn show(ui: &mut Ui, paper: &mut Paper, color: Color32, strength: f64) -> Response {
    ui.spacing_mut().item_spacing.x = 6.0;
    Paper::ALL
        .iter()
        .map(|variant| {
            let mut response = swatch(ui, *variant, *variant == *paper, color, strength);
            if response.clicked() && *variant != *paper {
                *paper = *variant;
                response.mark_changed();
            }
            response
        })
        .reduce(|a, b| a | b)
        .expect("there is at least one paper")
}

fn swatch(ui: &mut Ui, paper: Paper, selected: bool, color: Color32, strength: f64) -> Response {
    let (rect, response) = ui.allocate_exact_size(SIZE, Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::RadioButton,
            ui.is_enabled(),
            selected,
            paper.label(),
        )
    });
    if ui.is_rect_visible(rect) {
        let p = theme::palette(ui);
        let texture = texture(ui.ctx(), paper, color, strength.clamp(0.0, 1.0) as f32);
        egui::Image::new(&texture)
            .corner_radius(ROUNDING)
            .paint_at(ui, rect);
        let stroke = if selected || response.has_focus() {
            Stroke::new(2.0, p.accent)
        } else if response.hovered() {
            Stroke::new(1.0, p.fg_muted)
        } else {
            Stroke::new(1.0, p.borders)
        };
        ui.painter()
            .rect_stroke(rect, ROUNDING, stroke, StrokeKind::Outside);
    }
    response.on_hover_text(paper.label())
}

/// A piece of the paper in the size it has at a zoom of 100%.
fn texture(ctx: &egui::Context, paper: Paper, color: Color32, strength: f32) -> TextureHandle {
    let id = egui::Id::unique(("paper-preview", paper.label()));
    let shown = (color, strength);
    let cached = ctx.data(|d| d.get_temp::<(TextureHandle, (Color32, f32))>(id));
    if let Some((texture, _)) = cached.filter(|(_, cached)| *cached == shown) {
        return texture;
    }
    let image = piece(paper, color, strength);
    let texture = ctx.load_texture("paper-preview", image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, (texture.clone(), shown)));
    texture
}

fn piece(paper: Paper, color: Color32, strength: f32) -> ColorImage {
    let tile = paper.tile().map(|tile| tile.level(0));
    let scale = tile.map_or(1.0, |(side, ..)| f64::from(side) / Paper::TILE_SIZE);
    let [width, height] = [SIZE.x, SIZE.y].map(|v| (f64::from(v) * scale) as usize);
    let pixels = (0..width * height).map(|i| {
        let (x, y) = (i % width, i / width);
        let below = if x * 5 < width * 3 { color } else { PAINT };
        let Some((side, _, pixels)) = tile else {
            return below;
        };
        let pixel = &pixels[(y * side as usize + x) * 4..];
        let unit = |v: u8| f32::from(v) / 255.0;
        let below = [below.r(), below.g(), below.b()].map(unit);
        let [r, g, b] = on_paper(below, [pixel[0], pixel[1], pixel[2]].map(unit), strength)
            .map(|v| (255.0 * v + 0.5) as u8);
        Color32::from_rgb(r, g, b)
    });
    ColorImage::new([width, height], pixels.collect())
}
