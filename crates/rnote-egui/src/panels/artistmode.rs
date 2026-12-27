//! Which brushes are offered: a few for taking notes, or all of them for drawing.

use super::form;
use super::labels::brush_groups;
use super::model::{BrushConfig, BrushStyle};
use crate::widgets::choice::Choice;
use crate::widgets::i18n::tr;
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StartMode {
    #[default]
    Notes,
    Artist,
    LastUsed,
}

impl Choice for StartMode {
    const ALL: &'static [Self] = &[Self::Notes, Self::Artist, Self::LastUsed];

    fn label(&self) -> String {
        match self {
            Self::Notes => tr("Notes"),
            Self::Artist => tr("Artist"),
            Self::LastUsed => tr("Last Used"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArtistMode {
    active: bool,
    start: StartMode,
    /// The brushes offered while the artist mode is off, in the order of [BrushStyle::ALL].
    note_brushes: Vec<BrushStyle>,
    last_note_brush: BrushStyle,
    last_artist_brush: BrushStyle,
}

impl Default for ArtistMode {
    fn default() -> Self {
        Self {
            active: false,
            start: StartMode::default(),
            note_brushes: vec![BrushStyle::Solid, BrushStyle::Marker, BrushStyle::Textured],
            last_note_brush: BrushStyle::Solid,
            last_artist_brush: BrushStyle::Pencil,
        }
    }
}

impl ArtistMode {
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// The brushes to offer for notes. The current one is always among them, as it may have been
    /// chosen otherwise.
    pub fn note_brushes(&self, current: BrushStyle) -> impl Iterator<Item = BrushStyle> + Clone {
        BrushStyle::ALL
            .iter()
            .copied()
            .filter(move |brush| *brush == current || self.note_brushes.contains(brush))
    }

    /// Chooses the mode the application starts in.
    pub fn start(&mut self, config: &mut BrushConfig) {
        // Before there were modes, the last brush may have been any.
        if !self.active && !self.note_brushes.contains(&config.style.paint()) {
            self.last_artist_brush = config.style;
            config.style = self.note_brush();
        }
        match self.start {
            StartMode::Notes => self.set_active(false, config),
            StartMode::Artist => self.set_active(true, config),
            StartMode::LastUsed => {}
        }
    }

    /// Changes the mode and goes back to the brush last used in it, with its own options.
    pub fn set_active(&mut self, active: bool, config: &mut BrushConfig) {
        if active == self.active {
            return;
        }
        if self.active {
            self.last_artist_brush = config.style;
        } else if self.note_brushes.contains(&config.style.paint()) {
            self.last_note_brush = config.style;
        }
        self.active = active;
        config.fill = false;
        config.style = if active {
            self.last_artist_brush
        } else {
            self.note_brush()
        };
    }

    fn note_brush(&self) -> BrushStyle {
        Some(self.last_note_brush)
            .filter(|brush| self.note_brushes.contains(&brush.paint()))
            .or(self.note_brushes.first().copied())
            .unwrap_or_default()
    }

    /// Startup preferences take effect on launch, without interrupting the current tool.
    pub fn settings_group(&mut self, ui: &mut Ui, config: &mut BrushConfig) {
        form::group(ui, &tr("Brushes"), |ui| {
            form::combo_row(
                ui,
                &tr("Start In"),
                &tr("Switch at any time with the palette button at the top or Ctrl+Shift+B"),
                &mut self.start,
            );
            form::switch_row(
                ui,
                &tr("Separate Options for Each Brush"),
                &tr("Quick sizes, size circle and scribble to erase. Off: shared by all"),
                &mut config.separate_options,
            );
            ui.separator();
            let heading = format!("{} · {}", tr("Brushes for Notes"), self.note_brushes.len());
            egui::CollapsingHeader::new(heading)
                .id_salt("notes-brushes")
                .show(ui, |ui| {
                    for (title, brushes) in brush_groups() {
                        ui.strong(title);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::Vec2::splat(6.0);
                            for &brush in brushes {
                                let shown = self.note_brushes.contains(&brush);
                                let is_last = shown && self.note_brushes.len() == 1;
                                let button = egui::Button::new(brush.label()).selected(shown);
                                if ui
                                    .add_enabled(!is_last, button)
                                    .on_disabled_hover_text(tr("Keep at least one brush for notes"))
                                    .clicked()
                                {
                                    self.toggle_note_brush(brush, config);
                                }
                            }
                        });
                        ui.add_space(4.0);
                    }
                });
        });
    }

    fn toggle_note_brush(&mut self, brush: BrushStyle, config: &mut BrushConfig) {
        if self.note_brushes.contains(&brush) {
            if self.note_brushes.len() == 1 {
                return;
            }
            self.note_brushes.retain(|b| *b != brush);
            if !self.active && config.style.paint() == brush {
                config.style = self.note_brush();
            }
        } else {
            self.note_brushes.push(brush);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rnote_compose::Color;

    #[test]
    fn removing_an_active_brush_keeps_notes_usable_and_the_artist_choice_intact() {
        let mut mode = ArtistMode::default();
        let mut config = BrushConfig::default();
        mode.toggle_note_brush(BrushStyle::Watercolor, &mut config);
        config.select(BrushStyle::Water);
        mode.set_active(true, &mut config);
        config.select(BrushStyle::Charcoal);
        mode.set_active(false, &mut config);
        assert_eq!(config.style, BrushStyle::Water);
        mode.start(&mut config);
        assert_eq!(config.style, BrushStyle::Water);
        for brush in [
            BrushStyle::Watercolor,
            BrushStyle::Solid,
            BrushStyle::Marker,
            BrushStyle::Textured,
        ] {
            mode.toggle_note_brush(brush, &mut config);
        }
        assert_eq!(mode.note_brushes, [BrushStyle::Textured]);
        assert_eq!(config.style, BrushStyle::Textured);
        mode.set_active(true, &mut config);
        assert_eq!(config.style, BrushStyle::Charcoal);
    }

    #[test]
    fn every_mode_goes_back_to_its_own_brush() {
        let mut mode = ArtistMode::default();
        let mut config = BrushConfig::default();
        config.select(BrushStyle::Marker);
        config.marker_options.stroke_color = Some(Color::WHITE);
        let marker = config.style_for_current_options();

        mode.set_active(true, &mut config);
        config.select(BrushStyle::Chalk);
        config.fill = true;
        mode.set_active(false, &mut config);
        assert_eq!(config.style, BrushStyle::Marker);
        assert!(!config.fill);
        assert_eq!(
            serde_json::to_value(config.style_for_current_options()).unwrap(),
            serde_json::to_value(marker).unwrap()
        );
        mode.set_active(true, &mut config);
        assert_eq!(config.style, BrushStyle::Chalk);
    }

    #[test]
    fn older_settings_start_with_notes_and_keep_the_artist_brush() {
        let mut mode: ArtistMode = serde_json::from_str("{}").unwrap();
        let mut config = BrushConfig::default();
        config.select(BrushStyle::Watercolor);
        mode.start(&mut config);
        assert_eq!(config.style, BrushStyle::Solid);
        mode.set_active(true, &mut config);
        assert_eq!(config.style, BrushStyle::Watercolor);
    }

    #[test]
    fn the_start_mode_and_the_chosen_brushes_are_kept() {
        let mut mode = ArtistMode {
            active: true,
            ..ArtistMode::default()
        };
        let mut config = BrushConfig::default();
        mode.toggle_note_brush(BrushStyle::Pencil, &mut config);
        mode.toggle_note_brush(BrushStyle::Solid, &mut config);
        let json = serde_json::to_string(&mode).unwrap();
        for (start, active) in [
            (StartMode::Notes, false),
            (StartMode::Artist, true),
            (StartMode::LastUsed, true),
        ] {
            let mut restored: ArtistMode = serde_json::from_str(&json).unwrap();
            restored.start = start;
            restored.start(&mut BrushConfig::default());
            assert_eq!(restored.is_active(), active);
            let brushes: Vec<_> = restored.note_brushes(BrushStyle::Pencil).collect();
            assert_eq!(
                brushes,
                [BrushStyle::Pencil, BrushStyle::Marker, BrushStyle::Textured]
            );
        }
    }
}
