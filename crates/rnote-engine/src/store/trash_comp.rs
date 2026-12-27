// Imports
use super::change::StrokeChange;
use super::chrono_comp::StrokeLayer;
use super::{StrokeKey, StrokeStore};
use crate::WidgetFlags;
use crate::strokes::{BrushStroke, FillStroke, ShapeStroke, Stroke};
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::shapes::Shapeable;
use rnote_compose::style::{smooth::SmoothOptions, textured::Medium};
use rnote_compose::{PenPath, Style};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default, rename = "trash_component")]
pub struct TrashComponent {
    #[serde(rename = "trashed")]
    pub trashed: bool,
}

impl Default for TrashComponent {
    fn default() -> Self {
        Self { trashed: false }
    }
}

/// Systems that are related to trashing.
impl StrokeStore {
    /// Rebuild the slotmap with empty trash components with the keys returned from the stroke components.
    pub(crate) fn rebuild_trash_components_slotmap(&mut self) {
        self.trash_components = Arc::new(slotmap::SecondaryMap::new());
        self.stroke_components.keys().for_each(|key| {
            Arc::make_mut(&mut self.trash_components).insert(key, TrashComponent::default());
        });
    }

    /// Ability if trashing is supported.
    #[allow(unused)]
    pub(crate) fn can_trash(&self, key: StrokeKey) -> bool {
        self.trash_components.get(key).is_some()
    }

    pub(crate) fn trashed(&self, key: StrokeKey) -> Option<bool> {
        self.trash_components.get(key).map(|t| t.trashed)
    }

    pub(crate) fn set_trashed(&mut self, key: StrokeKey, trash: bool) {
        let mut changed = false;
        if let Some(trash_comp) = Arc::make_mut(&mut self.trash_components).get_mut(key) {
            if trash_comp.trashed != trash {
                trash_comp.trashed = trash;
                changed = true;
            }
            self.update_chrono_to_last(key);
        }
        if changed {
            self.push_change(if trash {
                StrokeChange::Removed { key }
            } else {
                StrokeChange::Restored { key }
            });
        }
    }

    pub(crate) fn set_trashed_keys(&mut self, keys: &[StrokeKey], trash: bool) {
        keys.iter().for_each(|&key| {
            self.set_selected(key, false);
            self.set_trashed(key, trash);
            self.update_chrono_to_last(key);
        });
    }

    pub(crate) fn trashed_keys_unordered(&self) -> Vec<StrokeKey> {
        self.stroke_components
            .keys()
            .filter(|&key| self.trashed(key).unwrap_or(false))
            .collect()
    }

    /// Removes all trashed strokes permanently from the store.
    #[allow(unused)]
    pub(crate) fn remove_trashed_strokes(&mut self) -> Vec<Stroke> {
        self.trashed_keys_unordered()
            .into_iter()
            .filter_map(|k| self.remove_stroke(k))
            .collect()
    }

    fn stroke_keys_below_eraser(&self, eraser_bounds: Aabb, viewport: Aabb) -> Vec<StrokeKey> {
        let mut keys = self.stroke_keys_as_rendered_intersecting_bounds(eraser_bounds);
        keys.retain(|&key| {
            self.can_edit(key)
                && self
                    .stroke_components
                    .get(key)
                    .is_some_and(|stroke| stroke.bounds().intersects(&viewport))
        });
        keys
    }

    /// Trash strokes that collide with the given bounds.
    pub(crate) fn trash_colliding_strokes(
        &mut self,
        eraser_bounds: Aabb,
        viewport: Aabb,
    ) -> WidgetFlags {
        let mut widget_flags = WidgetFlags::default();

        self.stroke_keys_below_eraser(eraser_bounds, viewport)
            .into_iter()
            .for_each(|key| {
                let mut trash_current_stroke = false;

                if let Some(stroke) = self.stroke_components.get(key) {
                    trash_current_stroke = stroke.is_erasable() && touches(stroke, eraser_bounds);
                }

                if trash_current_stroke {
                    self.set_trashed(key, true);
                    widget_flags.store_modified = true;
                    widget_flags.resize = true;
                }
            });

        widget_flags
    }

    /// Remove colliding stroke segments with the given bounds.
    /// The stroke is then split. Strokes that don't have segments are trashed completely.
    /// Watercolor is left to [Self::touches_watercolor], as its parts would be painted anew, and
    /// fills to [Self::erase_from_fills].
    ///
    /// Returns the keys of all created or modified strokes.
    ///
    /// The returned strokes need to update their rendering.
    pub(crate) fn split_colliding_strokes(
        &mut self,
        eraser_bounds: Aabb,
        viewport: Aabb,
    ) -> (Vec<StrokeKey>, WidgetFlags) {
        let mut widget_flags = WidgetFlags::default();
        let mut modified_keys = vec![];

        let new_strokes = self
            .stroke_keys_below_eraser(eraser_bounds, viewport)
            .into_iter()
            .flat_map(|key| {
                let Some(stroke) = self.stroke_components.get(key) else {
                    return vec![];
                };

                let Some(chrono_comp) = self.chrono_components.get(key) else {
                    return vec![];
                };

                let mut new_strokes = vec![];
                let mut trash_current_stroke = false;
                let mut leading = None;

                match &**stroke {
                    stroke if stroke.watercolor_options().is_some() => {}
                    Stroke::FillStroke(_) => {}
                    Stroke::BrushStroke(brushstroke) => {
                        if let Some(mut remains) = erase_path(&brushstroke.path, eraser_bounds) {
                            leading = remains.leading.take();
                            new_strokes.extend(
                                remains
                                    .detached_strokes(brushstroke)
                                    .map(|piece| (Stroke::BrushStroke(piece), chrono_comp.layer)),
                            );
                            trash_current_stroke = leading.is_none();
                            modified_keys.push(key);
                        }
                    }
                    Stroke::ShapeStroke(shapestroke) => {
                        if let Some(pieces) = erase_shape(shapestroke, eraser_bounds) {
                            new_strokes.extend(
                                pieces
                                    .into_iter()
                                    .map(|piece| (Stroke::BrushStroke(piece), chrono_comp.layer)),
                            );
                            trash_current_stroke = true;
                            modified_keys.push(key);
                        }
                    }
                    // What can't be split is erased as a whole
                    other => {
                        if other.is_erasable() && touches(other, eraser_bounds) {
                            trash_current_stroke = true;
                            modified_keys.push(key);
                        }
                    }
                }

                if trash_current_stroke {
                    self.set_trashed(key, true);
                    widget_flags.store_modified = true;
                    widget_flags.resize = true;
                } else if let Some(path) = leading
                    && let Some(Stroke::BrushStroke(brushstroke)) = self.get_stroke_mut(key)
                {
                    brushstroke.replace_path(path);
                }

                new_strokes
            })
            .collect::<Vec<(Stroke, StrokeLayer)>>();

        modified_keys.append(
            &mut new_strokes
                .into_iter()
                .map(|(new_stroke, layer)| self.insert_stroke(new_stroke, Some(layer)))
                .collect(),
        );

        if !modified_keys.is_empty() {
            widget_flags.store_modified = true;
            widget_flags.resize = true;
        }

        (modified_keys, widget_flags)
    }

    /// Cut fills and the ink around them with the same swept disk. Splitting a
    /// centerline instead would leave round caps sticking into the cut. Unfilled notes
    /// keep the cheaper, editable pen-path split.
    pub(crate) fn erase_from_fills(
        &mut self,
        from: Vector2,
        to: Vector2,
        radius: f64,
        viewport: Aabb,
        image_scale: f64,
    ) -> Vec<StrokeKey> {
        let bounds = Aabb::new(from.min(to), from.max(to)).loosened(radius);
        let keys = self.stroke_keys_below_eraser(bounds, viewport);
        // Look a pen width ahead: the eraser can reach the outside of a thick contour
        // before it touches the fill. Determine this before modifying the fill bounds.
        let width = keys
            .iter()
            .filter_map(|&key| match self.get_stroke_ref(key)? {
                Stroke::BrushStroke(b) => Some(b.style.stroke_width()),
                Stroke::ShapeStroke(s) => Some(s.style.stroke_width()),
                _ => None,
            })
            .fold(0.0, f64::max);
        let near_fill = width > 0.0 && self.stroke_keys_below_eraser(bounds.loosened(width), viewport)
            .into_iter().any(|key| matches!(self.get_stroke_ref(key), Some(Stroke::FillStroke(f)) if !f.is_ink));
        let mut erased = vec![];
        for key in keys {
            let Some(stroke) = self.get_stroke_ref(key) else {
                continue;
            };
            let mut paint = match stroke {
                Stroke::FillStroke(fill) => vec![fill.clone()],
                Stroke::BrushStroke(brush) if near_fill => {
                    if !brush.hitboxes().iter().any(|b| b.intersects(&bounds)) {
                        continue;
                    }
                    brush_paint(brush)
                }
                Stroke::ShapeStroke(shape) => shape_paint(shape, near_fill, bounds),
                _ => continue,
            };
            let mut changed = false;
            for part in &mut paint {
                changed |= part.erase(from, to, radius);
            }
            if !changed {
                continue;
            }
            erased.push(key);
            paint.retain(|p| !p.is_empty());
            let Some(top) = paint.pop() else {
                self.set_trashed(key, true);
                continue;
            };
            *self.get_stroke_mut(key).unwrap() = Stroke::FillStroke(top);
            self.update_geometry_for_stroke_keep_rendering(key);
            if let Some(bottom) = paint.pop() {
                // A shape with its own fill becomes two independently editable colors.
                let under = self.insert_stroke(Stroke::FillStroke(bottom), self.layer(key));
                self.move_below(under, key);
                self.set_rendering_dirty(key);
                self.regenerate_rendering_for_strokes(&[under, key], viewport, image_scale);
                erased.push(under);
            } else {
                self.erase_from_images(key, from, to, radius);
            }
        }
        erased
    }

    /// A fast gesture may cross a wash between input samples. Test the entire swept disk.
    pub(crate) fn touches_watercolor(
        &self,
        from: Vector2,
        to: Vector2,
        radius: f64,
        viewport: Aabb,
    ) -> bool {
        use geo::{Distance, Euclidean};
        let bounds = Aabb::new(from.min(to), from.max(to)).loosened(radius);
        let line = geo::Line::new(from.to_array(), to.to_array());
        self.stroke_keys_below_eraser(bounds, viewport)
            .into_iter()
            .filter_map(|key| self.stroke_components.get(key))
            .any(|stroke| {
                stroke.watercolor_options().is_some()
                    && stroke.is_erasable()
                    && stroke.hitboxes().into_iter().any(|b| {
                        if !b.intersects(&bounds) {
                            return false;
                        }
                        if from == to {
                            return from.distance(from.clamp(b.mins, b.maxs)) <= radius;
                        }
                        let rect = geo::Rect::new(b.mins.to_array(), b.maxs.to_array());
                        Euclidean.distance(&rect, &line) <= radius
                    })
            })
    }
}

fn brush_paint(brush: &BrushStroke) -> Vec<FillStroke> {
    match &brush.style {
        Style::Smooth(options) if !options.merge_highlights => {
            vec![FillStroke::from_paint(
                brush.path.ink_outline(options),
                brush.style.clone(),
                true,
            )]
        }
        Style::Textured(options)
            if !matches!(options.medium, Medium::Watercolor | Medium::Dots) =>
        {
            let tip = SmoothOptions {
                pressure_curve: options.pressure_curve,
                stroke_width: options.stroke_width,
                ..Default::default()
            };
            let mut ink =
                FillStroke::from_paint(brush.path.ink_outline(&tip), brush.style.clone(), true);
            ink.texture_path = Some(Box::new(brush.path.clone()));
            vec![ink]
        }
        _ => Vec::new(),
    }
}

/// Painted regions in drawing order. The stroke follows the shape's actual cap, join
/// and dash pattern rather than tracing it with a pressure-sensitive pen.
fn shape_paint(shape: &ShapeStroke, near_fill: bool, bounds: Aabb) -> Vec<FillStroke> {
    use rnote_compose::Shape;
    use rnote_compose::style::smooth::LineCap;
    let Style::Smooth(options) = &shape.style else {
        if near_fill
            && matches!(shape.style, Style::Textured(_))
            && shape.hitboxes().iter().any(|b| b.intersects(&bounds))
            && let [outline] = shape.outline_brushstrokes().as_slice()
        {
            return brush_paint(outline);
        }
        return Vec::new();
    };
    let mut paint = Vec::new();
    if let Some(color) = options.fill_color.filter(|c| c.a > 0.)
        && !matches!(
            shape.shape,
            Shape::Line(_) | Shape::Arrow(_) | Shape::Polyline(_)
        )
    {
        let mut style = options.clone();
        style.stroke_color = Some(color);
        style.fill_color = None;
        paint.push(FillStroke::from_paint(
            shape.outline_path(),
            Style::Smooth(style),
            false,
        ));
    } else if !near_fill || !shape.hitboxes().iter().any(|b| b.intersects(&bounds)) {
        return paint;
    }
    if options.stroke_color.is_some_and(|c| c.a > 0.) && options.stroke_width > 0. {
        let cap = match options.line_cap {
            LineCap::Straight => kurbo::Cap::Butt,
            LineCap::Rounded => kurbo::Cap::Round,
        };
        let line = &options.piet_stroke_style;
        let pen = kurbo::Stroke::new(options.stroke_width)
            .with_join(kurbo::Join::Round)
            .with_caps(cap)
            .with_dashes(line.dash_offset, line.dash_pattern.iter().copied());
        // Match the width-dependent head used when drawing the native arrow.
        let outline = match &shape.shape {
            Shape::Arrow(arrow) => arrow.to_kurbo(Some(options.stroke_width)),
            _ => shape.outline_path(),
        };
        let path = kurbo::stroke(outline, &pen, &Default::default(), 0.02);
        let mut style = options.clone();
        style.fill_color = None;
        paint.push(FillStroke::from_paint(path, Style::Smooth(style), true));
    }
    paint
}

/// Whether the circular eraser within the bounds reaches the stroke.
fn touches(stroke: &Stroke, eraser_bounds: Aabb) -> bool {
    // First check if the bounds intersect at all, avoiding unnecessary work
    if !eraser_bounds.intersects(&stroke.bounds()) {
        return false;
    }
    let center = eraser_bounds.center();
    let radius = eraser_bounds.extents().min_element() * 0.5;
    if let Stroke::FillStroke(fill) = stroke {
        return fill.touches_circle(center, radius);
    }
    stroke
        .hitboxes()
        .into_iter()
        .any(|hitbox| center.distance(center.clamp(hitbox.mins, hitbox.maxs)) <= radius)
}

/// What is left of a pen path after erasing a part of it.
struct Remains {
    /// The part which still begins where the path did.
    leading: Option<PenPath>,
    /// The other parts, with the number of segments of the path before each.
    detached: Vec<(usize, PenPath)>,
}

impl Remains {
    fn detached_strokes(self, erased: &BrushStroke) -> impl Iterator<Item = BrushStroke> {
        let mut style = erased.style.clone();
        let (mut start, mut skipped) = (erased.path.start, 0);
        self.detached.into_iter().map(move |(n_before, path)| {
            if let Style::Textured(options) = &mut style {
                options.skip(start, &erased.path.segments[skipped..n_before]);
            }
            (start, skipped) = (path.start, n_before);
            BrushStroke::from_penpath(path, style.clone())
        })
    }
}

/// Removes the segments within the eraser. Returns [None] if the path is not touched.
fn erase_path(path: &PenPath, eraser_bounds: Aabb) -> Option<Remains> {
    let radius = eraser_bounds.extents().min_element() * 0.5;
    let mut hits = path
        .hittest_circle(eraser_bounds.center(), radius, 0.0)
        .into_iter();
    let first_hit = hits.next()?;

    // The first segment of a detached part only provides its start, so it needs at least two
    let detach = |from: usize, to: usize| match &path.segments[from..to] {
        [first, rest @ ..] if !rest.is_empty() => Some((
            from + 1,
            PenPath::new_w_segments(first.end(), rest.to_vec()),
        )),
        _ => None,
    };
    let mut detached = Vec::new();
    let mut previous = first_hit;
    for hit in hits {
        detached.extend(detach(previous, hit));
        previous = hit;
    }
    detached.extend(detach(previous, path.segments.len()));

    // The leading part keeps the start, so a single segment suffices
    let leading = (first_hit > 0)
        .then(|| PenPath::new_w_segments(path.start, path.segments[..first_hit].to_vec()));
    Some(Remains { leading, detached })
}

/// Shapes can't have gaps, so an erased shape turns into the pen strokes left of its outline.
/// Returns [None] if the shape is not touched.
fn erase_shape(shapestroke: &ShapeStroke, eraser_bounds: Aabb) -> Option<Vec<BrushStroke>> {
    let outlines = shapestroke.outline_brushstrokes();
    let remains = outlines
        .iter()
        .map(|outline| erase_path(&outline.path, eraser_bounds))
        .collect::<Vec<_>>();
    if remains.iter().all(Option::is_none) {
        return None;
    }
    let pieces = outlines
        .into_iter()
        .zip(remains)
        .flat_map(|(outline, remains)| match remains {
            Some(mut remains) => remains
                .leading
                .take()
                .map(|path| BrushStroke::from_penpath(path, outline.style.clone()))
                .into_iter()
                .chain(remains.detached_strokes(&outline))
                .collect(),
            None => vec![outline],
        })
        .collect();
    Some(pieces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::render_comp::RenderCompState;
    use crate::strokes::shapestroke::ShapeStroke;
    use p2d::math::Vector2;
    use rnote_compose::Style;
    use rnote_compose::penpath::{Element, Segment};
    use rnote_compose::shapes::{Line, Shape};
    use rnote_compose::style::textured::TexturedOptions;

    #[test]
    fn splitting_a_shape_only_erases_what_the_eraser_covers() {
        let mut store = StrokeStore::default();
        let line = Shape::Line(Line {
            start: Vector2::new(0.0, 0.0),
            end: Vector2::new(100.0, 0.0),
        });
        store.insert_stroke(
            Stroke::ShapeStroke(ShapeStroke::new(line, Style::default())),
            None,
        );
        let eraser = |x| Aabb::new(Vector2::new(x - 5.0, -5.0), Vector2::new(x + 5.0, 5.0));
        let viewport = Aabb::new(Vector2::splat(-500.0), Vector2::splat(500.0));

        let (untouched, _) = store.split_colliding_strokes(eraser(500.0), viewport);
        assert!(untouched.is_empty());
        let _ = store.split_colliding_strokes(eraser(50.0), viewport);

        let keys = store.stroke_keys_as_rendered();
        let mut spans = store
            .get_strokes_ref(&keys)
            .iter()
            .map(|stroke| match stroke {
                Stroke::BrushStroke(brush) => brush.path.bounds(),
                other => panic!("unexpected {other:?}"),
            })
            .map(|bounds| (bounds.mins.x, bounds.maxs.x))
            .collect::<Vec<_>>();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        let [left, right] = spans[..] else {
            panic!("expected two pieces, got {spans:?}");
        };
        assert!(left.0 < 1.0 && left.1 < 50.0 && right.0 > 50.0 && right.1 > 99.0);
    }

    #[test]
    fn untouched_strokes_are_neither_copied_by_the_eraser_nor_rendered_by_undo() {
        let line = |y: f64| {
            let path = PenPath::new_w_segments(
                Element::new(Vector2::new(0.0, y), 0.5),
                [Segment::LineTo {
                    end: Element::new(Vector2::new(100.0, y), 0.5),
                }],
            );
            Stroke::BrushStroke(BrushStroke::from_penpath(path, Style::default()))
        };
        let mut store = StrokeStore::default();
        let touched = store.insert_stroke(line(0.0), None);
        let untouched = store.insert_stroke(line(50.0), None);
        let _ = store.record(std::time::Instant::now());
        let before = Arc::clone(&store.stroke_components[untouched]);
        let eraser = Aabb::new(Vector2::new(45.0, -5.0), Vector2::new(55.0, 5.0));
        let viewport = Aabb::new(Vector2::splat(-500.0), Vector2::splat(500.0));

        let (cut, _) = store.split_colliding_strokes(eraser, viewport);
        assert_eq!(cut.len(), 1);
        assert!(Arc::ptr_eq(&before, &store.stroke_components[untouched]));
        let _ = store.record(std::time::Instant::now());

        let is_dirty =
            |store: &StrokeStore, key| store.render_components[key].state == RenderCompState::Dirty;
        for key in [touched, untouched] {
            store.render_components[key].state = RenderCompState::Complete;
        }
        let _ = store.undo(std::time::Instant::now());
        assert!(is_dirty(&store, touched));
        assert!(!is_dirty(&store, untouched));
    }

    #[test]
    fn pieces_of_textured_strokes_know_where_they_were_cut() {
        let end = |i: i32| Segment::LineTo {
            end: Element::new(Vector2::new(f64::from(i), 0.0), 0.5),
        };
        let path = PenPath::new_w_segments(Element::new(Vector2::ZERO, 0.5), (1..=200).map(end));
        let style = Style::Textured(TexturedOptions::default());
        let mut store = StrokeStore::default();
        store.insert_stroke(
            Stroke::BrushStroke(BrushStroke::from_penpath(path, style)),
            None,
        );
        let viewport = Aabb::new(Vector2::splat(-500.0), Vector2::splat(500.0));
        for x in [50.0, 150.0, 100.0] {
            let eraser = Aabb::new(Vector2::new(x - 5.0, -5.0), Vector2::new(x + 5.0, 5.0));
            let _ = store.split_colliding_strokes(eraser, viewport);
        }

        let keys = store.stroke_keys_as_rendered();
        let pieces = store.get_strokes_ref(&keys);
        assert_eq!(pieces.len(), 4);
        for piece in pieces {
            let Stroke::BrushStroke(BrushStroke {
                path,
                style: Style::Textured(options),
                ..
            }) = piece
            else {
                panic!("unexpected {piece:?}");
            };
            assert!((options.start_distance - path.start.pos.x).abs() < 1e-6);
        }
    }

    #[test]
    fn fast_eraser_detects_a_wash_between_samples_without_extending_its_reach() {
        let mut store = StrokeStore::default();
        let style = Style::Textured(TexturedOptions {
            medium: Medium::Watercolor,
            stroke_width: 8.,
            ..Default::default()
        });
        let path =
            PenPath::try_from_elements([0., 50.].map(|y| Element::new(Vector2::new(30., y), 1.)))
                .unwrap();
        let brush = BrushStroke::from_penpath(path, style);
        store.insert_stroke(Stroke::BrushStroke(brush), None);
        let viewport = Aabb::new(Vector2::ZERO, Vector2::splat(500.));
        let sweep =
            |y| store.touches_watercolor(Vector2::new(5., y), Vector2::new(100., y), 5., viewport);
        assert!(sweep(30.));
        assert!(!sweep(65.));
    }
}
