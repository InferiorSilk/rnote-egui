//! Paints many strokes at once, in parallel where they can't influence each other.

// Imports
use super::{EVAPORATION, Event, STEPS_MAX, TILE, TileIndex, Wash, WetBrush};
use crate::PenPath;
use crate::style::textured::TexturedOptions;
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap};

/// How far water is expected to flow from the brush. Strokes that are too close to tell are
/// painted one after the other.
const SPREAD: f64 = 12.;

struct PlannedStroke {
    rest: u16,
    /// What happens for each path of the stroke.
    paths: Vec<(WetBrush, Vec<Event>)>,
    n_steps: usize,
    /// Water that evaporates in each of the steps.
    evaporation: f32,
    tiles: BTreeSet<TileIndex>,
    /// Steps until the stroke is dry at the latest, as the highest water only sinks.
    drying: usize,
}

/// Strokes that may be wet at the same time and place.
#[derive(Default)]
struct Group {
    strokes: Vec<usize>,
    tiles: BTreeSet<TileIndex>,
    /// The step in which everything is dry at the latest.
    dry_at: usize,
    /// The first stroke that is painted over the group after it has dried.
    covered_by: Option<usize>,
    /// Groups can only be painted after those with a lower level.
    level: usize,
}

impl PlannedStroke {
    fn new(paths: &[PenPath], options: &TexturedOptions) -> Self {
        let paths: Vec<_> = paths
            .iter()
            .map(|path| {
                let mut brush = WetBrush::new(path.start, options);
                let mut events = vec![brush.first_touch()];
                events.extend(brush.follow(&path.segments));
                (brush, events)
            })
            .collect();
        let events = || paths.iter().flat_map(|(_, events)| events);
        let mut tiles = BTreeSet::new();
        for event in events() {
            if let Event::Touch { pos, radius, .. } = event {
                let tile = |v: f64| (v / TILE as f64).floor() as i32;
                let reach = radius + SPREAD;
                for x in tile(pos.x - reach)..=tile(pos.x + reach) {
                    tiles.extend((tile(pos.y - reach)..=tile(pos.y + reach)).map(|y| (x, y)));
                }
            }
        }
        Self {
            rest: options.rest,
            n_steps: events()
                .filter(|event| matches!(event, Event::Step))
                .count(),
            evaporation: options.evaporation(),
            tiles,
            drying: (options.clamped_water() / f64::from(EVAPORATION)) as usize + 5,
            paths,
        }
    }
}

impl Wash {
    /// Paint strokes that consist of one or more paths, each after its rest.
    ///
    /// Gives exactly the same picture as painting them one after the other.
    pub fn paint_strokes(&mut self, strokes: &[(Vec<PenPath>, TexturedOptions)]) {
        let strokes: Vec<_> = strokes
            .par_iter()
            .map(|(paths, options)| PlannedStroke::new(paths, options))
            .collect();
        let mut strokes = &strokes[..];
        while let Some((first, others)) = strokes.split_first() {
            self.dry_until(first.rest);
            if !self.is_wet() {
                break;
            }
            self.paint_planned(first);
            strokes = others;
        }
        if strokes.is_empty() {
            return;
        }
        match self.painted_in_groups(strokes) {
            Some(painted) => *self = painted,
            None => {
                for stroke in strokes {
                    self.dry_until(stroke.rest);
                    self.paint_planned(stroke);
                }
            }
        }
    }

    fn paint_planned(&mut self, stroke: &PlannedStroke) {
        for (brush, events) in &stroke.paths {
            self.rest = 0;
            for event in events {
                self.follow(brush, event);
            }
        }
    }

    /// None if the water of a group flowed further than expected.
    fn painted_in_groups(&self, strokes: &[PlannedStroke]) -> Option<Self> {
        let groups = grouped(strokes);
        let n_levels = groups.iter().map(|group| group.level + 1).max()?;
        let mut wash = self.clone();
        for level in 0..n_levels {
            let parts: Vec<_> = groups
                .iter()
                .filter(|group| group.level == level)
                .map(|group| {
                    let tiles = group.tiles.iter();
                    let tiles = tiles.filter_map(|index| wash.tiles.remove_entry(index));
                    let part = Self {
                        tiles: tiles.collect(),
                        ..Self::default()
                    };
                    (group, part)
                })
                .collect();
            let painted: Option<Vec<_>> = parts
                .into_par_iter()
                .map(|(group, mut part)| {
                    part.paint_group(group, strokes);
                    let is_inside = part.tiles.keys().all(|index| group.tiles.contains(index));
                    let is_done = group.covered_by.is_none() || !part.is_wet();
                    (is_inside && is_done).then_some(part)
                })
                .collect();
            for part in painted? {
                wash.tiles.extend(part.tiles);
                wash.wet.extend(part.wet);
                wash.n_wet_cells += part.n_wet_cells;
            }
        }
        wash.wet.sort_unstable();
        wash.rest = 0;
        Some(wash)
    }

    /// Also lets the time pass in which the other strokes are painted.
    fn paint_group(&mut self, group: &Group, strokes: &[PlannedStroke]) {
        let mut own = group.strokes.iter().peekable();
        let end = group.covered_by.unwrap_or(strokes.len());
        for (i, stroke) in strokes[..end].iter().enumerate().skip(group.strokes[0]) {
            self.dry_until(stroke.rest);
            if own.next_if_eq(&&i).is_some() {
                self.paint_planned(stroke);
                continue;
            }
            self.rest = 0;
            for _ in 0..stroke.n_steps {
                if !self.is_wet() {
                    break;
                }
                self.step(stroke.evaporation);
            }
            if !self.is_wet() && own.peek().is_none() {
                return;
            }
        }
        if let Some(stroke) = strokes.get(end) {
            self.dry_until(stroke.rest);
        }
    }
}

/// Strokes that are painted before the ones below them are dry belong together.
fn grouped(strokes: &[PlannedStroke]) -> Vec<Group> {
    let mut groups: Vec<Group> = vec![];
    // The group that was the last to paint on a tile.
    let mut owners: HashMap<TileIndex, usize> = HashMap::new();
    let mut now = 0;
    for (i, stroke) in strokes.iter().enumerate() {
        now += usize::from(stroke.rest.min(STEPS_MAX));
        let n_drying_steps = if stroke.evaporation > 0. {
            stroke.n_steps
        } else {
            0
        };
        let below: BTreeSet<_> = stroke
            .tiles
            .iter()
            .filter_map(|index| owners.get(index).copied())
            .collect();
        let mut group = Group {
            strokes: vec![i],
            tiles: stroke.tiles.clone(),
            dry_at: now + n_drying_steps + stroke.drying,
            ..Default::default()
        };
        for other in below {
            let other = &mut groups[other];
            if other.dry_at <= now {
                other.covered_by.get_or_insert(i);
                group.level = group.level.max(other.level + 1);
            } else {
                let other = std::mem::take(other);
                group.strokes.extend(other.strokes);
                group.tiles.extend(other.tiles);
                group.dry_at = group.dry_at.max(other.dry_at);
                group.level = group.level.max(other.level);
            }
        }
        now += n_drying_steps;
        group.strokes.sort_unstable();
        // Those that were merged into this one stay behind empty.
        for &index in &group.tiles {
            owners.insert(index, groups.len());
        }
        groups.push(group);
    }
    groups.retain(|group| !group.strokes.is_empty());
    groups
}
