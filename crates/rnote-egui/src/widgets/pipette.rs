//! Picks a color from the canvas.

use eframe::egui::{
    self, Color32, ColorImage, Context, CursorIcon, Pos2, Rect, Sense, Stroke, vec2,
};
use std::sync::{Arc, OnceLock};

const LOUPE_RADIUS: f32 = 22.0;

/// Lies over the canvas until a color is picked.
#[derive(Debug, Default)]
pub struct Pipette {
    /// What was on screen before the loupe was shown, once it is there.
    picture: Option<Arc<OnceLock<Arc<ColorImage>>>>,
}

pub enum Picked {
    Nothing,
    Color(Color32),
}

impl Pipette {
    /// The color of the ink at a position comes first, as the picture has it with its texture.
    pub fn show(
        &mut self,
        ctx: &Context,
        canvas: Rect,
        ink: impl FnOnce(Pos2) -> Option<Color32>,
    ) -> Option<Picked> {
        let response = egui::Area::new(egui::Id::unique("pipette"))
            .order(egui::Order::Foreground)
            .fixed_pos(canvas.min)
            .show(ctx, |ui| {
                ui.allocate_response(canvas.size(), Sense::click())
            })
            .inner;
        if response.secondary_clicked()
            || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            return Some(Picked::Nothing);
        }
        let picture = self.picture.get_or_insert_with(|| {
            let picture = Arc::new(OnceLock::new());
            let (taken, repaint) = (picture.clone(), ctx.clone());
            ctx.request_screenshot(move |image| {
                let _ = taken.set(image);
                repaint.request_repaint();
            });
            picture
        });
        let picture = picture.get()?;
        let pos = response.interact_pointer_pos().or(response.hover_pos())?;
        let color = ink(pos).unwrap_or_else(|| color_around(picture, pos, ctx.pixels_per_point()));
        ctx.set_cursor_icon(CursorIcon::Crosshair);
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("pipette-loupe"),
        ));
        let mut offset = vec2(LOUPE_RADIUS, -LOUPE_RADIUS) * 1.6;
        if pos.y + offset.y - LOUPE_RADIUS < canvas.top() {
            offset.y = -offset.y;
        }
        if pos.x + offset.x + LOUPE_RADIUS > canvas.right() {
            offset.x = -offset.x;
        }
        let center = pos + offset;
        painter.circle(
            center,
            LOUPE_RADIUS,
            color,
            Stroke::new(3.0, Color32::WHITE),
        );
        painter.circle_stroke(center, LOUPE_RADIUS + 2.0, Stroke::new(1.0, Color32::BLACK));
        response.clicked().then_some(Picked::Color(color))
    }
}

/// The mean of a few pixels, as paper and paint are grainy.
fn color_around(picture: &ColorImage, pos: Pos2, pixels_per_point: f32) -> Color32 {
    const REACH: usize = 1;
    let (width, height) = (picture.width(), picture.height());
    let around = |v: f32, size: usize| {
        let center = ((v * pixels_per_point).max(0.0) as usize).min(size - 1);
        center.saturating_sub(REACH)..(center + REACH + 1).min(size)
    };
    let mut sum = [0; 3];
    let mut n = 0;
    for y in around(pos.y, height) {
        for x in around(pos.x, width) {
            let [r, g, b, _] = picture[(x, y)].to_array();
            for (sum, channel) in sum.iter_mut().zip([r, g, b]) {
                *sum += u32::from(channel);
            }
            n += 1;
        }
    }
    let [r, g, b] = sum.map(|sum| ((sum + n / 2) / n) as u8);
    Color32::from_rgb(r, g, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_the_mean_of_the_pixels_around_a_position() {
        let mut picture = ColorImage::filled([4, 4], Color32::BLACK);
        picture[(1, 1)] = Color32::from_rgb(90, 180, 9);
        assert_eq!(
            color_around(&picture, Pos2::new(0.6, 0.6), 2.0),
            Color32::from_rgb(10, 20, 1)
        );
        assert_eq!(
            color_around(&picture, Pos2::new(99.0, 99.0), 2.0),
            Color32::BLACK
        );
        assert_eq!(
            color_around(&picture, Pos2::new(-5.0, -5.0), 1.0),
            Color32::from_rgb(23, 45, 2)
        );
    }
}
