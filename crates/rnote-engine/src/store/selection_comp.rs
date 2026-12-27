// Imports
use super::render_comp::RenderCompState;
use super::{StrokeKey, StrokeStore};
use crate::strokes::Stroke;
use p2d::bounding_volume::{Aabb, BoundingVolume};
use p2d::math::Vector2;
use rnote_compose::shapes::Shapeable;

/// Systems that are related to selecting.
impl StrokeStore {
    /// Ability if selecting is supported.
    #[allow(unused)]
    pub(crate) fn can_select(&self, key: StrokeKey) -> bool {
        self.stroke_components.contains_key(key)
            && self.layer(key) != Some(super::chrono_comp::StrokeLayer::Document)
            && self.can_edit(key)
    }

    pub(crate) fn selected(&self, key: StrokeKey) -> Option<bool> {
        self.stroke_components
            .contains_key(key)
            .then(|| self.selected.contains(&key))
    }

    /// Set if the stroke is currently selected.
    pub(crate) fn set_selected(&mut self, key: StrokeKey, selected: bool) {
        if selected && !self.can_select(key) {
            return;
        }
        if !self.stroke_components.contains_key(key) {
            return;
        }
        if selected {
            self.selected.insert(key);
        } else {
            self.selected.remove(&key);
        }
        self.update_chrono_to_last(key);
    }

    pub(crate) fn set_selected_keys(&mut self, keys: &[StrokeKey], selected: bool) {
        keys.iter().for_each(|&key| {
            self.set_selected(key, selected);
        })
    }

    pub(crate) fn selection_keys_unordered(&self) -> Vec<StrokeKey> {
        self.selected
            .iter()
            .copied()
            .filter(|&key| !self.trashed(key).unwrap_or(false))
            .collect()
    }

    /// Return the selection keys in the order that they should be rendered.
    ///
    /// Does not return the non-selected stroke keys.
    pub(crate) fn selection_keys_as_rendered(&self) -> Vec<StrokeKey> {
        let mut selected = self.selection_keys_unordered();
        self.sort_keys_chrono(&mut selected);
        selected
    }

    /// Generate the bounds that include all selected strokes.
    ///
    /// None if no strokes are selected
    #[allow(unused)]
    pub(crate) fn selection_bounds(&self) -> Option<Aabb> {
        self.bounds_for_strokes(&self.selection_keys_unordered())
    }

    /// Duplicate the selected keys.
    ///
    /// The returned, duplicated strokes then need to update their geometry and rendering.
    pub(crate) fn duplicate_selection(&mut self) -> Vec<StrokeKey> {
        let old_selected = self.selection_keys_as_rendered();
        self.set_selected_keys(&old_selected, false);

        let new_selected = old_selected
            .iter()
            .filter_map(|&old_key| {
                let new_key =
                    self.insert_stroke((**self.stroke_components.get(old_key)?).clone(), None);
                self.set_selected(new_key, true);

                self.copy_rendering(old_key, new_key);
                Some(new_key)
            })
            .collect::<Vec<StrokeKey>>();

        // Offsetting the new selected stroke to make the duplication apparent
        self.translate_strokes(&new_selected, Stroke::IMPORT_OFFSET_DEFAULT);
        self.translate_strokes_images(&new_selected, Stroke::IMPORT_OFFSET_DEFAULT);

        new_selected
    }

    /// Shows the images of the stroke for its copy as well, which would flicker otherwise.
    pub(super) fn copy_rendering(&mut self, from: StrokeKey, to: StrokeKey) {
        if let Some(render_comp) = self.render_components.get(from).cloned()
            && matches!(
                render_comp.state,
                RenderCompState::ForViewport(_) | RenderCompState::Complete
            )
        {
            self.render_components.insert(to, render_comp);
        }
    }

    /// Return the thumbnail keys in the order that they should be rendered.
    /// Keys that would be too small to be visible in the thumbnail are skipped to speed-up thumbnail generation
    pub(crate) fn thumbnail_keys_as_rendered(
        &self,
        size: Vector2,
    ) -> (Vec<StrokeKey>, Option<Aabb>) {
        const MIN_SIZE: f64 = 2.0;

        let keys: Vec<(StrokeKey, Aabb)> = self
            .key_tree
            .iter()
            .filter(|(key, _)| !(self.trashed(*key).unwrap_or(false)) && self.is_shown(*key))
            .collect();
        if keys.is_empty() {
            return (Vec::new(), None);
        }
        let bounds = keys
            .iter()
            .fold(Aabb::new_invalid(), |acc, e| acc.merged(&e.1));
        let scale = size / bounds.extents();
        let mut keys = keys
            .into_iter()
            .filter_map(|(key, _)| {
                let stroke = self.stroke_components.get(key)?;
                let extents = stroke.bounds().extents();
                if extents[0] * scale[0] > MIN_SIZE || extents[1] * scale[1] > MIN_SIZE {
                    return Some(key);
                }
                None
            })
            .collect::<Vec<StrokeKey>>();
        self.sort_keys_chrono(&mut keys);
        (keys, Some(bounds))
    }
}
