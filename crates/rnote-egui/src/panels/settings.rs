//! Settings panel: general application settings, page format, document, button shortcuts and pen modes.

use super::actions::Action;
use super::artistmode::ArtistMode;
use super::documentpresets::{self, DocumentPreset};
use super::form;
use super::model::*;
use super::penssidebar::gestures_group;
use crate::models::{ModelId, Status};
use crate::widgets::choice::{self, Choice};
use crate::widgets::i18n::{tr, trc};
use crate::widgets::iconpicker;
use crate::widgets::paperpicker;
use crate::widgets::unitentry;
use eframe::egui::{self, Ui};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cursor {
    CrosshairSmall,
    CrosshairMedium,
    CrosshairLarge,
    DotSmall,
    DotMedium,
    DotLarge,
    TeardropNwSmall,
    TeardropNwMedium,
    TeardropNwLarge,
    TeardropNeSmall,
    TeardropNeMedium,
    TeardropNeLarge,
    TeardropNSmall,
    TeardropNMedium,
    TeardropNLarge,
    BeamSmall,
    BeamMedium,
    BeamLarge,
}

impl Cursor {
    /// The icon name, which is also the identifier stored in the settings.
    pub fn name(&self) -> &'static str {
        self.icon().expect("every cursor has an icon")
    }
}

impl Choice for Cursor {
    const ALL: &'static [Self] = &[
        Self::CrosshairSmall,
        Self::CrosshairMedium,
        Self::CrosshairLarge,
        Self::DotSmall,
        Self::DotMedium,
        Self::DotLarge,
        Self::TeardropNwSmall,
        Self::TeardropNwMedium,
        Self::TeardropNwLarge,
        Self::TeardropNeSmall,
        Self::TeardropNeMedium,
        Self::TeardropNeLarge,
        Self::TeardropNSmall,
        Self::TeardropNMedium,
        Self::TeardropNLarge,
        Self::BeamSmall,
        Self::BeamMedium,
        Self::BeamLarge,
    ];

    fn label(&self) -> String {
        let label = match self {
            Self::CrosshairSmall => "Crosshair (Small)",
            Self::CrosshairMedium => "Crosshair (Medium)",
            Self::CrosshairLarge => "Crosshair (Large)",
            Self::DotSmall => "Dot (Small)",
            Self::DotMedium => "Dot (Medium)",
            Self::DotLarge => "Dot (Large)",
            Self::TeardropNwSmall => "Teardrop North-West (Small)",
            Self::TeardropNwMedium => "Teardrop North-West (Medium)",
            Self::TeardropNwLarge => "Teardrop North-West (Large)",
            Self::TeardropNeSmall => "Teardrop North-East (Small)",
            Self::TeardropNeMedium => "Teardrop North-East (Medium)",
            Self::TeardropNeLarge => "Teardrop North-East (Large)",
            Self::TeardropNSmall => "Teardrop North (Small)",
            Self::TeardropNMedium => "Teardrop North (Medium)",
            Self::TeardropNLarge => "Teardrop North (Large)",
            Self::BeamSmall => "Beam (Small)",
            Self::BeamMedium => "Beam (Medium)",
            Self::BeamLarge => "Beam (Large)",
        };
        trc("a cursor type", label)
    }

    fn icon(&self) -> Option<&'static str> {
        Some(match self {
            Self::CrosshairSmall => "cursor-crosshair-small",
            Self::CrosshairMedium => "cursor-crosshair-medium",
            Self::CrosshairLarge => "cursor-crosshair-large",
            Self::DotSmall => "cursor-dot-small",
            Self::DotMedium => "cursor-dot-medium",
            Self::DotLarge => "cursor-dot-large",
            Self::TeardropNwSmall => "cursor-teardrop-nw-small",
            Self::TeardropNwMedium => "cursor-teardrop-nw-medium",
            Self::TeardropNwLarge => "cursor-teardrop-nw-large",
            Self::TeardropNeSmall => "cursor-teardrop-ne-small",
            Self::TeardropNeMedium => "cursor-teardrop-ne-medium",
            Self::TeardropNeLarge => "cursor-teardrop-ne-large",
            Self::TeardropNSmall => "cursor-teardrop-n-small",
            Self::TeardropNMedium => "cursor-teardrop-n-medium",
            Self::TeardropNLarge => "cursor-teardrop-n-large",
            Self::BeamSmall => "cursor-beam-small",
            Self::BeamMedium => "cursor-beam-medium",
            Self::BeamLarge => "cursor-beam-large",
        })
    }
}

/// Application-level settings that are not part of the engine config.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub autosave: bool,
    pub autosave_interval_secs: u32,
    pub show_scrollbars: bool,
    pub inertial_scrolling: bool,
    pub regular_cursor: Cursor,
    pub show_drawing_cursor: bool,
    pub drawing_cursor: Cursor,
    pub invert_cursor_colors: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            autosave: true,
            autosave_interval_secs: 120,
            show_scrollbars: false,
            inertial_scrolling: true,
            regular_cursor: Cursor::DotMedium,
            show_drawing_cursor: true,
            drawing_cursor: Cursor::DotSmall,
            invert_cursor_colors: false,
        }
    }
}

/// Conversion of handwriting by an external recognizer program.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecognizerSettings {
    pub enabled: bool,
    /// Empty for the one built into Rnote, if there is one.
    pub program: PathBuf,
    /// The languages a text recognizer is to expect. Any if empty.
    pub languages: Vec<Language>,
    pub device: Device,
}

/// What a recognizer runs its model on. A machine may lack all but the CPU.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    /// The best the machine has.
    #[default]
    Auto,
    Cpu,
    Npu,
    Gpu,
}

impl Device {
    /// As recognizer programs name it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::Npu => "npu",
            Self::Gpu => "gpu",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        [Self::Cpu, Self::Npu, Self::Gpu]
            .into_iter()
            .find(|d| d.name() == name)
    }

    fn label(self) -> String {
        match self {
            Self::Auto => tr("Automatic"),
            Self::Cpu => tr("Processor"),
            Self::Npu => tr("Neural Processor (NPU)"),
            Self::Gpu => tr("Graphics Card"),
        }
    }
}

/// Serialized as the language code recognizers are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[serde(rename = "fr")]
    French,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "es")]
    Spanish,
    #[serde(rename = "nl")]
    Dutch,
}

impl Language {
    const ALL: [Self; 4] = [Self::French, Self::English, Self::Spanish, Self::Dutch];

    /// The name of the language in itself.
    fn label(self) -> &'static str {
        match self {
            Self::French => "Français",
            Self::English => "English",
            Self::Spanish => "Español",
            Self::Dutch => "Nederlands",
        }
    }
}

impl RecognizerSettings {
    pub fn available(&self, model: ModelId) -> bool {
        self.enabled && (self.program.is_file() || self.is_built_in(model))
    }

    fn is_built_in(&self, model: ModelId) -> bool {
        model.built_in() && self.program.as_os_str().is_empty()
    }
}

/// Page format edits are staged here and only written to the document on "Apply".
#[derive(Debug, Clone, Copy, Default)]
pub struct FormatEditor {
    pub format: Format,
    pub predefined: PredefinedFormat,
    pub width_unit: MeasureUnit,
    pub height_unit: MeasureUnit,
}

impl FormatEditor {
    pub fn revert(&mut self, format: Format) {
        self.format = format;
        // Documents store dimensions in pixels, sometimes rounded to a whole pixel.
        self.predefined = PredefinedFormat::ALL
            .iter()
            .copied()
            .find(|preset| {
                preset.size_mm(format.orientation()).is_some_and(|mm| {
                    let px = mm * (format.dpi() / 25.4);
                    (px - format.size()).abs().max_element() <= 0.51
                })
            })
            .unwrap_or(PredefinedFormat::Custom);
        if self.predefined != PredefinedFormat::Custom {
            self.width_unit = MeasureUnit::Mm;
            self.height_unit = MeasureUnit::Mm;
        }
    }

    fn apply_to(&self, format: &mut Format) {
        // Only dimensions are staged. Page guides are edited live.
        format.set_dpi(self.format.dpi());
        format.set_width(self.format.width());
        format.set_height(self.format.height());
    }

    fn set_predefined(&mut self, predefined: PredefinedFormat) {
        self.predefined = predefined;
        self.apply_predefined();
    }

    fn set_orientation(&mut self, orientation: Orientation) {
        if orientation != self.format.orientation() {
            let (width, height) = (self.format.width(), self.format.height());
            self.format.set_width(height);
            self.format.set_height(width);
            self.apply_predefined();
        }
    }

    fn apply_predefined(&mut self) {
        let dpi = self.format.dpi();
        if let Some(size_mm) = self.predefined.size_mm(self.format.orientation()) {
            self.width_unit = MeasureUnit::Mm;
            self.height_unit = MeasureUnit::Mm;
            let to_px = |mm| {
                MeasureUnit::convert_measurement(mm, MeasureUnit::Mm, dpi, MeasureUnit::Px, dpi)
            };
            self.format.set_width(to_px(size_mm.x));
            self.format.set_height(to_px(size_mm.y));
        }
    }

    fn set_dpi(&mut self, dpi: f64) {
        let old = self.format.dpi();
        self.format.set_dpi(dpi);
        let new = self.format.dpi();
        let width = unitentry::rescale_for_dpi(self.format.width(), self.width_unit, old, new);
        let height = unitentry::rescale_for_dpi(self.format.height(), self.height_unit, old, new);
        self.format.set_width(width);
        self.format.set_height(height);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
enum SettingsSection {
    #[default]
    App,
    Brushes,
    Page,
    Pen,
    Recognition,
}

impl SettingsSection {
    const ALL: [Self; 5] = [
        Self::App,
        Self::Brushes,
        Self::Page,
        Self::Pen,
        Self::Recognition,
    ];

    fn navigation(&mut self, ui: &mut Ui) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 7))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.;
                    let padding = (5. + (ui.available_width() - 280.) / 12.).clamp(4., 15.);
                    ui.spacing_mut().button_padding = egui::vec2(padding, 6.);
                    for section in Self::ALL {
                        let (label, hint) = match section {
                            Self::App => (tr("App"), tr("Autosave, canvas and cursors")),
                            Self::Brushes => (tr("Brushes"), tr("Notes, artist mode and colors")),
                            Self::Page => (tr("Page"), tr("Paper, patterns, layout and size")),
                            Self::Pen => (tr("Pen"), tr("Stylus, gestures and shortcuts")),
                            Self::Recognition => {
                                (tr("Text & Math"), tr("Handwriting and formula recognition"))
                            }
                        };
                        ui.selectable_value(self, section, label)
                            .on_hover_text(hint);
                    }
                });
            });
        ui.separator();
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SettingsPanel {
    section: SettingsSection,
    pub format_editor: FormatEditor,
    pub pattern_width_unit: MeasureUnit,
    pub pattern_height_unit: MeasureUnit,
}

/// What the settings panel edits.
pub struct SettingsTarget<'a> {
    pub app: &'a mut AppSettings,
    pub artist_mode: &'a mut ArtistMode,
    pub engine: &'a mut EngineConfig,
    pub document: &'a mut DocumentConfig,
    pub document_presets: &'a mut Vec<DocumentPreset>,
    pub palette: &'a mut Vec<egui::Color32>,
    pub formula: &'a mut RecognizerSettings,
    pub text: &'a mut RecognizerSettings,
    /// How many samples of the user's handwriting are saved.
    pub handwriting_samples: usize,
}

impl SettingsPanel {
    pub fn show(&mut self, ui: &mut Ui, target: SettingsTarget<'_>, actions: &mut Vec<Action>) {
        self.section.navigation(ui);
        egui::ScrollArea::vertical()
            .id_salt(("settings", self.section))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(12, 4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        match self.section {
                            SettingsSection::App => {
                                general_group(ui, target.app, &mut target.engine.optimize_epd)
                            }
                            SettingsSection::Brushes => {
                                target.artist_mode.settings_group(
                                    ui,
                                    &mut target.engine.pens_config.brush_config,
                                );
                                palette_group(ui, target.palette);
                            }
                            SettingsSection::Page => {
                                self.document_group(
                                    ui,
                                    target.document,
                                    target.document_presets,
                                    actions,
                                );
                                self.format_group(ui, target.document, actions);
                            }
                            SettingsSection::Pen => {
                                pen_modes_group(ui, &mut target.engine.pens_config);
                                gestures_group(ui, &mut target.engine.pens_config.brush_config);
                                shortcuts_group(ui, &mut target.engine.pens_config);
                            }
                            SettingsSection::Recognition => {
                                recognizer_group(
                                    ui,
                                    [
                                        &tr("Formula Recognition"),
                                        &tr("Handwriting to LaTeX"),
                                        &tr("Offer to convert selected handwriting to a formula"),
                                    ],
                                    target.formula,
                                    ModelId::Formula,
                                    None,
                                    actions,
                                );
                                recognizer_group(
                                    ui,
                                    [
                                        &tr("Text Recognition"),
                                        &tr("Handwriting to Text"),
                                        &tr("Offer to convert selected handwriting to typed text"),
                                    ],
                                    target.text,
                                    ModelId::Text,
                                    Some(target.handwriting_samples),
                                    actions,
                                );
                            }
                        }
                        ui.add_space(12.);
                    });
            });
    }

    fn format_group(
        &mut self,
        ui: &mut Ui,
        document: &mut DocumentConfig,
        actions: &mut Vec<Action>,
    ) {
        let editor = &mut self.format_editor;
        form::group_with_header(
            ui,
            &tr("Page Format"),
            |ui| {
                if crate::widgets::icons::button(ui, "restore-symbolic", &tr("Restore From Preset"))
                    .clicked()
                {
                    actions.push(Action::FormatRestorePreset);
                }
                if crate::widgets::icons::button(ui, "save-symbolic", &tr("Save as Preset"))
                    .clicked()
                {
                    actions.push(Action::FormatSavePreset);
                }
            },
            |ui| {
                let mut predefined = editor.predefined;
                if form::combo_row(ui, &tr("Format"), "", &mut predefined).changed() {
                    editor.set_predefined(predefined);
                }
                let mut orientation = editor.format.orientation();
                if form::row(ui, &tr("Orientation"), "", |ui| {
                    choice::segmented(ui, &mut orientation)
                })
                .changed()
                {
                    editor.set_orientation(orientation);
                }
                ui.add_enabled_ui(editor.predefined == PredefinedFormat::Custom, |ui| {
                    let dpi = editor.format.dpi();
                    let mut width = editor.format.width();
                    if form::row(ui, &tr("Width"), "", |ui| {
                        unitentry::unit_entry(
                            ui,
                            "format-width",
                            &mut width,
                            &mut editor.width_unit,
                            dpi,
                        )
                    })
                    .changed()
                    {
                        editor.format.set_width(width);
                    }
                    let mut height = editor.format.height();
                    if form::row(ui, &tr("Height"), "", |ui| {
                        unitentry::unit_entry(
                            ui,
                            "format-height",
                            &mut height,
                            &mut editor.height_unit,
                            dpi,
                        )
                    })
                    .changed()
                    {
                        editor.format.set_height(height);
                    }
                });
                let mut dpi = editor.format.dpi();
                if form::spin_row(
                    ui,
                    &tr("DPI"),
                    &tr("Dots per inch, default 96"),
                    &mut dpi,
                    Format::DPI_MIN..=Format::DPI_MAX,
                    1.0,
                    0,
                )
                .changed()
                {
                    editor.set_dpi(dpi);
                }
                ui.horizontal(|ui| {
                    if ui.button(tr("Revert")).clicked() {
                        editor.revert(document.format);
                    }
                    if ui.button(tr("Apply")).clicked() {
                        editor.apply_to(&mut document.format);
                    }
                });
            },
        );
    }

    fn document_group(
        &mut self,
        ui: &mut Ui,
        document: &mut DocumentConfig,
        presets: &mut Vec<DocumentPreset>,
        actions: &mut Vec<Action>,
    ) {
        let mut header_action = None;
        let current = document.clone();
        let mut picked = None;
        form::group_with_header(
            ui,
            &tr("Document"),
            |ui| {
                let restore = tr("Restore the settings of new documents");
                if crate::widgets::icons::button(ui, "restore-symbolic", &restore).clicked() {
                    header_action = Some(Action::DocRestorePreset);
                }
                let save = tr("Use these settings for new documents");
                if crate::widgets::icons::button(ui, "save-symbolic", &save).clicked() {
                    header_action = Some(Action::DocSavePreset);
                }
                picked = documentpresets::menu(ui, presets, &current);
            },
            |ui| {
                form::combo_row(ui, &tr("Document Layout"), "", &mut document.layout);
                let dpi = document.format.dpi();
                let background = &mut document.background;
                form::color_row(ui, &tr("Page Color"), "", &mut background.color);
                form::row(ui, &tr("Paper"), &background.paper.label(), |ui| {
                    paperpicker::show(
                        ui,
                        &mut background.paper,
                        to_color32(background.color),
                        background.paper_strength,
                    )
                });
                if background.paper != Paper::None {
                    let rail = (ui.available_width() - 70.).clamp(72., 208.);
                    form::row(ui, &tr("Paper Strength"), "", |ui| {
                        crate::theme::style_slider(ui);
                        ui.spacing_mut().slider_width = rail;
                        ui.add(
                            egui::Slider::new(&mut background.paper_strength, 0.0..=1.0)
                                .step_by(0.05)
                                .custom_formatter(|v, _| format!("{:.0} %", v * 100.0))
                                .custom_parser(|text| {
                                    let percent = text.trim_end_matches('%').trim();
                                    percent.parse::<f64>().ok().map(|v| v / 100.0)
                                }),
                        )
                    });
                }
                form::combo_row(ui, &tr("Pattern"), "", &mut background.pattern);
                if background.pattern != PatternStyle::None {
                    form::color_row(ui, &tr("Pattern Color"), "", &mut background.pattern_color);
                    let size = &mut background.pattern_size;
                    form::row(ui, &tr("Pattern Width"), "", |ui| {
                        unitentry::unit_entry(
                            ui,
                            "pattern-width",
                            &mut size.x,
                            &mut self.pattern_width_unit,
                            dpi,
                        )
                    });
                    form::row(ui, &tr("Pattern Height"), "", |ui| {
                        unitentry::unit_entry(
                            ui,
                            "pattern-height",
                            &mut size.y,
                            &mut self.pattern_height_unit,
                            dpi,
                        )
                    });
                }
                form::row(
                    ui,
                    &tr("Invert Color Brightness"),
                    &tr("Invert the brightness of the background and pattern colors"),
                    |ui| {
                        if ui.button(tr("Invert")).clicked() {
                            actions.push(Action::InvertBackgroundColors);
                        }
                    },
                );
            },
        );
        form::group(ui, &tr("Page Guides"), |ui| {
            let format = &mut document.format;
            form::switch_row(ui, &tr("Page Borders"), "", &mut format.show_borders);
            if format.show_borders {
                form::color_row(ui, &tr("Border Color"), "", &mut format.border_color);
            }
            form::switch_row(
                ui,
                &tr("Origin Indicator"),
                "",
                &mut format.show_origin_indicator,
            );
        });
        if let Some(picked) = picked {
            // A paper preset keeps the page size, including any pending format edits.
            *document = picked;
        }
        if let Some(action) = header_action {
            actions.push(action);
        }
    }
}

fn general_group(ui: &mut Ui, app: &mut AppSettings, optimize_epd: &mut bool) {
    form::group(ui, &tr("Saving"), |ui| {
        form::switch_row(
            ui,
            &tr("Autosave"),
            &tr("Save documents and drafts automatically"),
            &mut app.autosave,
        );
        ui.add_enabled_ui(app.autosave, |ui| {
            form::spin_row(
                ui,
                &tr("Interval (seconds)"),
                "",
                &mut app.autosave_interval_secs,
                5..=9999,
                1.0,
                0,
            );
        });
    });
    form::group(ui, &tr("Canvas"), |ui| {
        form::switch_row(ui, &tr("Show Scrollbars"), "", &mut app.show_scrollbars);
        form::switch_row(ui, &tr("Optimize for E-Paper Displays"), "", optimize_epd);
        form::switch_row(
            ui,
            &tr("Inertial Touch Scrolling"),
            &tr("Keep scrolling after lifting your finger"),
            &mut app.inertial_scrolling,
        );
    });
    form::group(ui, &tr("Cursors"), |ui| {
        cursor_row(ui, &tr("Regular Cursor"), "", &mut app.regular_cursor);
        form::switch_row(
            ui,
            &tr("Show Drawing Cursor"),
            "",
            &mut app.show_drawing_cursor,
        );
        ui.add_enabled_ui(app.show_drawing_cursor, |ui| {
            cursor_row(ui, &tr("Drawing Cursor"), "", &mut app.drawing_cursor);
        });
        form::switch_row(
            ui,
            &tr("Invert Cursor Colors"),
            &tr("Invert regular and drawing cursor colors for contrast"),
            &mut app.invert_cursor_colors,
        );
    });
}

/// `names` are the title of the group, then the label and the description of its switch.
/// `handwriting_samples` is given for a text recognizer, which can learn from them.
fn recognizer_group(
    ui: &mut Ui,
    names: [&str; 3],
    recognizer: &mut RecognizerSettings,
    model: ModelId,
    handwriting_samples: Option<usize>,
    actions: &mut Vec<Action>,
) {
    let [title, label, description] = names;
    form::group(ui, title, |ui| {
        if form::switch_row(ui, label, description, &mut recognizer.enabled).changed()
            && recognizer.enabled
            && !model.installed()
        {
            actions.push(Action::DownloadModel(model));
        }
        if model_row(ui, model, actions) && model.built_in() {
            recognizer.enabled = true;
            recognizer.program = PathBuf::new();
        }
        ui.add_enabled_ui(recognizer.enabled, |ui| {
            ui.label(tr("Recognizer Program"));
            let mut path = recognizer.program.display().to_string();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut path)
                        .hint_text(if model.built_in() {
                            tr("Built Into Rnote")
                        } else {
                            String::new()
                        })
                        .desired_width(f32::INFINITY),
                )
                .changed()
            {
                recognizer.program = path.into();
            }
            if ui.button(tr("Choose…")).clicked()
                && let Some(program) = rfd::FileDialog::new().pick_file()
            {
                recognizer.program = program;
            }
            if recognizer.enabled && !recognizer.available(model) {
                ui.label(
                    egui::RichText::new(tr("No program found at this path"))
                        .weak()
                        .small(),
                );
                ui.label(
                    egui::RichText::new(tr("A compatible recognizer program is required"))
                        .weak()
                        .small(),
                );
            }
            if !recognizer.is_built_in(model) {
                device_row(ui, recognizer);
            }
            if let Some(samples) = handwriting_samples {
                languages_row(ui, &mut recognizer.languages);
                handwriting_rows(ui, samples, actions);
            }
        });
    });
}

/// Teaching the recognizer the handwriting of the user, whose samples can be moved between machines.
fn handwriting_rows(ui: &mut Ui, samples: usize, actions: &mut Vec<Action>) {
    form::row(
        ui,
        &tr("Your Handwriting"),
        &tr("Write the words asked for, so that recognition fits your hand"),
        |ui| {
            if ui.button(tr("Teach…")).clicked() {
                actions.push(Action::TeachHandwriting);
            }
        },
    );
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{samples} {}", tr("samples saved")));
        if ui.button(tr("Export…")).clicked() {
            actions.push(Action::ExportHandwriting);
        }
        if ui.button(tr("Import…")).clicked() {
            actions.push(Action::ImportHandwriting);
        }
        if ui
            .add_enabled(samples > 0, egui::Button::new(tr("Delete…")))
            .clicked()
        {
            actions.push(Action::ClearHandwriting);
        }
    });
}

/// A drop-down in which several languages can be ticked.
fn languages_row(ui: &mut Ui, selected: &mut Vec<Language>) {
    let title = tr("Recognition Languages");
    let hint = tr("Please select the languages for text recognition, none for automatic");
    form::row(ui, &title, &hint, |ui| {
        let summary = if selected.is_empty() {
            tr("Automatic")
        } else {
            format!("{} {}", selected.len(), tr("selected"))
        };
        egui::ComboBox::from_id_salt("recognizer-languages")
            .selected_text(summary)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                for language in Language::ALL {
                    let mut ticked = selected.contains(&language);
                    if ui.checkbox(&mut ticked, language.label()).changed() {
                        if ticked {
                            selected.push(language);
                        } else {
                            selected.retain(|&other| other != language);
                        }
                    }
                }
            });
    });
    if !selected.is_empty() {
        let labels: Vec<&str> = selected.iter().map(|language| language.label()).collect();
        ui.label(labels.join(", "));
    }
}

fn palette_group(ui: &mut Ui, palette: &mut Vec<egui::Color32>) {
    let drag_id = ui.scope_id().with("palette-drag-source");
    let mut dragged = ui.data(|d| d.get_temp::<usize>(drag_id));
    let mut drop_target: Option<usize> = None;
    let mut remove_idx: Option<usize> = None;
    let can_remove = palette.len() > 1;

    form::group(ui, &tr("Color Palette"), |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, color) in palette.iter_mut().enumerate() {
                let (resp, remove) =
                    crate::widgets::colorpicker::palette_swatch(ui, color, can_remove);
                if remove {
                    remove_idx = Some(i);
                }
                if resp.drag_started() {
                    dragged = Some(i);
                    ui.data_mut(|d| d.insert_temp(drag_id, i));
                }
                if let Some(from) = dragged
                    && from != i
                    && let Some(pos) = ui.input(|inp| inp.pointer.interact_pos())
                    && resp.rect.contains(pos)
                {
                    drop_target = Some(i);
                    let edge_x = if from < i {
                        resp.rect.right() + 2.0
                    } else {
                        resp.rect.left() - 2.0
                    };
                    ui.painter().line_segment(
                        [
                            egui::pos2(edge_x, resp.rect.top()),
                            egui::pos2(edge_x, resp.rect.bottom()),
                        ],
                        egui::Stroke::new(2.0, ui.visuals().selection.bg_fill),
                    );
                }
            }
            let add_btn = ui
                .add_sized(egui::vec2(26.0, 26.0), egui::Button::new("+"))
                .on_hover_text(tr("Add Color"));
            if add_btn.clicked() {
                palette.push(egui::Color32::from_rgb(128, 128, 128));
            }
        });
        ui.label(
            egui::RichText::new(tr(
                "Click to edit · Drag to reorder · Right-click to remove",
            ))
            .small()
            .weak(),
        );

        if let Some(from) = dragged {
            if let Some(pos) = ui.input(|inp| inp.pointer.interact_pos())
                && let Some(&color) = palette.get(from)
            {
                let preview = egui::Rect::from_center_size(pos, egui::vec2(22.0, 22.0));
                let painter = ui
                    .ctx()
                    .layer_painter(egui::LayerId::new(egui::Order::Tooltip, drag_id));
                egui::color_picker::show_color_at(&painter, color, preview);
                painter.rect_stroke(
                    preview,
                    2.0,
                    egui::Stroke::new(1.5, ui.visuals().selection.bg_fill),
                    egui::StrokeKind::Outside,
                );
            }
            if !ui.input(|inp| inp.pointer.primary_down()) {
                if let Some(to) = drop_target
                    && from < palette.len()
                    && to < palette.len()
                {
                    let color = palette.remove(from);
                    palette.insert(to, color);
                }
                ui.data_mut(|d| d.remove_temp::<usize>(drag_id));
            }
        }
        if let Some(idx) = remove_idx
            && palette.len() > 1
        {
            palette.remove(idx);
        }

        form::row(ui, &tr("Default Colors"), "", |ui| {
            if ui.button(tr("Reset")).clicked() {
                *palette = crate::widgets::colorpicker::ColorPicker::DEFAULT_SETTERS.to_vec();
            }
        });
    });
}

fn cursor_row(ui: &mut Ui, title: &str, subtitle: &str, cursor: &mut Cursor) {
    form::row(ui, title, subtitle, |ui| {
        iconpicker::icon_menu_button(ui, cursor, title, |ui, cursor| {
            iconpicker::icon_picker(ui, cursor, Cursor::ALL, true)
        })
    });
}

fn shortcuts_group(ui: &mut Ui, pens: &mut PensConfig) {
    const STYLE_W: f32 = 112.0;
    const MODE_W: f32 = 108.0;
    const CONTROLS_W: f32 = STYLE_W + MODE_W + 16.0;
    const WIDE_THRESHOLD: f32 = 460.0;

    form::group(ui, &tr("Button Shortcuts"), |ui| {
        let wide = ui.available_width() >= WIDE_THRESHOLD;
        for key in ShortcutKey::ALL {
            let Some(ShortcutAction::ChangePenStyle { style, mode }) = pens.shortcuts.get_mut(key)
            else {
                continue;
            };
            if wide {
                let label_w = (ui.available_width() - CONTROLS_W - 28.0).max(80.0);
                ui.horizontal(|ui| {
                    if let Some(icon) = key.icon() {
                        ui.add(crate::widgets::icons::icon(
                            ui,
                            icon,
                            crate::widgets::icons::SIZE_LARGE,
                        ));
                    }
                    ui.add_sized(
                        [label_w, crate::widgets::icons::SIZE_LARGE],
                        egui::Label::new(key.label()).truncate(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        choice::combo_width(ui, ("shortcut-mode", *key), mode, MODE_W);
                        choice::combo_width(ui, ("shortcut-style", *key), style, STYLE_W);
                    });
                });
            } else {
                ui.horizontal(|ui| {
                    if let Some(icon) = key.icon() {
                        ui.add(crate::widgets::icons::icon(
                            ui,
                            icon,
                            crate::widgets::icons::SIZE_LARGE,
                        ));
                    }
                    ui.add(egui::Label::new(key.label()).wrap());
                });
                ui.columns(2, |cols| {
                    let w = (cols[0].available_width() - 4.0).max(80.0);
                    choice::combo_width(&mut cols[0], ("shortcut-style", *key), style, w);
                    choice::combo_width(&mut cols[1], ("shortcut-mode", *key), mode, w);
                });
            }
        }
    });
}

fn pen_modes_group(ui: &mut Ui, pens: &mut PensConfig) {
    form::group(ui, &tr("Stylus Modes"), |ui| {
        form::row(ui, &tr("Pen Tip"), "", |ui| {
            choice::combo(ui, "pen-mode-pen", &mut pens.pen_mode_pen_style)
        });
        form::row(ui, &tr("Eraser Tip"), "", |ui| {
            choice::combo(ui, "pen-mode-eraser", &mut pens.pen_mode_eraser_style)
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor() -> FormatEditor {
        FormatEditor::default()
    }

    #[test]
    fn predefined_format_sets_size_in_mm() {
        let mut e = editor();
        e.set_predefined(PredefinedFormat::A4);
        assert!((e.format.width() - 210.0 / 25.4 * 96.0).abs() < 1e-9);
        assert!((e.format.height() - 297.0 / 25.4 * 96.0).abs() < 1e-9);
        assert_eq!(e.width_unit, MeasureUnit::Mm);
    }

    #[test]
    fn orientation_swaps_dimensions() {
        let mut e = editor();
        e.set_predefined(PredefinedFormat::A4);
        e.set_orientation(Orientation::Landscape);
        assert_eq!(e.format.orientation(), Orientation::Landscape);
        assert!(e.format.width() > e.format.height());
        assert!((e.format.height() - 210.0 / 25.4 * 96.0).abs() < 1e-9);
    }

    #[test]
    fn dpi_change_keeps_displayed_mm() {
        let mut e = editor();
        e.set_predefined(PredefinedFormat::A5);
        e.set_dpi(192.0);
        assert!((e.format.width() - 148.0 / 25.4 * 192.0).abs() < 1e-9);
    }

    #[test]
    fn switching_documents_and_reverting_restore_the_actual_page_size() {
        let mut editor = editor();
        editor.set_predefined(PredefinedFormat::A4);
        editor.set_orientation(Orientation::Landscape);
        editor.set_dpi(192.);
        let a4 = editor.format;
        editor.set_predefined(PredefinedFormat::A5);
        editor.revert(a4);
        assert_eq!(editor.predefined, PredefinedFormat::A4);
        let mut custom = a4;
        custom.set_width(850.);
        editor.revert(custom);
        assert_eq!(editor.predefined, PredefinedFormat::Custom);
        editor.revert(Format::default());
        assert_eq!(editor.predefined, PredefinedFormat::A3);
    }

    #[test]
    fn applying_page_dimensions_keeps_the_live_guide_settings() {
        let mut editor = editor();
        editor.set_predefined(PredefinedFormat::A5);
        let mut format = Format::default();
        format.show_borders = false;
        format.show_origin_indicator = false;
        format.border_color = Color::BLACK;
        editor.apply_to(&mut format);
        assert_eq!(format.size(), editor.format.size());
        assert!(!format.show_borders && !format.show_origin_indicator);
        assert_eq!(format.border_color, Color::BLACK);
    }

    #[test]
    fn every_settings_section_fits_the_sidebar_with_paper_enabled() {
        for width in [300., 340., 510.] {
            let ctx = egui::Context::default();
            crate::widgets::icons::install(&ctx);
            crate::theme::install(&ctx, crate::theme::ColorScheme::Light);
            let mut document = DocumentConfig::default();
            document.background.paper = Paper::ColdPress;
            document.background.paper_strength = 1.;
            let mut panel = SettingsPanel::default();
            panel.format_editor.revert(document.format);
            let mut engine = EngineConfig::default();
            let mut mode = ArtistMode::default();
            let mut colors = crate::widgets::colorpicker::ColorPicker::DEFAULT_SETTERS.to_vec();
            for section in SettingsSection::ALL {
                panel.section = section;
                let mut used = 0.;
                for _ in 0..4 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 500.),
                        )),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        panel.show(
                            ui,
                            SettingsTarget {
                                app: &mut AppSettings::default(),
                                artist_mode: &mut mode,
                                engine: &mut engine,
                                document: &mut document,
                                document_presets: &mut vec![],
                                palette: &mut colors,
                                formula: &mut RecognizerSettings::default(),
                                text: &mut RecognizerSettings::default(),
                                handwriting_samples: 0,
                            },
                            &mut vec![],
                        );
                        used = ui.min_rect().width();
                    });
                    output.textures_delta.clear();
                }
                assert!(used <= width + 1., "{section:?} needs {used} at {width}");
            }
        }
    }

    #[test]
    fn cursor_icons_exist() {
        for cursor in Cursor::ALL {
            assert!(crate::widgets::icons::exists(cursor.name()));
        }
    }
}

/// Offers to download the model a recognizer program loads, and credits its authors.
/// Returns whether the download was asked for.
fn model_row(ui: &mut Ui, model: ModelId, actions: &mut Vec<Action>) -> bool {
    let status = model.status();
    let download = {
        let (label, enabled) = match status {
            Status::Installed => (tr("Model Installed, Download Again"), true),
            Status::Downloading => (tr("Downloading…"), false),
            Status::Idle | Status::Failed(_) => (tr("Download Model"), true),
        };
        ui.add_enabled(enabled, egui::Button::new(label)).clicked()
    };
    if download {
        actions.push(Action::DownloadModel(model));
    }
    if let Status::Failed(error) = status {
        ui.label(egui::RichText::new(error).weak());
    }
    ui.label(egui::RichText::new(model.credit()).weak().small());
    download
}

/// Offers the devices the recognizer program says the machine has, which are only known once it answered.
fn device_row(ui: &mut Ui, recognizer: &mut RecognizerSettings) {
    let Some(devices) = crate::recognition::devices(&recognizer.program, ui.ctx())
        .filter(|devices| devices.len() > 2)
    else {
        return;
    };
    if !devices.contains(&recognizer.device) {
        recognizer.device = Device::Auto;
    }
    ui.horizontal(|ui| {
        ui.label(tr("Run On"));
        egui::ComboBox::from_id_salt(("recognizer-device", &recognizer.program))
            .selected_text(recognizer.device.label())
            .show_ui(ui, |ui| {
                for device in devices {
                    ui.selectable_value(&mut recognizer.device, device, device.label());
                }
            });
    });
}
