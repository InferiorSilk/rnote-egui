//! Per-pen option bars: the page of the active pen style is shown.

use super::actions::Action;
use super::artistmode::ArtistMode;
use super::brushlibrary;
use super::form;
use super::labels::{builder_description, shape_builder_groups};
use super::model::{self, *};
use crate::widgets::brushpreview;
use crate::widgets::choice::{self, Choice};
use crate::widgets::i18n::tr;
use crate::widgets::iconpicker;
use crate::widgets::icons;
use crate::widgets::strokewidthpicker::StrokeWidthPicker;
use eframe::egui::{self, Ui};
use rnote_compose::Style;
use rnote_engine::diagram::node::NodeTextStyle;
use std::collections::BTreeMap;

/// UI state of the pens sidebar that is not part of the engine config.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PensSidebar {
    pub pinned_brushes: Vec<BrushStyle>,
    pub brush_width: StrokeWidthPicker,
    /// The presets of the brushes, unless they share those of [Self::brush_width].
    separate_widths: BTreeMap<BrushStyle, StrokeWidthPicker>,
    pub shaper_width: StrokeWidthPicker,
    pub eraser_width: StrokeWidthPicker,
    pub vertical: bool,
}

impl Default for PensSidebar {
    fn default() -> Self {
        let width_range = BrushConfig::STROKE_WIDTH_MIN..=BrushConfig::STROKE_WIDTH_MAX;
        Self {
            pinned_brushes: vec![BrushStyle::Solid, BrushStyle::Pencil, BrushStyle::Marker],
            brush_width: StrokeWidthPicker::default().with_range(width_range.clone()),
            separate_widths: BTreeMap::new(),
            shaper_width: StrokeWidthPicker::default()
                .with_range(ShaperConfig::STROKE_WIDTH_MIN..=ShaperConfig::STROKE_WIDTH_MAX),
            eraser_width: StrokeWidthPicker::default()
                .with_presets([12.0, 32.0, 64.0])
                .with_range(EraserConfig::WIDTH_MIN..=EraserConfig::WIDTH_MAX),
            vertical: true,
        }
    }
}

impl PensSidebar {
    /// Returns whether `config` changed.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        pen: PenStyle,
        config: &mut PensConfig,
        artist_mode: &ArtistMode,
        actions: &mut Vec<Action>,
    ) -> bool {
        let before = (model::snapshot(config), config.brush_config.fill);
        let pickers = [
            &mut self.brush_width,
            &mut self.shaper_width,
            &mut self.eraser_width,
        ];
        for picker in pickers.into_iter().chain(self.separate_widths.values_mut()) {
            picker.vertical = self.vertical;
        }
        crate::widgets::bar(ui, self.vertical, |ui| match pen {
            PenStyle::Brush => {
                let width = if config.brush_config.separate_options {
                    self.separate_widths
                        .entry(config.brush_config.style)
                        .or_insert_with(|| self.brush_width.clone())
                } else {
                    &mut self.brush_width
                };
                brush_page(
                    ui,
                    &mut config.brush_config,
                    width,
                    artist_mode,
                    &mut self.pinned_brushes,
                )
            }
            PenStyle::Shaper => shaper_page(ui, &mut config.shaper_config, &mut self.shaper_width),
            PenStyle::Typewriter => typewriter_page(ui, &mut config.typewriter_config, actions),
            PenStyle::Eraser => eraser_page(ui, &mut config.eraser_config, &mut self.eraser_width),
            PenStyle::Selector => selector_page(ui, &mut config.selector_config, actions),
            PenStyle::Tools => tools_page(ui, &mut config.tools_config),
        });
        (model::snapshot(config), config.brush_config.fill) != before
    }
}

/// Whether the pen has a second bar.
pub fn has_options(pen: PenStyle, config: &PensConfig) -> bool {
    pen == PenStyle::Brush
        && matches!(
            config.brush_config.style.paint(),
            BrushStyle::Solid | BrushStyle::Marker | BrushStyle::Watercolor | BrushStyle::Halftone
        )
}

/// The options that only some brushes have, in a bar of their own. Returns whether they changed.
pub fn show_options(ui: &mut Ui, config: &mut PensConfig) -> bool {
    let before = (model::snapshot(config), config.brush_config.fill);
    let brush = &mut config.brush_config;
    crate::widgets::bar(ui, true, |ui| match brush.style.paint() {
        BrushStyle::Solid => stroke_menu(ui, &mut brush.solid_options, true),
        BrushStyle::Marker => highlight_toggle(ui, &mut brush.marker_options.merge_highlights),
        BrushStyle::Watercolor => wet_tools(ui, brush),
        BrushStyle::Halftone => {
            if let Some(Style::Textured(options)) = brush.library_style_mut() {
                dot_spacing_menu(ui, options);
            }
        }
        _ => {}
    });
    (model::snapshot(config), config.brush_config.fill) != before
}

fn wet_tools(ui: &mut Ui, config: &mut BrushConfig) {
    for (tool, icon, tooltip) in [
        (
            BrushStyle::Water,
            "brush-water-symbolic",
            "Water · thins and spreads the paint",
        ),
        (
            BrushStyle::Sponge,
            "brush-sponge-symbolic",
            "Sponge · takes up water",
        ),
    ] {
        let mut active = config.style == tool;
        if icons::toggle(ui, &mut active, icon, &tr(tooltip)).changed() {
            config.fill = false;
            config.select(if active { tool } else { BrushStyle::Watercolor });
        }
    }
    ui.separator();
    icons::toggle(
        ui,
        &mut config.keep_wet,
        "brush-keep-wet-symbolic",
        &tr("Keep wet · pause drying. Turn off to resume."),
    );
    icons::toggle(
        ui,
        &mut config.show_water,
        "brush-show-water-symbolic",
        &tr("Show water · outline the paper where it is wet"),
    );
}

fn pattern_slider(ui: &mut Ui, title: &str, value: &mut f64) -> bool {
    option_slider(ui, title, value, 0.25..=4., "×")
}

/// The dot spacing of a halftone brush, for [show_options].
fn dot_spacing_menu(ui: &mut Ui, options: &mut TexturedOptions) {
    let response = icons::button(
        ui,
        "pattern-dots-symbolic",
        &tr("Halftone · adjust dot spacing"),
    );
    let width = (ui.ctx().content_rect().width() - 32.).clamp(216., 312.);
    egui::Popup::from_toggle_button_response(&response)
        .align(egui::RectAlign::RIGHT_START)
        .gap(14.0)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width)
        .show(|ui| {
            ui.set_width(width);
            let range = TexturedOptions::DOT_SPACING_MIN..=TexturedOptions::DOT_SPACING_MAX;
            option_slider(ui, &tr("Dot Spacing"), &mut options.dot_spacing, range, "");
            brushpreview::show(ui, Style::Textured(options.clone()));
            ui.weak(tr(
                "Stroke width changes the brush tip. Dot spacing sets the size of the pattern.",
            ));
        });
}

/// Returns whether the value changed.
fn option_slider(
    ui: &mut Ui,
    title: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    suffix: &str,
) -> bool {
    const VALUE_WIDTH: f32 = 64.;
    ui.horizontal(|ui| {
        let label = ui
            .allocate_ui(egui::vec2(92., 28.), |ui| {
                ui.set_min_width(92.);
                ui.label(title)
            })
            .inner;
        let width = ui.available_width() - VALUE_WIDTH - ui.spacing().item_spacing.x;
        let slider = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = width;
                crate::theme::style_slider(ui);
                ui.add(egui::Slider::new(value, range.clone()).show_value(false))
                    .labelled_by(label.id)
            })
            .inner;
        let number = ui
            .add_sized(
                [VALUE_WIDTH, 28.],
                egui::DragValue::new(value)
                    .range(range)
                    .speed(0.01)
                    .fixed_decimals(2)
                    .suffix(suffix),
            )
            .labelled_by(label.id);
        slider.changed() || number.changed()
    })
    .inner
}

fn stroke_menu(
    ui: &mut Ui,
    options: &mut rnote_compose::style::smooth::SmoothOptions,
    brush: bool,
) {
    use egui::{Stroke, vec2};
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::click());
    let v = ui.style().interact(&response);
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, v.corner_radius, v.weak_bg_fill);
    }
    let at = |x: f32| rect.center() + vec2(x, -x * 0.52);
    let color = v.fg_stroke.color;
    let line = |x, y| {
        ui.painter()
            .line_segment([at(x), at(y)], Stroke::new(2.4, color))
    };
    match options.line_style {
        LineStyle::Solid => {
            line(-10., 10.);
        }
        LineStyle::Dotted => {
            for x in [-9., -3., 3., 9.] {
                ui.painter().circle_filled(at(x), 1.6, color);
            }
        }
        _ => {
            for x in [-10., -2., 6.] {
                line(x, x + 4.);
            }
        }
    }
    let response = response.on_hover_text(tr("Stroke"));
    const WIDTH: f32 = 312.;
    egui::Popup::from_toggle_button_response(&response)
        .align(egui::RectAlign::RIGHT_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(WIDTH)
        .show(|ui| {
            ui.set_width(WIDTH);
            ui.spacing_mut().item_spacing = vec2(8., 10.);
            ui.horizontal(|ui| {
                ui.strong(tr("Stroke"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if options.line_style != LineStyle::Solid
                        && ui.button(tr("Reset pattern")).clicked()
                    {
                        options.dash_length = 1.;
                        options.dash_gap = 1.;
                        if !options.line_style.is_dotted() {
                            options.line_style = LineStyle::DashedEquidistant;
                        }
                        options.update_piet_stroke_style();
                    }
                });
            });
            let dash = match options.line_style {
                LineStyle::DashedNarrow | LineStyle::DashedWide => options.line_style,
                _ => LineStyle::DashedEquidistant,
            };
            ui.columns(3, |cols| {
                for (col, (style, label)) in cols.iter_mut().zip([
                    (LineStyle::Solid, "Solid"),
                    (dash, "Dashed"),
                    (LineStyle::Dotted, "Dotted"),
                ]) {
                    let button = egui::Button::new(tr(label)).selected(options.line_style == style);
                    if col
                        .add_sized([col.available_width(), 34.], button)
                        .clicked()
                    {
                        options.update_line_style(style);
                    }
                }
            });
            if brush {
                options.update_line_cap(LineCap::Rounded);
            }
            let patterned = options.line_style != LineStyle::Solid;
            if patterned {
                let mut changed = false;
                if !options.line_style.is_dotted() {
                    changed |= pattern_slider(ui, &tr("Dash length"), &mut options.dash_length);
                }
                changed |= pattern_slider(ui, &tr("Spacing"), &mut options.dash_gap);
                if changed {
                    options.update_piet_stroke_style();
                }
            }
            let (preview, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 40.), egui::Sense::hover());
            ui.painter()
                .rect_filled(preview, 6., ui.visuals().extreme_bg_color);
            let mut sample = options.clone();
            sample.stroke_width = 3.;
            sample.update_piet_stroke_style();
            let pattern = &sample.piet_stroke_style.dash_pattern;
            let mut x = preview.left() + 10.;
            let stop = preview.right() - 10.;
            let y = preview.center().y;
            let color = ui.visuals().text_color();
            while x < stop {
                let end = (x + pattern.first().copied().unwrap_or(f64::INFINITY) as f32).min(stop);
                if sample.line_cap == LineCap::Rounded {
                    ui.painter().line_segment(
                        [egui::pos2(x, y), egui::pos2(end, y)],
                        Stroke::new(3., color),
                    );
                    for tip in [x, end] {
                        ui.painter().circle_filled(egui::pos2(tip, y), 1.5, color);
                    }
                } else {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_max(egui::pos2(x, y - 1.5), egui::pos2(end, y + 1.5)),
                        0.,
                        color,
                    );
                }
                x = end + pattern.get(1).copied().unwrap_or(300.) as f32;
            }
            if !brush && !options.line_style.is_dotted() {
                ui.horizontal(|ui| {
                    ui.label(tr("Line Cap"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let mut cap = options.line_cap;
                        if choice::combo(ui, "cap", &mut cap).changed() {
                            options.update_line_cap(cap);
                        }
                    });
                });
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rnote_compose::style::smooth::SmoothOptions;
    /// The names of the buttons in the bar of the brush and its height.
    fn brush_bar(mode: &ArtistMode, config: &mut PensConfig) -> (Vec<String>, f32) {
        let ctx = egui::Context::default();
        icons::install(&ctx);
        ctx.enable_accesskit();
        let mut sidebar = PensSidebar::default();
        let mut height = 0.0;
        let mut names = vec![];
        for _ in 0..3 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let bar = ui.scope(|ui| {
                    sidebar.show(ui, PenStyle::Brush, config, mode, &mut vec![]);
                });
                height = bar.response.rect.height();
            });
            output.textures_delta.clear();
            let update = output.platform_output.accesskit_update;
            names = update
                .iter()
                .flat_map(|update| &update.nodes)
                .filter_map(|(_, node)| node.label().map(str::to_owned))
                .collect();
        }
        (names, height)
    }

    #[test]
    fn only_the_artist_mode_offers_all_brushes_and_the_fill_tool() {
        let mut config = PensConfig::default();
        let mut mode = ArtistMode::default();
        let has = |names: &[String], text: &str| names.iter().any(|name| name.contains(text));

        let (names, _) = brush_bar(&mode, &mut config);
        assert!(
            ["Pen", "Highlighter", "Speckles"]
                .iter()
                .all(|b| has(&names, b))
        );
        assert!(!has(&names, "Pencil") && !has(&names, "Fill"), "{names:?}");

        mode.set_active(true, &mut config.brush_config);
        let (names, height) = brush_bar(&mode, &mut config);
        assert!(has(&names, "Pencil") && has(&names, "Fill"), "{names:?}");
        assert!(height < 560.0, "{height}");
    }

    #[test]
    fn quick_sizes_are_separate_or_shared() {
        let mut config = PensConfig::default();
        let mut sidebar = PensSidebar::default();
        let mut presets = |brush, separate, edit: Option<f64>| {
            let ctx = egui::Context::default();
            icons::install(&ctx);
            config.brush_config.select(brush);
            config.brush_config.separate_options = separate;
            let mode = ArtistMode::default();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                sidebar.show(ui, PenStyle::Brush, &mut config, &mode, &mut vec![]);
            });
            output.textures_delta.clear();
            let picker = sidebar.separate_widths.get_mut(&brush);
            let picker = picker
                .filter(|_| separate)
                .unwrap_or(&mut sidebar.brush_width);
            if let Some(edit) = edit {
                picker.presets[0] = edit;
            }
            picker.presets[0]
        };
        presets(BrushStyle::Water, true, Some(77.));
        assert_eq!(presets(BrushStyle::Sponge, true, None), 2.);
        assert_eq!(presets(BrushStyle::Water, true, None), 77.);
        presets(BrushStyle::Water, false, Some(5.));
        assert_eq!(presets(BrushStyle::Sponge, false, None), 5.);
    }

    #[test]
    fn wet_tools_fit_the_toolbar_and_pause_drying_without_switching_brushes() {
        let ctx = egui::Context::default();
        icons::install(&ctx);
        assert!(icons::exists("brush-keep-wet-symbolic"));
        assert!(icons::exists("brush-show-water-symbolic"));
        let mut config = PensConfig::default();
        config.brush_config.select(BrushStyle::Watercolor);
        let mut frame = |click: Option<egui::Pos2>| {
            let mut input = egui::RawInput::default();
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
            let mut rect = egui::Rect::NOTHING;
            let mut edited = false;
            let mut output = ctx.run_ui(input, |ui| {
                ui.set_width(icons::BUTTON_SIZE);
                let bar = ui.scope(|ui| show_options(ui, &mut config));
                rect = bar.response.rect;
                edited = bar.inner;
            });
            output.textures_delta.clear();
            let brush = &config.brush_config;
            (rect, edited, brush.keep_wet, brush.show_water)
        };
        let (bar, _, wet, _) = frame(None);
        assert!(!wet);
        assert!(bar.width() <= 36.0 && bar.height() < 160.0, "{bar:?}");
        let show_water = bar.center_bottom() - egui::vec2(0., icons::BUTTON_SIZE / 2.);
        let (_, edited, wet, shown) = frame(Some(show_water));
        assert!(edited && !wet && shown);
        let pause = show_water - egui::vec2(0., icons::BUTTON_SIZE);
        let (_, edited, wet, _) = frame(Some(pause));
        assert!(edited && wet);
        let (_, edited, wet, _) = frame(Some(pause));
        assert!(edited && !wet);
        assert_eq!(config.brush_config.style, BrushStyle::Watercolor);
    }

    #[test]
    fn stroke_menu_opens_and_selects_dashes() {
        let ctx = egui::Context::default();
        let mut options = SmoothOptions::default();
        let mut frame = |click: Option<egui::Pos2>| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800., 600.),
                )),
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
                button = ui.next_widget_position() + egui::vec2(16., 16.);
                stroke_menu(ui, &mut options, true);
            });
            // This headless test inspects labels without uploading textures.
            output.textures_delta.clear();
            let labels = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) => {
                        Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            (button, labels)
        };
        let (button, _) = frame(None);
        frame(Some(button));
        frame(None);
        let (_, labels) = frame(None);
        let dashed = labels
            .iter()
            .find(|(text, _)| text == &tr("Dashed"))
            .expect("stroke popup");
        frame(Some(dashed.1));
        let (_, labels) = frame(None);
        assert!(labels.iter().any(|(text, _)| text == &tr("Spacing")));
        assert_eq!(options.line_style, LineStyle::DashedEquidistant);
    }
}

fn highlight_toggle(ui: &mut Ui, merge: &mut bool) {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(32.), egui::Sense::click());
    if response.clicked() {
        *merge = !*merge;
    }
    let v = ui.style().interact_selectable(&response, *merge);
    if response.hovered() || *merge {
        ui.painter()
            .rect_filled(rect, v.corner_radius, v.weak_bg_fill);
    }
    let color = v.fg_stroke.color;
    for x in [-4., 4.] {
        ui.painter().circle_filled(
            rect.center() + egui::vec2(x, 0.),
            7.,
            if *merge {
                color
            } else {
                color.gamma_multiply(0.52)
            },
        );
    }
    response.on_hover_text(if *merge {
        tr("Merged highlights · click to stack opacity")
    } else {
        tr("Stacking highlights · click to merge opacity")
    });
}

fn brush_page(
    ui: &mut Ui,
    config: &mut BrushConfig,
    width: &mut StrokeWidthPicker,
    artist_mode: &ArtistMode,
    pinned: &mut Vec<BrushStyle>,
) {
    if artist_mode.is_active() {
        brushlibrary::buttons(ui, config, pinned);
    } else {
        brushlibrary::note_buttons(ui, config, artist_mode);
    }
    form::popup_button(ui, "settings-symbolic", &tr("Brush Configuration"), |ui| {
        let mut sample = config.style_for_current_options();
        // Pure water has no pigment. Show its footprint at the actual width.
        if config.style == BrushStyle::Water {
            sample.set_stroke_color(Color::BLACK);
        }
        brushpreview::show(ui, sample);
        let brush = config.style;
        match brush {
            BrushStyle::Solid => ink_group(ui, &mut config.solid_options),
            BrushStyle::Marker => marker_group(ui, config),
            BrushStyle::Textured => texture_group(ui, &mut config.textured_options),
            _ => match config.library_style_mut() {
                Some(Style::Smooth(options)) => ink_group(ui, options),
                Some(Style::Textured(options)) if brush.paint() != brush => {
                    form::group(ui, &brush.label(), |ui| {
                        if brush == BrushStyle::Water {
                            water_row(ui, options);
                        }
                        pressure_row(ui, &mut options.pressure_curve);
                    });
                }
                Some(Style::Textured(options)) => texture_group(ui, options),
                Some(Style::Rough(_)) | None => {}
            },
        }
        if brush.paint() == BrushStyle::Watercolor {
            drying_group(ui, config);
        }
        form::group(ui, &tr("Cursor"), |ui| {
            let mut shown = config.shows_size();
            let subtitle = tr("A circle around the pen");
            if form::switch_row(ui, &tr("Show Brush Size"), &subtitle, &mut shown).changed() {
                config.set_shows_size(shown);
            }
        });
        form::group(ui, &tr("Path Modelling"), |ui| {
            ui.columns(PenPathBuilderType::ALL.len(), |cols| {
                for (col, builder) in cols.iter_mut().zip(PenPathBuilderType::ALL) {
                    col.with_layout(
                        egui::Layout::top_down_justified(egui::Align::Center),
                        |ui| {
                            ui.selectable_value(
                                &mut config.builder_type,
                                *builder,
                                builder.label(),
                            )
                            .on_hover_text(builder_description(*builder));
                        },
                    );
                }
            });
        });
        gestures_group(ui, config);
        form::group(ui, &tr("Erasing"), |ui| {
            let mut on = config.scribbles_to_erase();
            let subtitle = tr("Zigzag over strokes to remove them");
            if form::switch_row(ui, &tr("Scribble to Erase"), &subtitle, &mut on).changed() {
                config.set_scribbles_to_erase(on);
            }
        });
    });
    let mut stroke_width = config.style_for_current_options().stroke_width();
    if width.show(ui, &mut stroke_width).changed() {
        if let Some(style) = config.library_style_mut() {
            style.set_stroke_width(stroke_width);
            return;
        }
        match config.style {
            BrushStyle::Marker => config.marker_options.stroke_width = stroke_width,
            BrushStyle::Textured => config.textured_options.stroke_width = stroke_width,
            _ => config.solid_options.stroke_width = stroke_width,
        }
        config.solid_options.update_piet_stroke_style();
        config.marker_options.update_piet_stroke_style();
    }
}

fn marker_group(ui: &mut Ui, config: &mut BrushConfig) {
    form::group(ui, &tr("Highlighter"), |ui| {
        form::switch_row(
            ui,
            &tr("Merge highlights"),
            &tr("Keep one opacity for matching colors and opacity levels"),
            &mut config.marker_options.merge_highlights,
        );
        let mut opacity = config.marker_opacity * 100.;
        if form::spin_row(
            ui,
            &tr("Opacity (%)"),
            &tr("100% for an opaque marker"),
            &mut opacity,
            1.0..=100.0,
            1.,
            0,
        )
        .changed()
        {
            config.marker_opacity = opacity / 100.;
        }
    });
}

fn ink_group(ui: &mut Ui, options: &mut SmoothOptions) {
    form::group(ui, &tr("Tip"), |ui| {
        if let Some(nib) = &mut options.nib {
            // Shown counterclockwise. Half a turn brings the nib back to the same shape.
            let mut degrees = (-nib.angle.to_degrees()).rem_euclid(180.0);
            if form::spin_row(
                ui,
                &tr("Angle (°)"),
                &tr("Strokes along this direction are the thinnest"),
                &mut degrees,
                0.0..=180.0,
                1.0,
                0,
            )
            .changed()
            {
                nib.angle = -degrees.to_radians();
            }
            let mut percent = nib.thickness * 100.0;
            if form::spin_row(
                ui,
                &tr("Thickness (%)"),
                &tr("Low for a sharp edge, 100% for a round tip"),
                &mut percent,
                Nib::THICKNESS_MIN * 100.0..=Nib::THICKNESS_MAX * 100.0,
                0.5,
                0,
            )
            .changed()
            {
                nib.thickness = percent / 100.0;
            }
        }
        pressure_row(ui, &mut options.pressure_curve);
    });
}

/// Also shown in the settings.
pub(super) fn gestures_group(ui: &mut Ui, config: &mut BrushConfig) {
    form::group(ui, &tr("Gestures"), |ui| {
        form::switch_row(
            ui,
            &tr("Shape Snapping"),
            &tr("Hold still at the end of a stroke"),
            &mut config.shape_recognition,
        );
        form::switch_row(
            ui,
            &tr("Snap Shapes to Grid"),
            &tr("Attach ends and corners to the background pattern"),
            &mut config.snap_to_grid,
        );
    });
}

fn texture_group(ui: &mut Ui, options: &mut TexturedOptions) {
    form::group(ui, &tr("Texture"), |ui| {
        if options.medium == Medium::Dots {
            form::spin_row(
                ui,
                &tr("Density"),
                &tr("The density is the amount of dots per 10x10 area"),
                &mut options.density,
                TexturedOptions::DENSITY_MIN..=TexturedOptions::DENSITY_MAX,
                0.1,
                1,
            );
            form::combo_row(
                ui,
                &tr("Stroke Dots Position Distribution"),
                &tr("Choose a dots position probability distribution"),
                &mut options.distribution,
            );
        } else {
            let mut percent = options.intensity * 100.0;
            if form::spin_row(
                ui,
                &tr("Intensity (%)"),
                &tr("How much color sticks to the paper"),
                &mut percent,
                TexturedOptions::INTENSITY_MIN * 100.0..=TexturedOptions::INTENSITY_MAX * 100.0,
                1.0,
                0,
            )
            .changed()
            {
                options.intensity = percent / 100.0;
            }
            if options.medium == Medium::Watercolor {
                water_row(ui, options);
            }
        }
        if options.medium.has_gaps() {
            let mut percent = options.fill_gaps * 100.0;
            let title = tr("Fill Gaps (%)");
            let subtitle = tr("How much of the bare paper is covered in one pass");
            if form::spin_row(ui, &title, &subtitle, &mut percent, 0.0..=100.0, 1.0, 0).changed() {
                options.fill_gaps = percent / 100.0;
            }
            form::switch_row(
                ui,
                &tr("Press Harder to Fill"),
                &tr("A light touch keeps the texture"),
                &mut options.press_to_fill,
            );
        }
        // All watercolor strokes share the same paper.
        if options.medium == Medium::Halftone {
            let mut wear = ((options.grain - 1.0) * 50.0).clamp(0.0, 100.0);
            if form::spin_row(
                ui,
                &tr("Ink wear (%)"),
                &tr("From clean dots to uneven printed edges"),
                &mut wear,
                0.0..=100.0,
                1.0,
                0,
            )
            .changed()
            {
                options.grain = 1.0 + wear / 50.0;
            }
        } else if options.medium != Medium::Watercolor {
            form::spin_row(
                ui,
                &tr("Grain Size"),
                &tr("Fine or coarse paper"),
                &mut options.grain,
                TexturedOptions::GRAIN_MIN..=TexturedOptions::GRAIN_MAX,
                0.02,
                1,
            );
        }
        pressure_row(ui, &mut options.pressure_curve);
    });
}

fn water_row(ui: &mut Ui, options: &mut TexturedOptions) {
    let mut percent = options.water * 100.0;
    if form::spin_row(
        ui,
        &tr("Water (%)"),
        &tr("Wet paint flows further and mixes more"),
        &mut percent,
        TexturedOptions::WATER_MIN * 100.0..=TexturedOptions::WATER_MAX * 100.0,
        5.0,
        0,
    )
    .changed()
    {
        options.water = percent / 100.0;
    }
}

/// Shared by all tools that work on the wet paper.
fn drying_group(ui: &mut Ui, config: &mut BrushConfig) {
    form::group(ui, &tr("Drying"), |ui| {
        form::spin_row(
            ui,
            &tr("Drying Time (s)"),
            &tr("More water takes longer"),
            &mut config.drying_time,
            BrushConfig::DRYING_TIME_MIN..=BrushConfig::DRYING_TIME_MAX,
            0.5,
            0,
        );
        form::switch_row(
            ui,
            &tr("Dry While Painting"),
            &tr("Off: the paper only dries once the pen is lifted"),
            &mut config.dries_while_painting,
        );
    });
}

fn pressure_row(ui: &mut Ui, curve: &mut PressureCurve) {
    form::combo_row(
        ui,
        &tr("Pressure Curve"),
        &tr("How pressing harder widens the stroke"),
        curve,
    );
}

fn shaper_page(ui: &mut Ui, config: &mut ShaperConfig, width: &mut StrokeWidthPicker) {
    iconpicker::icon_menu_button(
        ui,
        &mut config.builder_type,
        &tr("Shape Builders"),
        |ui, value| iconpicker::grouped_icon_picker(ui, value, &shape_builder_groups()),
    );
    choice::segmented(ui, &mut config.style);
    if config.style == ShaperStyle::Smooth {
        stroke_menu(ui, &mut config.smooth_options, false);
    }
    form::popup_button(ui, "settings-symbolic", &tr("Shape Configuration"), |ui| {
        form::group(ui, &tr("Highlighting"), |ui| {
            form::switch_row(
                ui,
                &tr("Highlight-Mode"),
                &tr("Fade active color"),
                &mut config.highlight_mode,
            );
            let mut percent = (config.highlight_opacity * 100.0).round();
            if form::spin_row(
                ui,
                &tr("Highlight-Opacity"),
                &tr("Modify the highlight opacity (%)"),
                &mut percent,
                0.0..=100.0,
                1.0,
                0,
            )
            .changed()
            {
                config.highlight_opacity = percent.round() / 100.0;
            }
        });
        match config.style {
            ShaperStyle::Smooth => {}
            ShaperStyle::Textured => {
                ui.label(tr("Pencil outlines use the settings of the pencil brush."));
            }
            ShaperStyle::Rough => form::group(ui, &tr("Rough Style"), |ui| {
                let options = &mut config.rough_options;
                form::combo_row(
                    ui,
                    &tr("Fill Style"),
                    &tr("Choose a fill style"),
                    &mut options.fill_style,
                );
                let mut degrees = options.hachure_angle.to_degrees();
                if form::spin_row(
                    ui,
                    &tr("Hachure Angle"),
                    &tr("Set the angle of hachure fills"),
                    &mut degrees,
                    -180.0..=180.0,
                    2.0,
                    0,
                )
                .changed()
                {
                    options.hachure_angle = degrees.to_radians();
                }
            }),
        }
        form::group(ui, &tr("Constraints"), |ui| {
            let constraints = &mut config.constraints;
            form::switch_row(
                ui,
                &tr("Enabled"),
                &tr("Hold Ctrl to temporarily enable/disable"),
                &mut constraints.enabled,
            );
            for (ratio, title) in [
                (ConstraintRatio::OneToOne, tr("1:1")),
                (ConstraintRatio::ThreeToTwo, tr("3:2")),
                (ConstraintRatio::Golden, tr("Golden Ratio (1:1.618)")),
            ] {
                let mut active = constraints.ratios.contains(&ratio);
                if form::switch_row(ui, &title, "", &mut active).changed() {
                    if active {
                        constraints.ratios.insert(ratio);
                    } else {
                        constraints.ratios.remove(&ratio);
                    }
                }
            }
        });
    });
    let stroke_width = match config.style {
        ShaperStyle::Smooth | ShaperStyle::Textured => &mut config.smooth_options.stroke_width,
        ShaperStyle::Rough => &mut config.rough_options.stroke_width,
    };
    if width.show(ui, stroke_width).changed() && config.style == ShaperStyle::Smooth {
        config.smooth_options.update_piet_stroke_style();
    }
}

fn action_button(
    ui: &mut Ui,
    icon: &str,
    tooltip: &str,
    action: Action,
    actions: &mut Vec<Action>,
) {
    if icons::button(ui, icon, tooltip).clicked() {
        actions.push(action);
    }
}

fn typewriter_page(ui: &mut Ui, config: &mut TypewriterConfig, actions: &mut Vec<Action>) {
    let style = &mut config.text_style;
    let font = (style.font_family.clone(), style.font_size);
    form::popup_button(
        ui,
        "pen-typewriter-fontchooser-symbolic",
        &tr("Font Chooser"),
        |ui| {
            crate::widgets::fontpicker::font_picker(ui, &mut style.font_family);
        },
    );
    ui.add(
        egui::DragValue::new(&mut style.font_size)
            .range(TextStyle::FONT_SIZE_MIN..=TextStyle::FONT_SIZE_MAX)
            .speed(1.0)
            .fixed_decimals(0),
    )
    .on_hover_text(tr("Edit Font Size"));
    if font != (style.font_family.clone(), style.font_size) {
        actions.push(Action::TextApplyFont);
    }
    action_button(
        ui,
        "selection-formula-symbolic",
        &tr("Insert LaTeX Formula"),
        Action::TextInsertFormula,
        actions,
    );
    form::popup_button(
        ui,
        "emojichooser-symbolic",
        &tr("Pick And Insert Emoji"),
        |ui| {
            if let Some(emoji) = crate::widgets::emoji::grid(ui, crate::widgets::emoji::EMOJIS) {
                actions.push(Action::EmojiInsert(emoji.to_owned()));
            }
        },
    );
    ui.separator();
    action_button(
        ui,
        "reset-state-symbolic",
        &tr("Reset Text Attributes"),
        Action::TextResetAttributes,
        actions,
    );
    action_button(
        ui,
        "text-bold-symbolic",
        &tr("Bold"),
        Action::TextToggleBold,
        actions,
    );
    action_button(
        ui,
        "text-italic-symbolic",
        &tr("Italic"),
        Action::TextToggleItalic,
        actions,
    );
    action_button(
        ui,
        "text-underline-symbolic",
        &tr("Underline"),
        Action::TextToggleUnderline,
        actions,
    );
    action_button(
        ui,
        "text-strikethrough-symbolic",
        &tr("Strikethrough"),
        Action::TextToggleStrikethrough,
        actions,
    );
    ui.separator();
    choice::segmented(ui, &mut style.alignment);
}

/// The text options of the text tool, for a shape label. Returns a picked emoji.
pub fn shape_text_bar(ui: &mut Ui, style: &mut NodeTextStyle) -> Option<&'static str> {
    let mut picked = None;
    crate::widgets::bar(ui, true, |ui| {
        form::popup_button(
            ui,
            "pen-typewriter-fontchooser-symbolic",
            &tr("Font Chooser"),
            |ui| {
                crate::widgets::fontpicker::font_picker(ui, &mut style.font_family);
            },
        );
        ui.add(
            egui::DragValue::new(&mut style.font_size)
                .range(TextStyle::FONT_SIZE_MIN..=TextStyle::FONT_SIZE_MAX)
                .speed(1.0)
                .fixed_decimals(0),
        )
        .on_hover_text(tr("Edit Font Size"));
        form::popup_button(
            ui,
            "emojichooser-symbolic",
            &tr("Pick And Insert Emoji"),
            |ui| picked = crate::widgets::emoji::grid(ui, crate::widgets::emoji::EMOJIS),
        );
        let mut color = to_color32(style.color);
        if crate::widgets::colorpicker::color_swatch_button(ui, &mut color).changed() {
            style.color = from_color32(color);
        }
        ui.separator();
        let mut bold = style.font_weight >= 700;
        if icons::button(ui, "reset-state-symbolic", &tr("Reset Text Attributes")).clicked() {
            bold = false;
            style.italic = false;
            style.underline = false;
            style.strikethrough = false;
        }
        icons::toggle(ui, &mut bold, "text-bold-symbolic", &tr("Bold"));
        if bold != (style.font_weight >= 700) {
            style.font_weight = if bold { 700 } else { 500 };
        }
        icons::toggle(ui, &mut style.italic, "text-italic-symbolic", &tr("Italic"));
        icons::toggle(
            ui,
            &mut style.underline,
            "text-underline-symbolic",
            &tr("Underline"),
        );
        icons::toggle(
            ui,
            &mut style.strikethrough,
            "text-strikethrough-symbolic",
            &tr("Strikethrough"),
        );
        ui.separator();
        choice::segmented(ui, &mut style.alignment);
    });
    picked
}

fn eraser_page(ui: &mut Ui, config: &mut EraserConfig, width: &mut StrokeWidthPicker) {
    choice::segmented(ui, &mut config.style);
    width.show(ui, &mut config.width);
}

/// The most frequent actions on a selection, shown right next to it. The destructive one is set
/// apart at the far end.
pub fn selection_bar(ui: &mut Ui, conversions: &[Action], actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.set_height(icons::BUTTON_SIZE);
        ui.spacing_mut().item_spacing.x = 4.0;
        for action in conversions {
            let (icon, tooltip) = match action {
                Action::SelectionRecognizeText => {
                    ("pen-typewriter-symbolic", tr("Convert Selection to Text"))
                }
                Action::SelectionEditFormula => ("selection-formula-symbolic", tr("Edit Formula")),
                _ => (
                    "selection-formula-symbolic",
                    tr("Convert Selection to Formula"),
                ),
            };
            action_button(ui, icon, &tooltip, action.clone(), actions);
        }
        if !conversions.is_empty() {
            ui.separator();
        }
        action_button(
            ui,
            "selection-duplicate-symbolic",
            &tr("Duplicate Selection"),
            Action::SelectionDuplicate,
            actions,
        );
        action_button(
            ui,
            "selection-invert-color-symbolic",
            &tr("Invert Color Brightness of All Selected Strokes"),
            Action::SelectionInvertColor,
            actions,
        );
        ui.separator();
        ui.visuals_mut().override_text_color = Some(ui.visuals().error_fg_color);
        action_button(
            ui,
            "selection-trash-symbolic",
            &tr("Delete Selection"),
            Action::SelectionTrash,
            actions,
        );
    });
}

fn selector_page(ui: &mut Ui, config: &mut SelectorConfig, actions: &mut Vec<Action>) {
    choice::segmented(ui, &mut config.style);
    ui.separator();
    let lock = egui::Button::image(icons::icon(
        ui,
        "selection-resize-lock-aspectratio-symbolic",
        icons::SIZE_LARGE,
    ))
    .selected(config.resize_lock_aspectratio);
    if ui
        .add(lock)
        .on_hover_text(tr("Lock Aspect Ratio While Resizing the Selection"))
        .clicked()
    {
        config.resize_lock_aspectratio = !config.resize_lock_aspectratio;
    }
    action_button(
        ui,
        "selection-select-all-symbolic",
        &tr("Select All Strokes"),
        Action::SelectionSelectAll,
        actions,
    );
    action_button(
        ui,
        "selection-deselect-all-symbolic",
        &tr("Deselect All Strokes"),
        Action::SelectionDeselectAll,
        actions,
    );
    action_button(
        ui,
        "selection-invert-color-symbolic",
        &tr("Invert Color Brightness of All Selected Strokes"),
        Action::SelectionInvertColor,
        actions,
    );
    action_button(
        ui,
        "selection-duplicate-symbolic",
        &tr("Duplicate Selection"),
        Action::SelectionDuplicate,
        actions,
    );
    action_button(
        ui,
        "selection-trash-symbolic",
        &tr("Delete Selection"),
        Action::SelectionTrash,
        actions,
    );
}

fn tools_page(ui: &mut Ui, config: &mut ToolsConfig) {
    choice::segmented(ui, &mut config.style);
    let vertical_space = &mut config.verticalspace_tool_config;
    form::popup_button(
        ui,
        "settings-symbolic",
        &tr("Vertical-Space Tool Configuration"),
        |ui| {
            form::switch_row(
                ui,
                &tr("Limit movement to Vertical Page Borders"),
                &tr(
                    "Only select elements that are inside or below the\npage selected, not ones on the left/right",
                ),
                &mut vertical_space.limit_movement_vertical_borders,
            );
            form::switch_row(
                ui,
                &tr("Limit movement to Horizontal Page Borders"),
                &tr(
                    "Only select elements between the current position\nand the next horizontal border below",
                ),
                &mut vertical_space.limit_movement_horizontal_borders,
            );
        },
    );
}
