//! Changing the drawing layers of the document.
use super::Engine;
use crate::WidgetFlags;
use crate::store::chrono_comp::StrokeLayer;
use crate::store::{DrawingLayer, LayerId, Layers, StrokeKey};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use std::sync::Arc;
use std::time::Instant;

/// All but [LayerAction::Select] can be undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerAction {
    Select(LayerId),
    /// Adds an empty layer above the active one.
    Add {
        name: String,
    },
    /// Removes the layer with all its strokes.
    Remove(LayerId),
    Rename(LayerId, String),
    /// Moves the layer to the position, counted from the bottom.
    Move(LayerId, usize),
    SetVisible(LayerId, bool),
    SetLocked(LayerId, bool),
    Duplicate {
        id: LayerId,
        name: String,
    },
    /// Puts the strokes on the layer below.
    MergeDown(LayerId),
    MoveSelectionTo(LayerId),
}

impl Engine {
    /// The drawing layers from the bottom to the top.
    pub fn layers(&self) -> &Layers {
        self.store.layers()
    }

    pub fn active_layer(&self) -> &DrawingLayer {
        self.store.active_layer()
    }

    /// What is returned instead of changing a hidden or locked layer.
    pub fn layer_closed() -> WidgetFlags {
        WidgetFlags {
            redraw: true,
            layer_closed: true,
            ..Default::default()
        }
    }

    pub fn can_apply_layer_action(&self, action: &LayerAction) -> bool {
        let layers = self.store.layers();
        let find = |id: &LayerId| layers.index(*id).map(|index| (index, &layers[index]));
        match action {
            LayerAction::Select(id)
            | LayerAction::Rename(id, _)
            | LayerAction::SetVisible(id, _)
            | LayerAction::SetLocked(id, _) => find(id).is_some(),
            LayerAction::Add { .. } => layers.len() < Layers::MAX_LEN,
            LayerAction::Duplicate { id, .. } => {
                find(id).is_some() && layers.len() < Layers::MAX_LEN
            }
            LayerAction::Remove(id) => {
                layers.len() > 1 && find(id).is_some_and(|(_, layer)| !layer.locked)
            }
            LayerAction::Move(id, index) => find(id).is_some() && *index < layers.len(),
            LayerAction::MergeDown(id) => find(id).is_some_and(|(index, layer)| {
                index > 0
                    && layer.is_open()
                    && layers[index - 1].is_open()
                    && !self.would_erase_paint(layer.id, layers[index - 1].id)
            }),
            LayerAction::MoveSelectionTo(id) => {
                find(id).is_some_and(|(_, layer)| layer.is_open())
                    && *id != self.store.active_layer().id
                    && !self.nothing_selected()
            }
        }
    }

    /// Erased watercolor is a stroke of its own, which would also cut the paint of the layer below.
    fn would_erase_paint(&self, upper: LayerId, lower: LayerId) -> bool {
        let options = |id| {
            self.store.layer_keys(id).into_iter().filter_map(|key| {
                let options = self.store.get_stroke_ref(key)?.watercolor_options()?;
                Some(options.erases)
            })
        };
        options(upper).any(|erases| erases) && options(lower).next().is_some()
    }

    /// Does nothing if [Self::can_apply_layer_action] is false.
    pub fn apply_layer_action(&mut self, action: LayerAction) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();
        if !self.can_apply_layer_action(&action) {
            return widget_flags;
        }
        let selection = self.store.selection_keys_w_connectors();
        if self.interrupts_pen(&action) {
            // Finishes what is being drawn or typed while its layer is still the active one.
            widget_flags |= self.reinstall_pen_current_style();
            self.diagram_deselect_all();
            widget_flags |= self.current_pen_update_state() | self.finish_temporary_selector();
        }
        widget_flags.redraw = true;
        if let LayerAction::Select(id) = action {
            self.store.set_active_layer(id);
            return widget_flags;
        }

        self.change_layers(action, &selection);
        widget_flags |= self.doc_resize_autoexpand() | self.record(Instant::now());
        widget_flags.store_modified = true;
        widget_flags
    }

    fn interrupts_pen(&self, action: &LayerAction) -> bool {
        match action {
            LayerAction::Rename(..) | LayerAction::Move(..) => false,
            LayerAction::SetVisible(id, _) | LayerAction::SetLocked(id, _) => {
                *id == self.store.active_layer().id
            }
            _ => true,
        }
    }

    fn change_layers(&mut self, action: LayerAction, selection: &[StrokeKey]) {
        let mut layers = Layers::clone(self.store.layers());
        let mut active = None;
        match action {
            LayerAction::Select(_) => return,
            LayerAction::Add { name } => {
                let layer = DrawingLayer::new(LayerId::random(), Layers::clean_name(&name));
                active = Some(layer.id);
                let below = layers.index(self.store.active_layer().id).unwrap_or(0);
                layers.insert(below + 1, layer);
            }
            LayerAction::Remove(id) => {
                let keys = self.store.layer_keys(id);
                self.store.set_trashed_keys(&keys, true);
                layers.remove(id);
            }
            LayerAction::Rename(id, name) => {
                if let Some(layer) = layers.get_mut(id) {
                    layer.name = Layers::clean_name(&name);
                }
            }
            LayerAction::Move(id, index) => {
                if let Some(layer) = layers.remove(id) {
                    layers.insert(index, layer);
                }
            }
            LayerAction::SetVisible(id, visible) => {
                if let Some(layer) = layers.get_mut(id) {
                    layer.visible = visible;
                }
            }
            LayerAction::SetLocked(id, locked) => {
                if let Some(layer) = layers.get_mut(id) {
                    layer.locked = locked;
                }
            }
            LayerAction::Duplicate { id, name } => {
                let copy = DrawingLayer::new(LayerId::random(), Layers::clean_name(&name));
                active = Some(copy.id);
                let copies = self.store.copy_layer(id, copy.id);
                self.remap_duplicate_ids(&copies);
                layers.insert(layers.index(id).map_or(0, |index| index + 1), copy);
            }
            LayerAction::MergeDown(id) => {
                if let Some(below) = layers.index(id).and_then(|index| index.checked_sub(1)) {
                    let below = layers[below].id;
                    self.merge_strokes(id, below);
                    layers.remove(id);
                    active = Some(below);
                }
            }
            LayerAction::MoveSelectionTo(id) => {
                for &key in selection {
                    let kind = self.store.layer(key).unwrap_or_default();
                    self.store.move_to_layer(key, kind, id);
                }
            }
        }
        if layers != **self.store.layers() {
            self.store.set_layers(Arc::new(layers));
        }
        if let Some(active) = active {
            self.store.set_active_layer(active);
        }
    }

    fn merge_strokes(&mut self, upper: LayerId, lower: LayerId) {
        let covered: Vec<Aabb> = self
            .store
            .layer_keys(lower)
            .into_iter()
            .filter(|&key| self.store.layer(key) != Some(StrokeLayer::Image))
            .filter_map(|key| self.store.stroke_bounds(key))
            .collect();
        for key in self.store.layer_keys(upper) {
            let bounds = self.store.stroke_bounds(key);
            let kind = match self.store.layer(key).unwrap_or_default() {
                // Images are below all strokes of their layer, but this one covered some of them.
                StrokeLayer::Image
                    if bounds.is_some_and(|image| covered.iter().any(|b| b.intersects(&image))) =>
                {
                    StrokeLayer::default()
                }
                kind => kind,
            };
            self.store.move_to_layer(key, kind, lower);
        }
    }

    /// Stops the pen if the active layer became hidden or locked without a [LayerAction].
    pub(super) fn leave_closed_layer(&mut self) -> WidgetFlags {
        if self.store.active_layer().is_open() {
            return WidgetFlags::default();
        }
        self.reinstall_pen_current_style()
    }

    /// Takes over the layers of the other people working on the document.
    pub fn collab_set_layers(&mut self, layers: Layers) -> WidgetFlags {
        if layers == **self.store.layers() {
            return WidgetFlags::default();
        }
        let before = self.store.active_layer().clone();
        self.store.set_layers(Arc::new(layers));
        self.store.ensure_layers_of_strokes();
        let mut widget_flags = WidgetFlags::default();
        if self.store.active_layer().id != before.id || !self.store.active_layer().is_open() {
            self.diagram_deselect_all();
            widget_flags |= self.reinstall_pen_current_style();
        }
        widget_flags.redraw = true;
        widget_flags
    }

    /// The kind of the stroke within its layer and the layer.
    pub fn collab_stroke_place(&self, key: StrokeKey) -> Option<(StrokeLayer, LayerId)> {
        self.store.place(key)
    }

    /// Puts the stroke of another person where it belongs. Unknown layers are added.
    pub fn collab_place_stroke(&mut self, key: StrokeKey, kind: StrokeLayer, id: LayerId) {
        let id = self.store.ensure_layer(id);
        if self.store.place(key) != Some((kind, id)) {
            self.store.with_suppressed_changes(|store| {
                store.move_to_layer(key, kind, id);
                super::fill::put_below_outline(store, key);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::EngineSnapshot;
    use crate::engine::export::{DocExportFormat, DocExportPrefs};
    use crate::fileformats::{FileFormatLoader, xoppformat::XoppFile};
    use crate::pens::PenStyle;
    use crate::pens::pensconfig::brushconfig::BrushStyle;
    use crate::pens::pensconfig::eraserconfig::EraserStyle;
    use crate::pens::pensconfig::selectorconfig::SelectorStyle;
    use crate::pens::pensconfig::toolsconfig::ToolStyle;
    use crate::strokes::{BitmapImage, BrushStroke, Stroke};
    use p2d::math::Vector2;
    use rnote_compose::penevent::PenEvent;
    use rnote_compose::penpath::Element;
    use rnote_compose::style::smooth::SmoothOptions;
    use rnote_compose::{Color, PenPath, Style};
    use std::time::Duration;

    fn line(from: (f64, f64), to: (f64, f64)) -> Vec<Vector2> {
        let (from, to) = (Vector2::new(from.0, from.1), Vector2::new(to.0, to.1));
        let point = |i| from.lerp(to, f64::from(i) / 40.);
        (0..=40).map(point).collect()
    }

    fn drag(engine: &mut Engine, points: &[Vector2]) -> WidgetFlags {
        let start = Instant::now() - Duration::from_secs(10);
        let mut flags = WidgetFlags::default();
        for (i, &pos) in points.iter().enumerate() {
            let (element, modifier_keys) = (Element::new(pos, 0.5), Default::default());
            let event = PenEvent::Down {
                element,
                modifier_keys,
            };
            let time = start + Duration::from_millis(8 * i as u64);
            flags |= engine.handle_pen_event(event, None, time).1;
        }
        let event = PenEvent::Up {
            element: Element::new(points[points.len() - 1], 0.5),
            modifier_keys: Default::default(),
        };
        flags | engine.handle_pen_event(event, None, Instant::now()).1
    }

    fn act(engine: &mut Engine, action: LayerAction) {
        assert!(engine.can_apply_layer_action(&action), "{action:?}");
        let _ = engine.apply_layer_action(action);
    }

    fn add(engine: &mut Engine, name: &str) -> LayerId {
        let name = name.to_owned();
        act(engine, LayerAction::Add { name });
        engine.active_layer().id
    }

    fn ink(color: Color, highlighter: bool) -> Stroke {
        let mut options = SmoothOptions::default();
        options.stroke_color = Some(color);
        options.stroke_width = 6.;
        options.merge_highlights = highlighter;
        let elements = line((100., 100.), (300., 100.));
        let path = PenPath::try_from_elements(elements.into_iter().map(|p| Element::new(p, 0.5)));
        let style = Style::Smooth(options);
        Stroke::BrushStroke(BrushStroke::from_penpath(path.unwrap(), style))
    }

    /// Three layers with a line at the same place on each of them. The middle one is active.
    fn stack() -> (Engine, [LayerId; 3]) {
        let mut engine = Engine::default();
        let _ = engine.camera_set_size(Vector2::new(800., 600.));
        let bottom = engine.active_layer().id;
        engine.store.insert_stroke(ink(Color::RED, false), None);
        let middle = add(&mut engine, "middle");
        engine.store.insert_stroke(ink(Color::GREEN, false), None);
        let top = add(&mut engine, "top");
        engine.store.insert_stroke(ink(Color::BLUE, false), None);
        act(&mut engine, LayerAction::Select(middle));
        let _ = engine.record(Instant::now());
        (engine, [bottom, middle, top])
    }

    /// Everything that is drawn and in which order.
    fn state(engine: &Engine) -> (Layers, Vec<(StrokeKey, (StrokeLayer, LayerId), Stroke)>) {
        let keys = engine.store.stroke_keys_as_stacked().into_iter();
        let strokes = keys.map(|key| {
            let stroke = engine.store.get_stroke_ref(key).unwrap().clone();
            (key, engine.store.place(key).unwrap(), stroke)
        });
        (engine.layers().clone(), strokes.collect())
    }

    fn debug(engine: &Engine) -> String {
        format!("{:?}", state(engine))
    }

    fn colors(engine: &Engine, keys: &[StrokeKey]) -> Vec<Color> {
        let strokes = engine.store.get_strokes_ref(keys).into_iter();
        strokes
            .map(|stroke| match stroke {
                Stroke::BrushStroke(b) => b.style.stroke_color().unwrap(),
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    #[test]
    fn documents_without_layers_stay_as_they_are() {
        let mut engine = Engine::default();
        engine.store.insert_stroke(ink(Color::RED, false), None);
        engine
            .store
            .insert_stroke(ink(Color::BLUE, false), Some(StrokeLayer::Highlighter));
        engine.store.insert_stroke(ink(Color::GREEN, false), None);
        let file = serde_json::to_value(engine.take_snapshot()).unwrap();
        assert!(!file.to_string().contains("layers"));
        assert!(!file.to_string().contains("drawing_layer"));
        assert!(!file.to_string().contains("active_layer"));

        let mut reopened = Engine::default();
        let _ = reopened.load_snapshot(serde_json::from_value(file.clone()).unwrap());
        assert!(reopened.layers().is_default());
        let keys = reopened.store.stroke_keys_as_rendered();
        assert_eq!(
            colors(&reopened, &keys),
            [Color::RED, Color::GREEN, Color::BLUE]
        );
        let again = serde_json::to_value(reopened.take_snapshot()).unwrap();
        for part in ["stroke_components", "chrono_components"] {
            assert_eq!(again[part], file[part]);
        }
        assert_eq!(
            again.as_object().unwrap().len(),
            file.as_object().unwrap().len()
        );
    }

    #[test]
    fn layers_are_saved() {
        let (mut engine, [bottom, middle, top]) = stack();
        act(&mut engine, LayerAction::SetVisible(top, false));
        act(&mut engine, LayerAction::SetLocked(bottom, true));
        act(&mut engine, LayerAction::Move(top, 0));
        let mut file = serde_json::to_value(engine.take_snapshot()).unwrap();
        let mut reopened = Engine::default();
        let snapshot: EngineSnapshot = serde_json::from_value(file.clone()).unwrap();
        let _ = reopened.load_snapshot(snapshot);
        assert_eq!(reopened.layers(), engine.layers());
        assert_eq!(reopened.active_layer().id, middle);
        assert_eq!(debug(&reopened), debug(&engine));

        // Strokes on a layer that is missing in the list are not lost.
        file["layers"]
            .as_array_mut()
            .unwrap()
            .retain(|layer| layer["id"] != top.0);
        let _ = reopened.load_snapshot(serde_json::from_value(file).unwrap());
        assert_eq!(reopened.layers().index(top), Some(2));
        assert_eq!(reopened.store.stroke_keys_as_rendered().len(), 3);
    }

    #[test]
    fn erasing_only_touches_the_active_layer() {
        for (style, pieces) in [
            (EraserStyle::TrashCollidingStrokes, 0),
            (EraserStyle::SplitCollidingStrokes, 2),
        ] {
            let (mut engine, [bottom, middle, top]) = stack();
            let before = debug(&engine);
            engine.config.write().pens_config.eraser_config.style = style;
            let _ = engine.change_pen_style(PenStyle::Eraser);
            let _ = drag(&mut engine, &line((200., 60.), (200., 140.)));
            let n = |id| engine.store.layer_keys(id).len();
            assert_eq!([bottom, middle, top].map(n), [1, pieces, 1], "{style:?}");
            assert_eq!(
                colors(&engine, &engine.store.stroke_keys_as_rendered()).first(),
                Some(&Color::RED)
            );
            assert_eq!(engine.store.stroke_keys_as_rendered().len(), 2 + pieces);

            let _ = engine.undo(Instant::now());
            assert_eq!(debug(&engine), before);
        }
    }

    #[test]
    fn scribbling_only_erases_the_active_layer() {
        let (mut engine, [bottom, middle, top]) = stack();
        {
            let brush = &mut engine.config.write().pens_config.brush_config;
            brush.scribble_to_erase = true;
        }
        let zigzag: Vec<_> = (0..8)
            .flat_map(|pass| {
                let x = 160. + f64::from(pass) * 10.;
                let side = if pass % 2 == 0 { 40. } else { -40. };
                line((x, 100. - side), (x + 10., 100. + side))
            })
            .collect();
        let _ = drag(&mut engine, &zigzag);
        let n = |id| engine.store.layer_keys(id).len();
        assert_eq!([bottom, middle, top].map(n), [1, 0, 1]);
    }

    #[test]
    fn selecting_and_moving_space_only_touch_the_active_layer() {
        let (mut engine, [_, middle, _]) = stack();
        let own = engine.store.layer_keys(middle);
        let _ = engine.select_all_strokes();
        assert_eq!(engine.store.selection_keys_as_rendered(), own);
        let _ = engine.deselect_all_strokes();
        for style in [
            SelectorStyle::Polygon,
            SelectorStyle::Rectangle,
            SelectorStyle::Single,
            SelectorStyle::IntersectingPath,
        ] {
            engine.config.write().pens_config.selector_config.style = style;
            let _ = engine.change_pen_style(PenStyle::Brush);
            let _ = engine.change_pen_style(PenStyle::Selector);
            let path = match style {
                SelectorStyle::Polygon => [
                    line((60., 60.), (340., 60.)),
                    line((340., 60.), (340., 140.)),
                    line((340., 140.), (60., 140.)),
                ]
                .concat(),
                SelectorStyle::Rectangle => line((60., 60.), (340., 140.)),
                SelectorStyle::Single => vec![Vector2::new(200., 100.); 3],
                SelectorStyle::IntersectingPath => line((200., 60.), (200., 140.)),
            };
            let _ = drag(&mut engine, &path);
            assert_eq!(engine.store.selection_keys_as_rendered(), own, "{style:?}");
        }

        let _ = engine.change_pen_style(PenStyle::Tools);
        engine.config.write().pens_config.tools_config.style = ToolStyle::VerticalSpace;
        let _ = drag(&mut engine, &line((400., 50.), (400., 90.)));
        let top_edge = |key| engine.store.stroke_bounds(key).unwrap().mins.y;
        let moved: Vec<_> = engine
            .store
            .stroke_keys_as_rendered()
            .into_iter()
            .filter(|&key| top_edge(key) > 110.)
            .collect();
        assert_eq!(moved, own);
    }

    #[test]
    fn no_tool_changes_a_closed_layer() {
        for hidden in [false, true] {
            let (mut engine, [_, middle, _]) = stack();
            act(
                &mut engine,
                if hidden {
                    LayerAction::SetVisible(middle, false)
                } else {
                    LayerAction::SetLocked(middle, true)
                },
            );
            let before = debug(&engine);
            engine.config.write().pens_config.tools_config.style = ToolStyle::VerticalSpace;
            for style in [
                PenStyle::Brush,
                PenStyle::Shaper,
                PenStyle::Typewriter,
                PenStyle::Eraser,
                PenStyle::Selector,
                PenStyle::Tools,
            ] {
                let _ = engine.change_pen_style(style);
                let flags = drag(&mut engine, &line((200., 60.), (210., 140.)));
                assert!(flags.layer_closed, "{style:?}");
                assert_eq!(debug(&engine), before, "{style:?}");
            }
            let _ = engine.select_all_strokes();
            assert!(engine.nothing_selected());
            assert!(engine.insert_text("text".to_owned(), None).layer_closed);
            let content = engine.extract_document_content();
            let resize = crate::strokes::resize::ImageSizeOption::RespectOriginalSize;
            let flags = engine.insert_stroke_content(content, Vector2::ZERO, resize);
            assert!(flags.layer_closed);
            let imported = vec![(ink(Color::BLACK, false), None)];
            assert!(
                engine
                    .import_generated_content(imported, false)
                    .layer_closed
            );
            assert_eq!(debug(&engine), before);

            for action in [LayerAction::Remove(middle), LayerAction::MergeDown(middle)] {
                assert_eq!(
                    engine.can_apply_layer_action(&action),
                    hidden && matches!(action, LayerAction::Remove(_))
                );
            }
        }
    }

    #[test]
    fn every_action_can_be_undone_and_redone() {
        for action in 0..9 {
            let (mut engine, ids) = stack();
            let name = "other".to_owned();
            let action = match action {
                0 => LayerAction::Add { name },
                1 => LayerAction::Remove(ids[1]),
                2 => LayerAction::Rename(ids[1], name),
                3 => LayerAction::Move(ids[1], 2),
                4 => LayerAction::SetVisible(ids[1], false),
                5 => LayerAction::SetLocked(ids[1], true),
                6 => LayerAction::Duplicate { id: ids[1], name },
                7 => LayerAction::MergeDown(ids[1]),
                _ => {
                    let keys = engine.store.layer_keys(ids[1]);
                    engine.store.set_selected_keys(&keys, true);
                    let _ = engine.record(Instant::now());
                    LayerAction::MoveSelectionTo(ids[2])
                }
            };
            let before = debug(&engine);
            act(&mut engine, action.clone());
            let after = debug(&engine);
            assert_ne!(before, after, "{action:?}");
            engine.store.assert_bounds_in_sync();
            // Deselecting is a step of its own, as with every other tool.
            let _ = engine.undo(Instant::now());
            assert_eq!(debug(&engine), before, "{action:?}");
            let _ = engine.redo(Instant::now());
            assert_eq!(debug(&engine), after, "{action:?}");
        }
    }

    #[test]
    fn hidden_layers_are_not_exported() {
        let (mut engine, [_, _, top]) = stack();
        let count = |engine: &Engine| {
            let svg = engine.extract_document_content();
            let svg = svg.gen_svg(false, false, false, 0.).unwrap().unwrap();
            let thumbnail = engine.extract_thumbnail_content(Vector2::splat(400.));
            let prefs = DocExportPrefs {
                export_format: DocExportFormat::Xopp,
                ..Default::default()
            };
            let xopp = engine.export_doc("title".to_owned(), Some(prefs));
            let xopp = futures::executor::block_on(xopp).unwrap().unwrap();
            let xopp = XoppFile::load_from_bytes(&xopp).unwrap();
            let layers = &xopp.xopp_root.pages[0].layers;
            [
                svg.svg_data.matches("<path").count(),
                thumbnail.strokes.len(),
                layers.len(),
                layers.iter().map(|layer| layer.strokes.len()).sum(),
            ]
        };
        assert_eq!(count(&engine), [6, 3, 3, 3]);
        act(&mut engine, LayerAction::SetVisible(top, false));
        assert_eq!(count(&engine), [4, 2, 2, 2]);
    }

    #[test]
    fn layers_are_drawn_from_the_bottom_to_the_top() {
        let (mut engine, [bottom, middle, top]) = stack();
        let shown = |engine: &Engine| colors(engine, &engine.store.stroke_keys_as_rendered());
        assert_eq!(shown(&engine), [Color::RED, Color::GREEN, Color::BLUE]);
        act(&mut engine, LayerAction::Move(bottom, 2));
        assert_eq!(shown(&engine), [Color::GREEN, Color::BLUE, Color::RED]);
        act(&mut engine, LayerAction::SetVisible(top, false));
        assert_eq!(shown(&engine), [Color::GREEN, Color::RED]);
        act(&mut engine, LayerAction::Select(bottom));
        act(&mut engine, LayerAction::SetVisible(top, true));
        act(&mut engine, LayerAction::MergeDown(bottom));
        assert_eq!(shown(&engine), [Color::GREEN, Color::BLUE, Color::RED]);
        assert_eq!(engine.active_layer().id, top);
        assert_eq!(engine.store.layer_keys(middle).len(), 1);
    }

    #[test]
    fn a_merged_image_still_covers_the_strokes_below_it() {
        let (mut engine, [bottom, middle, _]) = stack();
        let png = image::RgbaImage::from_pixel(4, 4, image::Rgba([9, 9, 9, 255]));
        let mut bytes = std::io::Cursor::new(vec![]);
        png.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let mut image = |x| {
            let bytes = bytes.get_ref();
            let resize = crate::strokes::resize::ImageSizeOption::RespectOriginalSize;
            let image = BitmapImage::from_image_bytes(bytes, Vector2::new(x, 98.), resize);
            let image = Stroke::BitmapImage(image.unwrap());
            engine.store.insert_stroke(image, None)
        };
        let (covering, beside) = (image(200.), image(500.));
        act(&mut engine, LayerAction::MergeDown(middle));
        let place = |key| engine.store.place(key).unwrap();
        assert_eq!(place(covering), (StrokeLayer::UserLayer(0), bottom));
        assert_eq!(place(beside), (StrokeLayer::Image, bottom));
    }

    #[test]
    fn merged_highlights_of_different_layers_are_drawn_separately() {
        let mut engine = Engine::default();
        let _ = engine.camera_set_size(Vector2::new(800., 600.));
        let yellow = Color::new(1., 1., 0., 0.4);
        engine.store.insert_stroke(ink(yellow, true), None);
        let n_textures = |engine: &Engine| {
            let bounds = Aabb::new(Vector2::ZERO, Vector2::new(800., 600.));
            let commands = engine.render_frame(bounds).commands;
            let is_texture = |c: &&_| matches!(c, rnote_frame::Command::Texture { .. });
            commands.iter().filter(is_texture).count()
        };
        let single = n_textures(&engine);
        engine.store.insert_stroke(ink(yellow, true), None);
        assert_eq!(n_textures(&engine), single);
        let top = add(&mut engine, "top");
        engine.store.insert_stroke(ink(yellow, true), None);
        let both = n_textures(&engine);
        assert!(both > single);
        act(&mut engine, LayerAction::SetVisible(top, false));
        assert_eq!(n_textures(&engine), single);
    }

    #[test]
    fn watercolor_of_different_layers_does_not_mix() {
        let mut engine = Engine::default();
        let size = Vector2::new(600., 400.);
        let _ = engine.camera_set_size(size);
        let brush = |engine: &Engine| {
            let pens = &mut engine.config.write().pens_config;
            pens.brush_config.select(BrushStyle::Watercolor);
            pens.eraser_config.style = EraserStyle::SplitCollidingStrokes;
        };
        brush(&engine);
        let render = |engine: &Engine| {
            engine.render_frame(Aabb::new(Vector2::ZERO, size));
        };
        let wait = |engine: &mut Engine| {
            render(engine);
            while engine.is_watercolor_changing() {
                engine.step_watercolor();
                render(engine);
            }
        };
        let pixels = |engine: &Engine, id: LayerId| {
            let paintings = engine.watercolor.lock().unwrap();
            paintings[&id].pixels()
        };

        let bottom = engine.active_layer().id;
        let _ = drag(&mut engine, &line((100., 100.), (300., 100.)));
        wait(&mut engine);
        let below = pixels(&engine, bottom);

        let top = add(&mut engine, "top");
        let _ = drag(&mut engine, &line((200., 50.), (200., 200.)));
        wait(&mut engine);
        assert!(pixels(&engine, bottom) == below);
        let above = pixels(&engine, top);

        let _ = engine.change_pen_style(PenStyle::Eraser);
        let _ = drag(&mut engine, &line((150., 100.), (250., 100.)));
        wait(&mut engine);
        assert!(pixels(&engine, bottom) == below);
        assert!(pixels(&engine, top) != above);
        // The erased part would also cut the paint below.
        assert!(!engine.can_apply_layer_action(&LayerAction::MergeDown(top)));

        let _ = engine.undo(Instant::now());
        wait(&mut engine);
        assert!(pixels(&engine, top) == above);
    }
}
