//! The drawing layers: a button in the header bar which opens their list.

use crate::theme;
use crate::widgets::i18n::tr;
use crate::widgets::icons;
use eframe::egui::{self, Align, Key, Layout, RichText, Ui, vec2};
use rnote_engine::Engine;
use rnote_engine::engine::LayerAction;
use rnote_engine::store::{DrawingLayer, LayerId, Layers};

const WIDTH: f32 = 260.0;
const ROW_HEIGHT: f32 = 34.0;

#[derive(Debug, Default)]
pub struct LayersPanel {
    renaming: Option<Renaming>,
}

#[derive(Debug)]
struct Renaming {
    id: LayerId,
    name: String,
    /// Until the text field was shown once.
    is_new: bool,
}

impl LayersPanel {
    /// The button and, while it is open, the list.
    pub fn show(&mut self, ui: &mut Ui, engine: &Engine) -> Vec<LayerAction> {
        let mut actions = Vec::new();
        let layers = engine.layers();
        let active = engine.active_layer();
        let index = layers.index(active.id).unwrap_or(0);

        let tooltip = format!("{} · {}", tr("Layers"), display_name(active, index));
        let button = icons::button(ui, "layers-symbolic", &tooltip);
        if layers.len() > 1 || !active.is_open() {
            paint_badge(ui, button.rect, index + 1, active.is_open());
        }
        let popup = egui::Popup::menu(&button)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(WIDTH);
                self.list(ui, engine, &mut actions);
                ui.separator();
                footer(ui, engine, &mut actions);
            });
        if popup.is_none() {
            self.renaming = None;
        }
        actions
    }

    fn list(&mut self, ui: &mut Ui, engine: &Engine, actions: &mut Vec<LayerAction>) {
        egui::ScrollArea::vertical()
            .max_height(
                (ui.ctx().content_rect().height() - 150.0).clamp(ROW_HEIGHT, ROW_HEIGHT * 8.5),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (index, layer) in engine.layers().iter().enumerate().rev() {
                    ui.push_id(layer.id, |ui| self.row(ui, engine, index, layer, actions));
                }
            });
    }

    fn row(
        &mut self,
        ui: &mut Ui,
        engine: &Engine,
        index: usize,
        layer: &DrawingLayer,
        actions: &mut Vec<LayerAction>,
    ) {
        let is_active = layer.id == engine.active_layer().id;
        let fill = if is_active {
            theme::palette(ui).accent.gamma_multiply(0.25)
        } else {
            egui::Color32::TRANSPARENT
        };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(6)
            .show(ui, |ui| {
                let size = vec2(ui.available_width(), ROW_HEIGHT);
                ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    self.row_contents(ui, engine, index, layer, actions);
                });
            });
    }

    /// From the right to the left, so that the name gets the space that is left.
    fn row_contents(
        &mut self,
        ui: &mut Ui,
        engine: &Engine,
        index: usize,
        layer: &DrawingLayer,
        actions: &mut Vec<LayerAction>,
    ) {
        let (icon, tooltip) = if layer.locked {
            ("lock-close-symbolic", tr("Unlock Layer"))
        } else {
            ("lock-open-symbolic", tr("Lock Layer"))
        };
        if icons::button(ui, icon, &tooltip).clicked() {
            actions.push(LayerAction::SetLocked(layer.id, !layer.locked));
        }
        let take_selection = LayerAction::MoveSelectionTo(layer.id);
        if engine.can_apply_layer_action(&take_selection)
            && icons::button(ui, "layer-move-symbolic", &tr("Move Selection Here")).clicked()
        {
            actions.push(take_selection);
        }
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let (icon, tooltip) = if layer.visible {
                ("layer-visible-symbolic", tr("Hide Layer"))
            } else {
                ("layer-hidden-symbolic", tr("Show Layer"))
            };
            if icons::button(ui, icon, &tooltip).clicked() {
                actions.push(LayerAction::SetVisible(layer.id, !layer.visible));
            }
            self.name(ui, index, layer, actions);
        });
    }

    fn name(
        &mut self,
        ui: &mut Ui,
        index: usize,
        layer: &DrawingLayer,
        actions: &mut Vec<LayerAction>,
    ) {
        if let Some(renaming) = self.renaming.as_mut().filter(|r| r.id == layer.id) {
            let edit = egui::TextEdit::singleline(&mut renaming.name)
                .char_limit(Layers::NAME_CHARS_MAX)
                .desired_width(ui.available_width() - 8.0);
            let response = ui.add(edit);
            if std::mem::take(&mut renaming.is_new) {
                response.request_focus();
            } else if !response.has_focus() {
                if !ui.input(|i| i.key_pressed(Key::Escape)) && !renaming.name.trim().is_empty() {
                    actions.push(LayerAction::Rename(layer.id, renaming.name.clone()));
                }
                self.renaming = None;
            }
            return;
        }
        let name = display_name(layer, index);
        let mut text = RichText::new(&name);
        if !layer.visible {
            text = text.weak();
        }
        let button = egui::Button::new((text, egui::Atom::grow()))
            .truncate()
            .frame(false)
            .min_size(vec2(ui.available_width(), ROW_HEIGHT));
        let response = ui
            .add(button)
            .on_hover_text(format!("{name}\n{}", tr("Double-click to rename")));
        if response.double_clicked() {
            self.renaming = Some(Renaming {
                id: layer.id,
                name,
                is_new: true,
            });
        } else if response.clicked() {
            actions.push(LayerAction::Select(layer.id));
        }
    }
}

/// The operations on the active layer.
fn footer(ui: &mut Ui, engine: &Engine, actions: &mut Vec<LayerAction>) {
    let layers = engine.layers();
    let active = engine.active_layer();
    let index = layers.index(active.id).unwrap_or(0);
    let copy_name = format!("{} {}", display_name(active, index), tr("Copy"));
    let mut item = |ui: &mut Ui, icon: &str, tooltip: &str, action: LayerAction| {
        let enabled = engine.can_apply_layer_action(&action);
        let button = ui.add_enabled_ui(enabled, |ui| icons::button(ui, icon, &tr(tooltip)));
        if button.inner.clicked() {
            actions.push(action);
        }
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let name = new_name(layers);
        item(ui, "plus-symbolic", "Add Layer", LayerAction::Add { name });
        let duplicate = LayerAction::Duplicate {
            id: active.id,
            name: copy_name,
        };
        item(
            ui,
            "selection-duplicate-symbolic",
            "Duplicate Layer",
            duplicate,
        );
        let merge = LayerAction::MergeDown(active.id);
        item(ui, "layer-merge-symbolic", "Merge with Layer Below", merge);
        let up = LayerAction::Move(active.id, index + 1);
        item(ui, "dir-up-symbolic", "Move Layer Up", up);
        // Out of range at the bottom, like above it at the top
        let down = LayerAction::Move(active.id, index.wrapping_sub(1));
        item(ui, "dir-down-symbolic", "Move Layer Down", down);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let remove = LayerAction::Remove(active.id);
            item(ui, "trash-symbolic", "Delete Layer", remove);
        });
    });
}

fn paint_badge(ui: &Ui, button: egui::Rect, number: usize, is_open: bool) {
    let p = theme::palette(ui);
    let center = button.right_bottom() - vec2(9.0, 9.0);
    let fill = if is_open { p.accent_bg } else { p.destructive };
    ui.painter().circle_filled(center, 7.0, fill);
    ui.painter().text(
        center,
        egui::Align2::CENTER_CENTER,
        number,
        egui::FontId::proportional(10.0),
        p.accent_fg,
    );
}

fn display_name(layer: &DrawingLayer, index: usize) -> String {
    if layer.name.is_empty() {
        // The first layer of a document keeps its number when it is moved.
        numbered(if layer.id.is_base() { 1 } else { index + 1 })
    } else {
        layer.name.clone()
    }
}

fn numbered(number: usize) -> String {
    format!("{} {number}", tr("Layer"))
}

fn new_name(layers: &Layers) -> String {
    let names: Vec<_> = layers
        .iter()
        .enumerate()
        .map(|(index, layer)| display_name(layer, index))
        .collect();
    (layers.len() + 1..)
        .map(numbered)
        .find(|name| !names.contains(name))
        .unwrap_or_default()
}

/// Why nothing can be drawn at the moment.
pub fn closed_message(engine: &Engine) -> String {
    if engine.active_layer().visible {
        tr("The active layer is locked. Unlock it or select another one in the layers menu.")
    } else {
        tr("The active layer is hidden. Show it or select another one in the layers menu.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_layers_get_unused_names() {
        let mut engine = Engine::default();
        for expected in ["Layer 2", "Layer 3"] {
            let name = new_name(engine.layers());
            assert_eq!(name, expected);
            let _ = engine.apply_layer_action(LayerAction::Add { name });
        }
        let _ = engine.apply_layer_action(LayerAction::Remove(engine.layers()[1].id));
        assert_eq!(new_name(engine.layers()), "Layer 4");
    }

    #[test]
    fn moving_the_first_layer_keeps_its_name() {
        let mut engine = Engine::default();
        let name = new_name(engine.layers());
        let _ = engine.apply_layer_action(LayerAction::Add { name });
        let _ = engine.apply_layer_action(LayerAction::Move(LayerId::BASE, 1));
        let layers = engine.layers().iter().enumerate();
        let names: Vec<_> = layers.map(|(i, layer)| display_name(layer, i)).collect();
        assert_eq!(names, ["Layer 2", "Layer 1"]);
    }

    /// A frame with the panel. Returns its texts with their rectangles.
    fn frame(
        ctx: &egui::Context,
        panel: &mut LayersPanel,
        engine: &mut Engine,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(700.0, 500.0));
        let input = egui::RawInput {
            screen_rect: Some(screen),
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                actions = panel.show(ui, engine);
            });
        });
        output.textures_delta.clear();
        for action in actions {
            let _ = engine.apply_layer_action(action);
        }
        let texts = output.shapes.iter().filter_map(|shape| match &shape.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
            _ => None,
        });
        texts.collect()
    }

    fn click(pos: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    }

    #[test]
    fn layers_are_selected_hidden_and_renamed_in_the_list() {
        let ctx = egui::Context::default();
        icons::install(&ctx);
        let mut panel = LayersPanel::default();
        let mut engine = Engine::default();
        let name = "A rather long name that does not fit into the row of a layer".to_owned();
        let _ = engine.apply_layer_action(LayerAction::Add { name });
        let mut frame = |engine: &mut Engine, events| {
            frame(&ctx, &mut panel, engine, events);
            super::tests::frame(&ctx, &mut panel, engine, vec![])
        };
        let badge = frame(&mut engine, vec![]);
        assert_eq!(badge.len(), 1, "{badge:?}");
        assert_eq!(badge[0].0, "2");
        frame(&mut engine, click(badge[0].1.center()));
        let texts = frame(&mut engine, vec![]);
        let rows: Vec<_> = texts.iter().filter(|(text, _)| text != "2").collect();
        assert_eq!(rows.len(), 2, "{texts:?}");
        assert!(rows[0].1.top() < rows[1].1.top());
        for (_, rect) in &rows {
            assert!(
                rect.left() > 400.0 && rect.right() < 700.0 - ROW_HEIGHT,
                "{rows:?}"
            );
        }
        let (text, lowest) = rows[1];
        assert_eq!(text, "Layer 1");

        let eye = egui::pos2(lowest.left() - ROW_HEIGHT / 2.0, lowest.center().y);
        frame(&mut engine, click(eye));
        assert!(!engine.layers()[0].visible);
        // So that it does not count as the first click of a triple click.
        for _ in 0..60 {
            frame(&mut engine, vec![]);
        }

        let name = lowest.center();
        frame(&mut engine, click(name));
        assert_eq!(engine.active_layer().id, LayerId::BASE);
        frame(&mut engine, click(name));
        let all = egui::Event::Key {
            key: Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        frame(&mut engine, vec![all, egui::Event::Text("ink".to_owned())]);
        let enter = egui::Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut engine, vec![enter]);
        assert_eq!(engine.layers()[0].name, "ink");
    }

    #[test]
    fn the_icons_exist() {
        for icon in [
            "layers",
            "layer-visible",
            "layer-hidden",
            "layer-merge",
            "layer-move",
            "lock-open",
            "lock-close",
        ] {
            assert!(icons::exists(&format!("{icon}-symbolic")), "{icon}");
        }
    }
}
