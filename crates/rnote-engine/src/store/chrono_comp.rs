// Imports
use super::{LayerId, StrokeKey, StrokeStore};
use p2d::bounding_volume::Aabb;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq)]
#[serde(rename = "stroke_layer")]
pub enum StrokeLayer {
    #[serde(rename = "user_layer", alias = "UserLayer")]
    UserLayer(u32),
    #[serde(rename = "highlighter", alias = "Highlighter")]
    Highlighter,
    #[serde(rename = "image", alias = "Image")]
    Image,
    #[serde(rename = "document", alias = "Document")]
    Document,
}

impl Default for StrokeLayer {
    fn default() -> Self {
        Self::UserLayer(0)
    }
}

impl PartialEq for StrokeLayer {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::UserLayer(l0), Self::UserLayer(r0)) => l0 == r0,
            _ => core::mem::discriminant(self) == core::mem::discriminant(other),
        }
    }
}

impl PartialOrd for StrokeLayer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for StrokeLayer {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let key = |layer: &StrokeLayer| match layer {
            StrokeLayer::Document => (0_u8, 0_u32),
            StrokeLayer::Image => (1_u8, 0_u32),
            StrokeLayer::UserLayer(layer_no) => (2_u8, *layer_no),
            StrokeLayer::Highlighter => (3_u8, 0_u32),
        };

        key(self).cmp(&key(other))
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, Ord, PartialEq, PartialOrd)]
#[serde(default, rename = "chrono_component")]
pub struct ChronoComponent {
    #[serde(rename = "t")]
    t: u32,
    #[serde(rename = "layer")]
    pub layer: StrokeLayer,
    #[serde(rename = "drawing_layer", skip_serializing_if = "LayerId::is_base")]
    pub drawing_layer: LayerId,
}

impl Default for ChronoComponent {
    fn default() -> Self {
        Self {
            t: 0,
            layer: StrokeLayer::default(),
            drawing_layer: LayerId::BASE,
        }
    }
}

impl ChronoComponent {
    pub(crate) fn new(t: u32, layer: StrokeLayer, drawing_layer: LayerId) -> Self {
        Self {
            t,
            layer,
            drawing_layer,
        }
    }
}

/// Systems that are related to their chronological ordering.
impl StrokeStore {
    pub(crate) fn layer(&self, key: StrokeKey) -> Option<StrokeLayer> {
        self.chrono_components.get(key).map(|c| c.layer)
    }

    pub(crate) fn update_chrono_to_last(&mut self, key: StrokeKey) {
        if let Some(chrono_comp) = Arc::make_mut(&mut self.chrono_components).get_mut(key) {
            self.chrono_counter += 1;
            chrono_comp.t = self.chrono_counter;
        }
    }

    /// Orders a stroke directly before another one of the same kind on the same drawing layer.
    pub(crate) fn move_below(&mut self, key: StrokeKey, other: StrokeKey) {
        let Some(other) = self.chrono_components.get(other).copied() else {
            return;
        };
        if self.place(key) != Some((other.layer, other.drawing_layer)) {
            return;
        }
        let components = Arc::make_mut(&mut self.chrono_components);
        for component in components.values_mut().filter(|c| c.t >= other.t) {
            component.t += 1;
        }
        self.chrono_counter += 1;
        if let Some(component) = components.get_mut(key) {
            component.t = other.t;
        }
    }

    pub(crate) fn keys_sorted_chrono_intersecting_bounds(&self, bounds: Aabb) -> Vec<StrokeKey> {
        let mut keys = self.key_tree.keys_intersecting_bounds(bounds);
        self.sort_keys_chrono(&mut keys);
        keys
    }

    pub(crate) fn keys_sorted_chrono_in_bounds(&self, bounds: Aabb) -> Vec<StrokeKey> {
        let mut keys = self.key_tree.keys_in_bounds(bounds);
        self.sort_keys_chrono(&mut keys);
        keys
    }

    /// In chronological order within each layer: first gets drawn first, last gets drawn last.
    pub(crate) fn sort_keys_chrono(&self, keys: &mut [StrokeKey]) {
        // Not in parallel: this would wait for the renderings the thread pool is busy with.
        keys.sort_by_key(|&key| {
            self.chrono_components
                .get(key)
                .map(|chrono| (self.layer_rank(chrono), chrono.layer, chrono.t))
        });
    }
}
