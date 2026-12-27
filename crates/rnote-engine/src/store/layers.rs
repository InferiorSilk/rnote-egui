//! Drawing layers. A document is a stack of them, and the tools only touch the active one.
use super::chrono_comp::StrokeLayer;
use super::{ChronoComponent, StrokeChange, StrokeKey, StrokeStore};
use crate::strokes::Stroke;
use serde::{Deserialize, Serialize};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

/// Identifies a drawing layer independently of its position, so reordering leaves strokes alone.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct LayerId(pub u32);

impl LayerId {
    /// The layer of all strokes in files without layers.
    pub const BASE: Self = Self(0);
    pub const MAX: Self = Self((1 << 28) - 1);

    pub fn is_base(&self) -> bool {
        *self == Self::BASE
    }

    /// Random, so that layers added by several people at once stay apart.
    pub(crate) fn random() -> Self {
        Self(RandomState::new().hash_one(0_u8) as u32 % Self::MAX.0 + 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DrawingLayer {
    pub id: LayerId,
    /// Empty if it was never named.
    pub name: String,
    pub visible: bool,
    pub locked: bool,
}

impl Default for DrawingLayer {
    fn default() -> Self {
        Self {
            id: LayerId::BASE,
            name: String::new(),
            visible: true,
            locked: false,
        }
    }
}

impl DrawingLayer {
    pub fn new(id: LayerId, name: String) -> Self {
        Self {
            id,
            name,
            ..Default::default()
        }
    }

    /// Whether the tools may change it.
    pub fn is_open(&self) -> bool {
        self.visible && !self.locked
    }
}

/// The drawing layers from the bottom to the top. There is always at least one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<DrawingLayer>")]
pub struct Layers(Vec<DrawingLayer>);

impl Default for Layers {
    fn default() -> Self {
        Self(vec![DrawingLayer::default()])
    }
}

impl From<Vec<DrawingLayer>> for Layers {
    fn from(layers: Vec<DrawingLayer>) -> Self {
        let mut unique: Vec<DrawingLayer> = Vec::with_capacity(layers.len());
        for layer in layers {
            if layer.id <= LayerId::MAX && unique.iter().all(|other| other.id != layer.id) {
                unique.push(layer);
            }
        }
        if unique.is_empty() {
            Self::default()
        } else {
            Self(unique)
        }
    }
}

impl std::ops::Deref for Layers {
    type Target = [DrawingLayer];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Layers {
    pub const MAX_LEN: usize = 100;
    pub const NAME_CHARS_MAX: usize = 60;

    /// Checks a list received from an untrusted peer.
    pub fn from_remote(mut layers: Vec<DrawingLayer>) -> anyhow::Result<Self> {
        anyhow::ensure!(
            (1..=Self::MAX_LEN).contains(&layers.len()),
            "invalid number of layers"
        );
        for layer in &mut layers {
            layer.name = Self::clean_name(&layer.name);
        }
        let valid = Self::from(layers.clone());
        anyhow::ensure!(valid.0 == layers, "invalid or ambiguous layer ids");
        Ok(valid)
    }

    pub(crate) fn clean_name(name: &str) -> String {
        let name = name.trim().chars().filter(|c| !c.is_control());
        name.take(Self::NAME_CHARS_MAX).collect()
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn index(&self, id: LayerId) -> Option<usize> {
        self.0.iter().position(|layer| layer.id == id)
    }

    /// Strokes of a layer that is not in the list are shown on the lowest one.
    fn index_or_lowest(&self, id: LayerId) -> usize {
        self.index(id).unwrap_or(0)
    }

    pub(crate) fn get_mut(&mut self, id: LayerId) -> Option<&mut DrawingLayer> {
        self.0.iter_mut().find(|layer| layer.id == id)
    }

    pub(crate) fn insert(&mut self, index: usize, layer: DrawingLayer) {
        self.0.insert(index.min(self.0.len()), layer);
    }

    /// Keeps the last layer.
    pub(crate) fn remove(&mut self, id: LayerId) -> Option<DrawingLayer> {
        let index = self.index(id).filter(|_| self.0.len() > 1)?;
        Some(self.0.remove(index))
    }
}

/// Systems that are related to the drawing layers.
impl StrokeStore {
    pub(crate) fn layers(&self) -> &Arc<Layers> {
        &self.layers
    }

    pub(crate) fn active_layer(&self) -> &DrawingLayer {
        &self.layers[self.layers.index_or_lowest(self.active_layer)]
    }

    /// Where strokes without a layer go.
    pub(crate) fn base_layer(&self) -> LayerId {
        let index = self.layers.index_or_lowest(LayerId::BASE);
        self.layers[index].id
    }

    pub(crate) fn set_active_layer(&mut self, id: LayerId) {
        if self.layers.index(id).is_some() {
            self.active_layer = id;
        }
    }

    /// Replaces the layers. If the active one is gone, the one below it becomes active.
    pub(crate) fn set_layers(&mut self, layers: Arc<Layers>) {
        if layers.index(self.active_layer).is_none() {
            let below = self
                .layers
                .index_or_lowest(self.active_layer)
                .saturating_sub(1);
            self.active_layer = layers[below.min(layers.len() - 1)].id;
        }
        self.layers = layers;
    }

    /// Adds a layer that strokes are on but that is missing in the list. Returns the layer to use.
    pub(crate) fn ensure_layer(&mut self, id: LayerId) -> LayerId {
        if self.layers.index(id).is_some() {
            return id;
        }
        if id > LayerId::MAX || self.layers.len() >= Layers::MAX_LEN {
            return self.layers[0].id;
        }
        let top = self.layers.len();
        Arc::make_mut(&mut self.layers).insert(top, DrawingLayer::new(id, String::new()));
        id
    }

    pub(crate) fn ensure_layers_of_strokes(&mut self) {
        let ids: std::collections::BTreeSet<LayerId> = self
            .stroke_keys_unordered()
            .into_iter()
            .filter_map(|key| self.chrono_components.get(key))
            .filter(|chrono| chrono.layer != StrokeLayer::Document)
            .map(|chrono| chrono.drawing_layer)
            .collect();
        for id in ids {
            self.ensure_layer(id);
        }
    }

    /// Pages lie below all layers and are on none of them.
    pub(super) fn layer_rank(&self, chrono: &ChronoComponent) -> usize {
        match chrono.layer {
            StrokeLayer::Document => 0,
            _ => self.layers.index_or_lowest(chrono.drawing_layer) + 1,
        }
    }

    /// The drawing layer the stroke is on, [None] for pages.
    pub(crate) fn drawing_layer(&self, key: StrokeKey) -> Option<&DrawingLayer> {
        let rank = self.layer_rank(self.chrono_components.get(key)?);
        self.layers.get(rank.checked_sub(1)?)
    }

    /// Whether the stroke is not on a hidden layer.
    pub(crate) fn is_shown(&self, key: StrokeKey) -> bool {
        self.drawing_layer(key).is_none_or(|layer| layer.visible)
    }

    /// Whether the tools may change the stroke. Pages only move along while there is a single layer.
    pub(crate) fn can_edit(&self, key: StrokeKey) -> bool {
        let active = self.active_layer();
        active.is_open()
            && match self.drawing_layer(key) {
                Some(layer) => layer.id == active.id,
                None => self.layers.len() == 1,
            }
    }

    /// Takes the items at the front whose strokes are on the layer, or are pages if it is [None].
    pub(crate) fn split_off_layer<'a, T>(
        &self,
        items: &mut &'a [T],
        id: Option<LayerId>,
        key: impl Fn(&T) -> StrokeKey,
    ) -> &'a [T] {
        let n =
            items.partition_point(|item| self.drawing_layer(key(item)).map(|layer| layer.id) == id);
        let (on_layer, rest) = items.split_at(n);
        *items = rest;
        on_layer
    }

    /// The part of the sorted strokes that is on the layer.
    pub(crate) fn layer_span(&self, keys: &[StrokeKey], id: LayerId) -> std::ops::Range<usize> {
        let rank = self.layers.index_or_lowest(id) + 1;
        let rank_of = |key| self.chrono_components.get(key).map(|c| self.layer_rank(c));
        let start = keys.partition_point(|&key| rank_of(key) < Some(rank));
        start..keys.partition_point(|&key| rank_of(key) <= Some(rank))
    }

    /// The strokes on the layer in the order that they are rendered.
    pub(crate) fn layer_keys(&self, id: LayerId) -> Vec<StrokeKey> {
        let mut keys = self.stroke_keys_unordered();
        keys.retain(|&key| self.drawing_layer(key).is_some_and(|layer| layer.id == id));
        self.sort_keys_chrono(&mut keys);
        keys
    }

    /// Inserts a stroke on the layer of another one.
    pub(crate) fn insert_next_to(&mut self, other: StrokeKey, stroke: Stroke) -> Option<StrokeKey> {
        let (kind, id) = self.place(other)?;
        Some(self.insert_stroke_on(stroke, kind, id))
    }

    /// Copies the strokes of a layer to another one and returns the copies.
    pub(crate) fn copy_layer(&mut self, from: LayerId, to: LayerId) -> Vec<StrokeKey> {
        self.layer_keys(from)
            .into_iter()
            .filter_map(|key| {
                let stroke = self.get_stroke_ref(key)?.clone();
                let copy = self.insert_stroke_on(stroke, self.layer(key)?, to);
                self.copy_rendering(key, copy);
                Some(copy)
            })
            .collect()
    }

    pub(crate) fn place(&self, key: StrokeKey) -> Option<(StrokeLayer, LayerId)> {
        let chrono = self.chrono_components.get(key)?;
        Some((chrono.layer, chrono.drawing_layer))
    }

    /// Puts the stroke on top of the other strokes of the layer.
    pub(crate) fn move_to_layer(&mut self, key: StrokeKey, kind: StrokeLayer, id: LayerId) {
        let Some(chrono) = Arc::make_mut(&mut self.chrono_components).get_mut(key) else {
            return;
        };
        chrono.layer = kind;
        chrono.drawing_layer = match kind {
            StrokeLayer::Document => LayerId::BASE,
            _ => id,
        };
        self.update_chrono_to_last(key);
        self.push_change(StrokeChange::Edited { key });
    }
}
