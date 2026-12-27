// Imports
use super::PenBehaviour;
use super::PenStyle;
use super::pensconfig::eraserconfig::EraserStyle;
use crate::engine::{EngineView, EngineViewMut};
use crate::store::StrokeKey;
use crate::strokes::{BrushStroke, Stroke};
use crate::{DrawableOnDoc, WidgetFlags};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use piet::RenderContext;
use rnote_compose::Style;
use rnote_compose::eventresult::{EventPropagation, EventResult};
use rnote_compose::penevent::{PenEvent, PenProgress};
use rnote_compose::penpath::{Element, Segment};
use rnote_compose::style::PressureCurve;
use rnote_compose::style::textured::{Medium, TexturedOptions};
use std::collections::HashSet;
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
pub enum EraserState {
    Up,
    Proximity(Element),
    Down(Element),
}

#[derive(Clone, Debug)]
pub struct Eraser {
    pub(crate) state: EraserState,
    /// The stroke that erases watercolor, once there was some below.
    watercolor_eraser: Option<StrokeKey>,
    /// The fills whose images were only changed in place.
    fills: HashSet<StrokeKey>,
}

impl Default for Eraser {
    fn default() -> Self {
        Self {
            state: EraserState::Up,
            watercolor_eraser: None,
            fills: HashSet::new(),
        }
    }
}

impl Eraser {
    fn erase(&mut self, element: Element, engine_view: &mut EngineViewMut) -> WidgetFlags {
        let start = match self.state {
            EraserState::Down(last) => last,
            _ => element,
        };
        let config = &engine_view.config.pens_config.eraser_config;
        if config.style != EraserStyle::SplitCollidingStrokes {
            return erase(element, engine_view);
        }
        let viewport = engine_view.camera.viewport();
        let radius = config.eraser_bounds(element).extents().min_element() * 0.5;
        let fills = engine_view.store.erase_from_fills(
            start.pos,
            element.pos,
            radius,
            viewport,
            engine_view.camera.image_scale(),
        );
        let mut widget_flags = erase(element, engine_view);
        let config = &engine_view.config.pens_config.eraser_config;
        if !fills.is_empty() {
            widget_flags.store_modified = true;
            widget_flags.resize = true;
            self.fills.extend(fills);
        }
        if self.watercolor_eraser.is_none()
            && engine_view
                .store
                .touches_watercolor(start.pos, element.pos, radius, viewport)
        {
            let options = TexturedOptions {
                medium: Medium::Watercolor,
                stroke_width: config.width,
                erases: true,
                rest: config.watercolor_rest,
                stays_wet: config.watercolor_stays_wet,
                pressure_curve: PressureCurve::Const,
                ..Default::default()
            };
            let stroke = BrushStroke::new(start, Style::Textured(options));
            let key = engine_view
                .store
                .insert_stroke(Stroke::BrushStroke(stroke), None);
            self.watercolor_eraser = Some(key);
        }
        if let Some(key) = self.watercolor_eraser {
            let segments = vec![Segment::LineTo { end: element }];
            widget_flags.store_modified |= engine_view.store.append_brush_segments(key, segments);
        }
        widget_flags
    }

    /// Ends erasing, which is then a single step in the history.
    fn finish(&mut self, engine_view: &mut EngineViewMut) -> WidgetFlags {
        self.state = EraserState::Up;
        if let Some(key) = self.watercolor_eraser.take() {
            engine_view.store.update_geometry_for_stroke(key);
        }
        let fills: Vec<_> = self.fills.drain().collect();
        engine_view.store.set_rendering_dirty_for_strokes(&fills);
        engine_view.store.regenerate_rendering_for_strokes_threaded(
            engine_view.tasks_tx.clone(),
            &fills,
            engine_view.camera.viewport(),
            engine_view.camera.image_scale(),
        );
        engine_view.store.record(Instant::now())
    }
}

impl PenBehaviour for Eraser {
    fn init(&mut self, _engine_view: &EngineView) -> WidgetFlags {
        WidgetFlags::default()
    }

    fn deinit(&mut self) -> WidgetFlags {
        WidgetFlags::default()
    }

    fn style(&self) -> PenStyle {
        PenStyle::Eraser
    }

    fn update_state(&mut self, _engine_view: &mut EngineViewMut) -> WidgetFlags {
        WidgetFlags::default()
    }

    fn handle_event(
        &mut self,
        event: PenEvent,
        _now: Instant,
        engine_view: &mut EngineViewMut,
    ) -> (EventResult<PenProgress>, WidgetFlags) {
        let mut widget_flags = WidgetFlags::default();

        let event_result = match (self.state, event) {
            (EraserState::Up | EraserState::Proximity { .. }, PenEvent::Down { element, .. }) => {
                widget_flags |= self.erase(element, engine_view);
                self.state = EraserState::Down(element);
                EventResult {
                    handled: true,
                    propagate: EventPropagation::Stop,
                    progress: PenProgress::InProgress,
                }
            }
            (EraserState::Up | EraserState::Down { .. }, PenEvent::Proximity { element, .. }) => {
                if matches!(self.state, EraserState::Down(_)) {
                    widget_flags |= self.finish(engine_view);
                }
                self.state = EraserState::Proximity(element);
                EventResult {
                    handled: false,
                    propagate: EventPropagation::Proceed,
                    progress: PenProgress::Idle,
                }
            }
            (
                EraserState::Up,
                PenEvent::KeyPressed { .. } | PenEvent::Up { .. } | PenEvent::Cancel,
            ) => EventResult {
                handled: false,
                propagate: EventPropagation::Proceed,
                progress: PenProgress::Idle,
            },
            (EraserState::Down(_), PenEvent::Down { element, .. }) => {
                widget_flags |= self.erase(element, engine_view);
                self.state = EraserState::Down(element);
                EventResult {
                    handled: true,
                    propagate: EventPropagation::Stop,
                    progress: PenProgress::InProgress,
                }
            }
            (EraserState::Down { .. }, PenEvent::Up { element, .. }) => {
                widget_flags |= self.erase(element, engine_view);
                widget_flags |= self.finish(engine_view);
                EventResult {
                    handled: true,
                    propagate: EventPropagation::Stop,
                    progress: PenProgress::Finished,
                }
            }
            (EraserState::Down(_), PenEvent::KeyPressed { .. }) => EventResult {
                handled: false,
                propagate: EventPropagation::Proceed,
                progress: PenProgress::InProgress,
            },
            (EraserState::Proximity(_), PenEvent::Up { .. }) => {
                self.state = EraserState::Up;
                EventResult {
                    handled: false,
                    propagate: EventPropagation::Proceed,
                    progress: PenProgress::Idle,
                }
            }
            (EraserState::Proximity(_), PenEvent::Proximity { element, .. }) => {
                self.state = EraserState::Proximity(element);
                EventResult {
                    handled: false,
                    propagate: EventPropagation::Proceed,
                    progress: PenProgress::Idle,
                }
            }
            (EraserState::Proximity { .. } | EraserState::Down { .. }, PenEvent::Cancel) => {
                widget_flags |= self.finish(engine_view);
                EventResult {
                    handled: true,
                    propagate: EventPropagation::Stop,
                    progress: PenProgress::Finished,
                }
            }
            (EraserState::Proximity(_), PenEvent::KeyPressed { .. }) => EventResult {
                handled: false,
                propagate: EventPropagation::Proceed,
                progress: PenProgress::Idle,
            },
            (EraserState::Up, PenEvent::Text { .. }) => EventResult {
                handled: false,
                propagate: EventPropagation::Proceed,
                progress: PenProgress::Idle,
            },
            (EraserState::Proximity(_), PenEvent::Text { .. }) => EventResult {
                handled: false,
                propagate: EventPropagation::Proceed,
                progress: PenProgress::Idle,
            },
            (EraserState::Down(_), PenEvent::Text { .. }) => EventResult {
                handled: false,
                propagate: EventPropagation::Proceed,
                progress: PenProgress::InProgress,
            },
        };

        (event_result, widget_flags)
    }
}

impl DrawableOnDoc for Eraser {
    fn bounds_on_doc(&self, engine_view: &EngineView) -> Option<Aabb> {
        match &self.state {
            EraserState::Up => None,
            EraserState::Proximity(current_element) | EraserState::Down(current_element) => Some(
                engine_view
                    .config
                    .pens_config
                    .eraser_config
                    .eraser_bounds(*current_element)
                    .loosened(2.0 / engine_view.camera.total_zoom()),
            ),
        }
    }

    fn draw_on_doc(
        &self,
        cx: &mut rnote_render::RenderCx,
        engine_view: &EngineView,
    ) -> anyhow::Result<()> {
        cx.save().map_err(|e| anyhow::anyhow!("{e:?}"))?;

        match &self.state {
            EraserState::Up => {}
            EraserState::Proximity(current_element) | EraserState::Down(current_element) => {
                let bounds = engine_view
                    .config
                    .pens_config
                    .eraser_config
                    .eraser_bounds(*current_element);
                let center = kurbo::Point::new(bounds.center()[0], bounds.center()[1]);
                let radius = bounds.extents()[0].min(bounds.extents()[1]) * 0.5;
                let active = matches!(self.state, EraserState::Down(_));
                super::draw_footprint(cx, engine_view, center, radius, active);
            }
        }

        cx.restore().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        Ok(())
    }
}

fn erase(element: Element, engine_view: &mut EngineViewMut) -> WidgetFlags {
    // the widget_flags.store_modified flag is set in the `.trash_..()` methods
    let mut widget_flags = WidgetFlags::default();

    match &engine_view.config.pens_config.eraser_config.style {
        EraserStyle::TrashCollidingStrokes => {
            widget_flags |= engine_view.store.trash_colliding_strokes(
                engine_view
                    .config
                    .pens_config
                    .eraser_config
                    .eraser_bounds(element),
                engine_view.camera.viewport(),
            );
        }
        EraserStyle::SplitCollidingStrokes => {
            let (modified_strokes, wf) = engine_view.store.split_colliding_strokes(
                engine_view
                    .config
                    .pens_config
                    .eraser_config
                    .eraser_bounds(element),
                engine_view.camera.viewport(),
            );
            widget_flags |= wf;

            engine_view.store.regenerate_rendering_for_strokes(
                &modified_strokes,
                engine_view.camera.viewport(),
                engine_view.camera.image_scale(),
            );
        }
    }

    widget_flags
}
