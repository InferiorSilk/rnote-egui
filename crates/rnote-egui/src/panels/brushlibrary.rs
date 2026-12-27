//! Picking a brush: one button opens all brushes, pinned ones stay in the toolbar.

use super::artistmode::ArtistMode;
use super::labels::brush_groups;
use super::model::{BrushConfig, BrushStyle};
use crate::theme;
use crate::widgets::brushpreview;
use crate::widgets::choice::Choice;
use crate::widgets::i18n::tr;
use crate::widgets::icons;
use eframe::egui::{self, Align2, Rect, Response, Sense, Ui, Vec2, pos2, vec2};
use rnote_compose::Style;

const TILE: Vec2 = vec2(132.0, 66.0);
/// More pins would not fit next to a small canvas.
const PINS_MAX: usize = 6;

/// The button of the library with the current brush, followed by the pinned brushes.
pub fn buttons(ui: &mut Ui, config: &mut BrushConfig, pinned: &mut Vec<BrushStyle>) {
    let visible = &pinned[..pinned.len().min(button_capacity(ui, true))];
    let button = library_button(
        ui,
        config,
        !visible.contains(&config.style.paint()),
        &tr("All Brushes"),
    );
    brush_buttons(ui, config, visible.iter().copied());
    if icons::toggle(
        ui,
        &mut config.fill,
        "brush-fill-symbolic",
        &tr("Fill · tap inside an outline to fill it with the brush"),
    )
    .changed()
        && config.fill
    {
        config.style = config.style.paint();
    }
    ui.separator();

    library_popup(&button, |ui, columns| {
        let groups = brush_groups();
        let id = button.id.with("family");
        let mut group = if button.clicked() {
            groups
                .iter()
                .position(|(_, brushes)| brushes.contains(&config.style.paint()))
                .unwrap_or_default()
        } else {
            ui.data(|d| d.get_temp::<usize>(id)).unwrap_or_default()
        };
        ui.horizontal_wrapped(|ui| {
            for (index, (name, _)) in groups.iter().enumerate() {
                ui.selectable_value(&mut group, index, name.as_str());
            }
        });
        ui.data_mut(|d| d.insert_temp(id, group));
        ui.separator();
        ui.push_id(group, |ui| {
            grid(ui, config, groups[group].1, columns, Some(pinned))
        });
    });
}

/// Reserve space for the header, width presets, configuration and toolbar margins.
fn button_capacity(ui: &Ui, artist: bool) -> usize {
    let step = icons::BUTTON_SIZE + ui.spacing().item_spacing.y;
    let slots = ((ui.ctx().content_rect().height() - 128.0) / step) as usize;
    slots
        .saturating_sub(if artist { 7 } else { 5 })
        .min(PINS_MAX)
}

fn library_button(ui: &mut Ui, config: &BrushConfig, selected: bool, title: &str) -> Response {
    let button = brush_button(ui, config, config.style.paint(), selected).on_hover_text(format!(
        "{} ({})",
        title,
        config.style.paint().label()
    ));
    let corner = button.rect.right_bottom() - vec2(3.0, 3.0);
    ui.painter().add(egui::Shape::convex_polygon(
        vec![corner, corner - vec2(6.0, 0.0), corner - vec2(0.0, 6.0)],
        ui.visuals().text_color(),
        egui::Stroke::NONE,
    ));
    button
}

fn library_popup(button: &Response, contents: impl FnOnce(&mut Ui, usize)) {
    let screen = button.ctx.content_rect();
    let columns = (((screen.width() - 40.0) / (TILE.x + 6.0)) as usize).clamp(1, 3);
    let width = columns as f32 * (TILE.x + 6.0) - 6.0;
    egui::Popup::from_toggle_button_response(button)
        .align(egui::RectAlign::RIGHT_START)
        .gap(14.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_width(width + ui.spacing().scroll.allocated_width());
            ui.spacing_mut().item_spacing = Vec2::splat(6.0);
            contents(ui, columns);
        });
}

/// The buttons of the brushes for notes.
pub fn note_buttons(ui: &mut Ui, config: &mut BrushConfig, mode: &ArtistMode) {
    let current = config.style.paint();
    let brushes = mode.note_brushes(current);
    let max = button_capacity(ui, false);
    if brushes.clone().count() <= max {
        brush_buttons(ui, config, brushes);
    } else {
        let shown = brushes.clone().take(max.saturating_sub(1));
        let button = library_button(
            ui,
            config,
            !shown.clone().any(|b| b == current),
            &tr("Brushes for Notes"),
        );
        library_popup(&button, |ui, columns| {
            ui.strong(tr("Brushes for Notes"));
            grid(ui, config, &brushes.collect::<Vec<_>>(), columns, None);
        });
        brush_buttons(ui, config, shown);
    }
    ui.separator();
}

fn brush_buttons(
    ui: &mut Ui,
    config: &mut BrushConfig,
    brushes: impl IntoIterator<Item = BrushStyle>,
) {
    for brush in brushes {
        let selected = config.style.paint() == brush;
        if brush_button(ui, config, brush, selected)
            .on_hover_text(brush.label())
            .clicked()
        {
            config.select(brush);
        }
    }
}

fn brush_button(ui: &mut Ui, config: &BrushConfig, brush: BrushStyle, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(icons::BUTTON_SIZE), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, brush.label())
    });
    paint_background(ui, rect, &response, selected);
    let mut style = config.style_for(brush);
    if matches!(style, Style::Textured(_)) {
        // The texture would not be visible in a thinner stroke.
        style.set_stroke_width(style.stroke_width().max(5.0));
    }
    brushpreview::paint(ui, ("toolbar", brush), rect.shrink(4.0), style, 7.0);
    response
}

fn paint_background(ui: &Ui, rect: Rect, response: &Response, selected: bool) {
    if selected || response.hovered() || response.has_focus() {
        let visuals = ui.style().interact_selectable(response, selected);
        ui.painter()
            .rect_filled(rect, visuals.corner_radius, visuals.weak_bg_fill);
    }
}

fn grid(
    ui: &mut Ui,
    config: &mut BrushConfig,
    brushes: &[BrushStyle],
    columns: usize,
    mut pinned: Option<&mut Vec<BrushStyle>>,
) {
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - 120.0).max(TILE.y))
        .show(ui, |ui| {
            for row in brushes.chunks(columns) {
                ui.horizontal(|ui| {
                    for brush in row {
                        if tile(ui, config, *brush, pinned.as_deref_mut()).clicked() {
                            config.select(*brush);
                            egui::Popup::close_all(ui.ctx());
                        }
                    }
                });
            }
        });
}

/// A sample of the brush above its name, and the button to pin it.
fn tile(
    ui: &mut Ui,
    config: &BrushConfig,
    brush: BrushStyle,
    pinned: Option<&mut Vec<BrushStyle>>,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
    let selected = config.style.paint() == brush;
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, brush.label())
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    ui.painter()
        .rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
    paint_background(ui, rect, &response, selected);
    if selected {
        ui.painter().rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(1.5, theme::palette(ui).accent),
            egui::StrokeKind::Inside,
        );
    }
    let sample = Rect::from_min_max(rect.min, pos2(rect.right(), rect.bottom() - 22.0));
    brushpreview::paint(
        ui,
        ("library", brush),
        sample.shrink(3.0),
        config.style_for(brush),
        12.0,
    );
    ui.painter().text(
        rect.left_bottom() + vec2(8.0, -5.0),
        Align2::LEFT_BOTTOM,
        brush.label(),
        egui::TextStyle::Small.resolve(ui.style()),
        ui.visuals().text_color(),
    );

    let Some(pinned) = pinned else {
        return response;
    };
    let position = pinned.iter().position(|b| *b == brush);
    let pin_rect =
        Rect::from_center_size(rect.right_bottom() - vec2(13.0, 12.0), Vec2::splat(22.0));
    let pin = ui.interact(pin_rect, response.id.with("pin"), Sense::click());
    let label = match position {
        Some(_) => tr("Unpin from toolbar"),
        None if pinned.len() < PINS_MAX => tr("Pin to toolbar"),
        None => tr("Unpin another brush first"),
    };
    pin.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            position.is_some(),
            format!("{label}: {}", brush.label()),
        )
    });
    let palette = theme::palette(ui);
    let color = match position {
        Some(_) => palette.accent,
        None if pin.hovered() => ui.visuals().text_color(),
        None => palette.fg_muted.gamma_multiply(0.6),
    };
    icons::icon(ui, "pin-symbolic", 13.0).tint(color).paint_at(
        ui,
        Rect::from_center_size(pin_rect.center(), Vec2::splat(13.0)),
    );
    if pin.on_hover_text(label).clicked() {
        match position {
            Some(index) => {
                pinned.remove(index);
            }
            None if pinned.len() < PINS_MAX => pinned.push(brush),
            None => {}
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_picker_opens_on_active_family_and_switches_to_ink() {
        let ctx = egui::Context::default();
        icons::install(&ctx);
        let mut config = BrushConfig::default();
        config.select(BrushStyle::Crayon);
        let mut pins = Vec::new();
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(376.0, 540.0));
        let mut frame = |click: Option<egui::Pos2>| {
            let mut input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            if let Some(pos) = click {
                input.events.push(egui::Event::PointerMoved(pos));
                for pressed in [true, false] {
                    input.events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    });
                }
            }
            let mut button = egui::Pos2::ZERO;
            let mut output = ctx.run_ui(input, |ui| {
                button = ui.next_widget_position() + Vec2::splat(16.);
                buttons(ui, &mut config, &mut pins);
            });
            output.textures_delta.clear();
            let texts = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_owned(),
                        t.visual_bounding_rect().center(),
                    )),
                    _ => None,
                })
                .collect::<std::collections::HashMap<_, _>>();
            (button, texts)
        };
        let (button, _) = frame(None);
        frame(Some(button));
        frame(None);
        let (_, dry) = frame(None);
        assert!(
            dry.contains_key("Crayon") && !dry.contains_key("Pen"),
            "{dry:?}"
        );
        assert!(dry.values().all(|p| screen.contains(*p)), "{dry:?}");
        frame(Some(dry["Ink"]));
        frame(None);
        let (_, ink) = frame(None);
        assert!(!ink.contains_key("Crayon"), "{ink:?}");
        frame(Some(ink["Fineliner"]));
        assert_eq!(config.style, BrushStyle::Fineliner);
    }
}
