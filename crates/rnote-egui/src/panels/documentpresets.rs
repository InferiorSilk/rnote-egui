//! Named document settings that can be applied to the open document.

use super::model::{self, *};
use crate::widgets::i18n::tr;
use crate::widgets::icons;
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};

const WIDTH: f32 = 280.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DocumentPreset {
    name: String,
    config: DocumentConfig,
}

impl DocumentPreset {
    /// The document with this preset. It keeps its page size, as pages may already be filled.
    fn applied_to(&self, document: &DocumentConfig) -> DocumentConfig {
        let preset = &self.config;
        let mut format = document.format;
        format.border_color = preset.format.border_color;
        format.show_borders = preset.format.show_borders;
        format.show_origin_indicator = preset.format.show_origin_indicator;
        DocumentConfig {
            format,
            ..preset.clone()
        }
    }

    fn is_applied_to(&self, document: &DocumentConfig) -> bool {
        model::snapshot(&self.applied_to(document)) == model::snapshot(document)
    }
}

/// The presets there are until the user changes them.
pub fn defaults() -> Vec<DocumentPreset> {
    [
        ("Dotted Canvas", Layout::Infinite, PatternStyle::Dots),
        (
            "Lined Notebook",
            Layout::ContinuousVertical,
            PatternStyle::Lines,
        ),
        ("PDF Pages", Layout::FixedSize, PatternStyle::None),
    ]
    .map(|(name, layout, pattern)| {
        let mut config = DocumentConfig {
            layout,
            ..Default::default()
        };
        config.background.pattern = pattern;
        DocumentPreset {
            name: tr(name),
            config,
        }
    })
    .into_iter()
    .chain([illustration()])
    .collect()
}

pub fn illustration() -> DocumentPreset {
    let mut config = DocumentConfig {
        layout: Layout::FixedSize,
        ..Default::default()
    };
    config.background.color = from_color32(egui::Color32::from_rgb(0xF7, 0xF1, 0xE3));
    config.background.pattern = PatternStyle::None;
    config.background.paper = Paper::ColdPress;
    DocumentPreset {
        name: tr("Illustration Paper"),
        config,
    }
}

/// Save the document settings under a name, over those that already have it.
fn save(presets: &mut Vec<DocumentPreset>, name: &str, document: &DocumentConfig) {
    let config = document.clone();
    match presets.iter_mut().find(|preset| preset.name == name) {
        Some(preset) => preset.config = config,
        None => presets.push(DocumentPreset {
            name: name.to_owned(),
            config,
        }),
    }
}

/// The dropdown of the presets, showing the one in use.
///
/// Returns the document with the preset that was picked.
pub fn menu(
    ui: &mut Ui,
    presets: &mut Vec<DocumentPreset>,
    document: &DocumentConfig,
) -> Option<DocumentConfig> {
    let applied = presets.iter().find(|preset| preset.is_applied_to(document));
    let label = applied.map_or_else(|| tr("Presets"), |preset| preset.name.clone());
    egui::ComboBox::from_id_salt("document-presets")
        .selected_text(label)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show_ui(ui, |ui| {
            ui.set_width(WIDTH);
            let picked = list(ui, presets, document);
            ui.separator();
            add_row(ui, presets, document);
            picked
        })
        .inner
        .flatten()
}

fn list(
    ui: &mut Ui,
    presets: &mut Vec<DocumentPreset>,
    document: &DocumentConfig,
) -> Option<DocumentConfig> {
    let (mut picked, mut removed) = (None, None);
    for (i, preset) in presets.iter_mut().enumerate() {
        let from_right = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(egui::vec2(WIDTH, icons::BUTTON_SIZE), from_right, |ui| {
            if icons::button(ui, "trash-symbolic", &tr("Remove Preset")).clicked() {
                removed = Some(i);
            }
            let update = tr("Replace with the current document settings");
            if icons::button(ui, "save-symbolic", &update).clicked() {
                preset.config = document.clone();
            }
            let size = ui.available_size();
            let name = egui::Button::selectable(preset.is_applied_to(document), &preset.name);
            if ui.add_sized(size, name.truncate()).clicked() {
                picked = Some(preset.applied_to(document));
            }
        });
    }
    if let Some(i) = removed {
        presets.remove(i);
    }
    picked
}

fn add_row(ui: &mut Ui, presets: &mut Vec<DocumentPreset>, document: &DocumentConfig) {
    let id = ui.id().with("new-preset-name");
    let mut name = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
    let from_right = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(WIDTH, icons::BUTTON_SIZE), from_right, |ui| {
        let add = icons::button(
            ui,
            "plus-symbolic",
            &tr("Add the current document settings"),
        );
        let field = ui.add(
            egui::TextEdit::singleline(&mut name)
                .hint_text(tr("New preset name"))
                .desired_width(ui.available_width()),
        );
        let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (add.clicked() || entered) && !name.trim().is_empty() {
            save(presets, name.trim(), document);
            name.clear();
        }
    });
    ui.data_mut(|d| d.insert_temp(id, name));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_can_be_added_replaced_and_applied() {
        let mut presets = defaults();
        let mut mine = DocumentConfig {
            layout: Layout::SemiInfinite,
            ..Default::default()
        };
        save(&mut presets, "Mine", &mine);
        mine.format.show_borders = false;
        mine.format.set_width(500.);
        save(&mut presets, "Mine", &mine);
        assert_eq!(presets.len(), defaults().len() + 1);

        let restored: Vec<DocumentPreset> =
            serde_json::from_value(model::snapshot(&presets)).unwrap();
        let page = DocumentConfig::default();
        let applied = restored.last().unwrap().applied_to(&page);
        assert_eq!(applied.layout, Layout::SemiInfinite);
        assert!(!applied.format.show_borders);
        assert_eq!(applied.format.width(), page.format.width());
    }
}
