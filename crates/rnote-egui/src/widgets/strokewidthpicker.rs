//! Stroke width picker: a spinner plus three preset buttons previewing their width.
//! Editing the spinner while a preset is active also updates that preset.

use super::i18n::tr;
use eframe::egui::{self, Response, Sense, Ui, Vec2};
use std::ops::RangeInclusive;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StrokeWidthPicker {
    pub presets: [f64; 3],
    pub active_preset: Option<usize>,
    pub range: RangeInclusive<f64>,
    pub vertical: bool,
}

impl Default for StrokeWidthPicker {
    fn default() -> Self {
        Self {
            presets: [2.0, 8.0, 16.0],
            active_preset: None,
            range: 0.1..=500.0,
            vertical: false,
        }
    }
}

const PREVIEW_SIZE: f32 = 32.0;
const MAX_RADIUS: f64 = PREVIEW_SIZE as f64 * 0.5 - 2.0;

/// Radius (or half extents) shown for `width`, approaching `max` asymptotically so that large
/// widths remain distinguishable.
pub fn preview_extent(width: f64, max: f64) -> f64 {
    (max * width * 0.5) / (max * 0.5 + width * 0.5)
}

impl StrokeWidthPicker {
    pub fn with_presets(mut self, presets: [f64; 3]) -> Self {
        self.presets = presets;
        self
    }

    pub fn with_range(mut self, range: RangeInclusive<f64>) -> Self {
        self.range = range;
        self
    }

    pub fn show(&mut self, ui: &mut Ui, width: &mut f64) -> Response {
        let mut changed = false;
        let mut response = super::bar(ui, self.vertical, |ui| {
            if self
                .active_preset
                .is_none_or(|i| self.presets.get(i) != Some(width))
            {
                self.active_preset = self.presets.iter().position(|v| v == width);
            }
            ui.spacing_mut().interact_size.x = PREVIEW_SIZE;
            ui.spacing_mut().button_padding.x = 1.;
            let spin = ui
                .scope(|ui| {
                    // Three digits and a decimal need a more compact face in a 32 pt cell.
                    if *width >= 99.95 {
                        let style = ui.style_mut();
                        style.drag_value_text_style = egui::TextStyle::Small;
                        style
                            .text_styles
                            .insert(egui::TextStyle::Small, egui::FontId::proportional(11.));
                    }
                    ui.add_sized(
                        Vec2::splat(PREVIEW_SIZE),
                        egui::DragValue::new(width)
                            .range(self.range.clone())
                            .speed(0.1)
                            .fixed_decimals(1)
                            .custom_formatter(|n, _| {
                                if n.fract() == 0. {
                                    format!("{n:.0}")
                                } else {
                                    format!("{n:.1}")
                                }
                            }),
                    )
                })
                .inner
                .on_hover_text(tr("Stroke Width"));
            if spin.changed() {
                if let Some(i) = self.active_preset {
                    self.presets[i] = *width;
                }
                changed = true;
            }
            for i in 0..self.presets.len() {
                let preset = self.presets[i];
                let active = self.active_preset == Some(i);
                if self.preset_button(ui, preset, active).clicked() {
                    self.active_preset = Some(i);
                    *width = preset;
                    changed = true;
                }
            }
        })
        .response;
        if changed {
            response.mark_changed();
        }
        response
    }

    fn preset_button(&self, ui: &mut Ui, width: f64, active: bool) -> Response {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(PREVIEW_SIZE), Sense::click());
        let response = response.on_hover_text(format!("{width:.1}"));
        if ui.is_rect_visible(rect) {
            let visuals = ui.style().interact_selectable(&response, active);
            ui.painter()
                .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
            let color = ui.visuals().text_color();
            let radius = preview_extent(width, MAX_RADIUS) as f32;
            ui.painter().circle_filled(rect.center(), radius, color);
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_digit_widths_fit_the_vertical_toolbar() {
        let ctx = egui::Context::default();
        crate::theme::install(&ctx, crate::theme::ColorScheme::Dark);
        let mut picker = StrokeWidthPicker {
            vertical: true,
            ..Default::default()
        };
        for mut width in [40., 99.9, 130., 130.5, 499.9, 500.] {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                ui.set_width(PREVIEW_SIZE);
                let response = picker.show(ui, &mut width);
                assert!(
                    response.rect.width() <= PREVIEW_SIZE + 1.,
                    "{width}: {:?}",
                    response.rect
                );
            });
            output.textures_delta.clear();
        }
    }

    #[test]
    fn preview_extent_is_bounded_and_monotonic() {
        let mut last = 0.0;
        for w in [0.1, 1.0, 8.0, 16.0, 40.0, 80.0, 500.0] {
            let e = preview_extent(w, MAX_RADIUS);
            assert!(e > last && e < MAX_RADIUS);
            assert!(2.0 * e + 4.0 <= f64::from(PREVIEW_SIZE));
            last = e;
        }
        assert!((preview_extent(MAX_RADIUS, MAX_RADIUS) - MAX_RADIUS * 0.5).abs() < 1e-12);
    }
}
