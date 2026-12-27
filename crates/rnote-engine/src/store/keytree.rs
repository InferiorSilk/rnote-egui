// Imports
use super::StrokeKey;
use p2d::bounding_volume::Aabb;
use p2d::math::Vector2;
use rstar::primitives::GeomWithData;
use slotmap::SecondaryMap;

/// The rtree object that holds the bounds and [StrokeKey].
type KeyTreeObject = GeomWithData<rstar::primitives::Rectangle<[f64; 2]>, StrokeKey>;

#[derive(Debug, Default)]
/// A Rtree with [StrokeKey]'s as associated data.
///
/// Used for faster spatial queries.
pub(super) struct KeyTree {
    tree: rstar::RTree<KeyTreeObject, rstar::DefaultParams>,
    /// Finds the object of a key without searching the entire tree.
    bounds: SecondaryMap<StrokeKey, Aabb>,
}

impl KeyTree {
    /// Insert a new tree object with the given [StrokeKey] and bounds.
    pub(crate) fn insert_with_key(&mut self, key: StrokeKey, bounds: Aabb) {
        self.tree.insert(new_keytree_object(key, bounds));
        self.bounds.insert(key, bounds);
    }

    /// Removes the [KeyTreeObject] for the given key.
    pub(crate) fn remove_with_key(&mut self, key: StrokeKey) -> Option<KeyTreeObject> {
        let bounds = self.bounds.remove(key)?;

        self.tree.remove(&new_keytree_object(key, bounds))
    }

    /// Update the Tree with new bounds for the given key.
    ///
    /// Has to be called when the geometry of the stroke has changed.
    pub(crate) fn update_with_key(&mut self, key: StrokeKey, new_bounds: Aabb) {
        if self.bounds(key) == Some(new_bounds) {
            return;
        }
        self.remove_with_key(key);
        self.insert_with_key(key, new_bounds);
    }

    /// The bounds the stroke had when it was last inserted or updated.
    pub(crate) fn bounds(&self, key: StrokeKey) -> Option<Aabb> {
        self.bounds.get(key).copied()
    }

    /// Return the keys that intersect with the given bounds.
    pub(crate) fn keys_intersecting_bounds(&self, bounds: Aabb) -> Vec<StrokeKey> {
        self.tree
            .locate_in_envelope_intersecting(rstar::AABB::from_corners(
                [bounds.mins[0], bounds.mins[1]],
                [bounds.maxs[0], bounds.maxs[1]],
            ))
            .map(|object| object.data)
            .collect()
    }

    /// Return the keys that are completely contained in the given bounds.
    pub(crate) fn keys_in_bounds(&self, bounds: Aabb) -> Vec<StrokeKey> {
        self.tree
            .locate_in_envelope(rstar::AABB::from_corners(
                [bounds.mins[0], bounds.mins[1]],
                [bounds.maxs[0], bounds.maxs[1]],
            ))
            .map(|object| object.data)
            .collect()
    }

    /// Get containing bounds for the supplied keys.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (StrokeKey, Aabb)> {
        self.tree.iter().map(|geom| {
            let bounds = geom.geom();
            let lower = bounds.lower();
            let upper = bounds.upper();
            (
                geom.data,
                Aabb::new(
                    Vector2::new(lower[0], lower[1]),
                    Vector2::new(upper[0], upper[1]),
                ),
            )
        })
    }

    /// Rebuild the entire rtree from the given Vec of (key, bounds).
    pub(crate) fn rebuild_from_vec(&mut self, strokes: Vec<(StrokeKey, Aabb)>) {
        self.bounds = strokes.iter().copied().collect();
        let objects = strokes
            .into_iter()
            .map(|(key, bounds)| new_keytree_object(key, bounds))
            .collect();

        self.tree = rstar::RTree::bulk_load(objects);
    }

    ///  Clear the entire tree.
    pub(crate) fn clear(&mut self) {
        *self = Self::default()
    }
}

fn new_keytree_object(key: StrokeKey, bounds: Aabb) -> KeyTreeObject {
    KeyTreeObject::new(
        rstar::primitives::Rectangle::from_corners(
            [bounds.mins[0], bounds.mins[1]],
            [bounds.maxs[0], bounds.maxs[1]],
        ),
        key,
    )
}

#[cfg(test)]
mod tests {
    use crate::Engine;
    use crate::strokes::{BrushStroke, Stroke};
    use p2d::bounding_volume::Aabb;
    use p2d::math::Vector2;
    use rnote_compose::penpath::{Element, Segment};
    use rnote_compose::{PenPath, Style};
    use std::time::Instant;

    fn line(x: f64, y: f64) -> Stroke {
        let path = PenPath::try_from_elements(
            (0..20).map(|i| Element::new(Vector2::new(x + f64::from(i) * 5., y), 0.5)),
        )
        .unwrap();
        Stroke::BrushStroke(BrushStroke::from_penpath(path, Style::default()))
    }

    #[test]
    fn bounds_follow_edits_history_loading_and_collaboration() {
        let mut engine = Engine::default();
        let keys: Vec<_> = (0..40)
            .map(|i| {
                engine
                    .store
                    .insert_stroke(line(f64::from(i % 5) * 120., f64::from(i) * 30.), None)
            })
            .collect();
        let _ = engine.record(Instant::now());
        let viewport = Aabb::new(Vector2::splat(-1e4), Vector2::splat(1e4));

        type Edit<'a> = Box<dyn Fn(&mut Engine) + 'a>;
        let edits: Vec<Edit> = vec![
            Box::new(|e| e.store.translate_strokes(&keys[..2], Vector2::new(9., 5.))),
            Box::new(|e| e.store.rotate_strokes(&keys[1..3], 0.4, Vector2::ZERO)),
            Box::new(|e| e.store.scale_strokes(&keys[3..4], Vector2::new(2., 3.))),
            Box::new(|e| {
                let pivot = Vector2::new(50., 50.);
                e.store
                    .scale_strokes_with_pivot(&keys[4..5], Vector2::splat(0.5), pivot);
            }),
            Box::new(|e| e.store.set_trashed_keys(&keys[5..7], true)),
            Box::new(|e| {
                let eraser = Aabb::from_half_extents(Vector2::new(400., 240.), Vector2::splat(8.));
                let (modified, _) = e.store.split_colliding_strokes(eraser, viewport);
                assert!(!modified.is_empty());
                e.store.update_geometry_for_strokes(&modified);
            }),
            Box::new(|e| {
                e.store.set_selected_keys(&keys[9..11], true);
                let _ = e.duplicate_selection();
            }),
            // Most of the strokes, for which undoing rebuilds the index
            Box::new(|e| e.store.translate_strokes(&keys, Vector2::new(3., 0.))),
            Box::new(|e| {
                e.collab_insert_stroke(line(700., 10.), None);
            }),
            Box::new(|e| {
                assert!(e.collab_translate_stroke(keys[11], Vector2::new(7., 1.)));
            }),
            Box::new(|e| {
                let end = Element::new(Vector2::new(900., 900.), 0.5);
                assert!(e.collab_append_brush_segments(keys[12], vec![Segment::LineTo { end }]));
            }),
            Box::new(|e| {
                e.collab_replace_stroke(keys[13], line(33., 1200.));
            }),
            Box::new(|e| e.collab_remove_stroke(keys[14])),
        ];
        for edit in &edits {
            edit(&mut engine);
            engine.store.assert_bounds_in_sync();
            let _ = engine.record(Instant::now());
        }
        for _ in 0..2 {
            while engine.can_undo() {
                let _ = engine.undo(Instant::now());
                engine.store.assert_bounds_in_sync();
            }
            while engine.can_redo() {
                let _ = engine.redo(Instant::now());
                engine.store.assert_bounds_in_sync();
            }
        }

        let snapshot = engine.take_snapshot();
        let count = snapshot.stroke_components.len();
        let mut loaded = Engine::default();
        loaded.store.insert_stroke(line(1., 1.), None);
        let _ = loaded.load_snapshot(snapshot);
        loaded.store.assert_bounds_in_sync();
        assert_eq!(loaded.store.keys_unordered().len(), count);
    }
}
