//! Runtime-only broad phase. Bound the cost of huge objects and extreme zooms:
//! oversized objects live in a spill set, oversized queries scan cached bounds.
use crate::document::{Renderable, Text, Thing, ThingKey};
use raylib::math::{rrect, Rectangle, Vector2};
use std::collections::{HashMap, HashSet};

const CELL: f32 = 512.;
type Cell = (i32, i32);

fn cells(rect: Rectangle, limit: i64) -> Option<impl Iterator<Item = Cell>> {
    let index = |x: f32| (x / CELL).floor() as i32;
    let (x, y) = (index(rect.x), index(rect.y));
    let (right, bottom) = (index(rect.x + rect.width), index(rect.y + rect.height));
    if (right as i64 - x as i64 + 1).saturating_mul(bottom as i64 - y as i64 + 1) > limit {
        return None;
    }
    Some((x..=right).flat_map(move |col| (y..=bottom).map(move |row| (col, row))))
}

pub(crate) fn bounds(thing: &Thing, measure: &impl Fn(&Text) -> Vector2) -> Option<Rectangle> {
    let mut rect = thing.bounding_box(measure)?.rect();
    if let Renderable::Stroke(s) = &thing.kind {
        if s.points.is_empty() {
            return None;
        }
        let pad = s.brush_size * 0.5;
        rect = rrect(
            rect.x - pad,
            rect.y - pad,
            rect.width + pad * 2.,
            rect.height + pad * 2.,
        );
    }
    Some(rect)
}

#[derive(Default, Clone, Copy, serde::Serialize)]
pub(crate) struct Inventory {
    pub strokes: usize,
    pub shapes: usize,
    pub labels: usize,
    pub images: usize,
}
#[derive(Clone, Copy)]
enum Kind {
    Stroke,
    Shape,
    Label,
    Image,
}
impl Inventory {
    fn count(&mut self, kind: Kind) -> &mut usize {
        match kind {
            Kind::Stroke => &mut self.strokes,
            Kind::Shape => &mut self.shapes,
            Kind::Label => &mut self.labels,
            Kind::Image => &mut self.images,
        }
    }
}

#[derive(Default)]
pub(crate) struct SpatialIndex {
    inventory: Inventory,
    bounds: slotmap::SecondaryMap<ThingKey, (Rectangle, Kind)>,
    grid: HashMap<Cell, HashSet<ThingKey>>,
    large: HashSet<ThingKey>,
}
impl SpatialIndex {
    pub fn len(&self) -> usize {
        self.bounds.len()
    }
    pub fn get(&self, key: ThingKey) -> Option<Rectangle> {
        self.bounds.get(key).map(|entry| entry.0)
    }
    pub fn inventory(&self) -> Inventory {
        self.inventory
    }

    pub fn update(
        &mut self,
        key: ThingKey,
        thing: Option<&Thing>,
        measure: &impl Fn(&Text) -> Vector2,
    ) {
        if let Some((old, kind)) = self.bounds.remove(key) {
            *self.inventory.count(kind) -= 1;
            if let Some(range) = cells(old, 64) {
                for cell in range {
                    if let Some(bucket) = self.grid.get_mut(&cell) {
                        bucket.remove(&key);
                        if bucket.is_empty() {
                            self.grid.remove(&cell);
                        }
                    }
                }
            } else {
                self.large.remove(&key);
            }
        }
        let Some(thing) = thing else {
            return;
        };
        let Some(b) = bounds(thing, measure) else {
            return;
        };
        let kind = match &thing.kind {
            Renderable::Stroke(s) if s.straight => Kind::Shape,
            Renderable::Stroke(_) => Kind::Stroke,
            Renderable::Text(_) => Kind::Label,
            Renderable::Image(_) => Kind::Image,
        };
        *self.inventory.count(kind) += 1;
        self.bounds.insert(key, (b, kind));
        if let Some(range) = cells(b, 64) {
            for cell in range {
                self.grid.entry(cell).or_default().insert(key);
            }
        } else {
            self.large.insert(key);
        }
    }
    pub fn query(&self, view: Rectangle, keys: &mut Vec<ThingKey>) {
        keys.clear();
        // When many objects are visible, scanning contiguous slot bounds in
        // stacking order is cheaper than sorting overlapping hash buckets.
        let scan = |out: &mut Vec<ThingKey>| {
            out.clear();
            out.extend(
                self.bounds
                    .iter()
                    .filter_map(|(k, (b, _))| view.check_collision_recs(b).then_some(k)),
            );
        };
        let Some(range) = cells(view, 4096) else {
            return scan(keys);
        };
        let threshold = self.bounds.len() / 4;
        if self.large.len() > threshold {
            return scan(keys);
        }
        keys.extend(&self.large);
        for cell in range {
            if let Some(bucket) = self.grid.get(&cell) {
                if keys.len() + bucket.len() > threshold {
                    return scan(keys);
                }
                keys.extend(bucket);
            }
        }
        // SlotMap iterates slots in index order. Never draw in hash order.
        keys.sort_unstable();
        keys.dedup();
        keys.retain(|key| view.check_collision_recs(&self.bounds[*key].0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Point, Stroke},
        drawing::Drawing,
    };
    use raylib::prelude::Color;
    fn line(x: f32, width: f32) -> Thing {
        let mut s = Stroke::new(Color::BLACK, 10.);
        s.points.extend([
            Point { x, y: 0. },
            Point {
                x: x + width,
                y: 0.,
            },
        ]);
        Thing {
            kind: Renderable::Stroke(s),
        }
    }
    #[test]
    fn crossing_edges_spill_order_and_invalidation() {
        let mut d = Drawing::default();
        let mut idx = SpatialIndex::default();
        let a = d.add_thing_with_undo(line(-100000., 200000.));
        let b = d.add_thing_with_undo(line(-900., 1800.));
        for i in 1..100 {
            d.add_thing_with_undo(line(5000. * i as f32, 20.));
        }
        for (k, t) in d.things() {
            idx.update(k, Some(t), &|_| unreachable!());
        }
        let mut keys = vec![];
        idx.query(rrect(-500000., -500000., 1000000., 1000000.), &mut keys);
        assert_eq!(keys, d.things().map(|(k, _)| k).collect::<Vec<_>>());
        let view = rrect(-20., 4., 40., 40.);
        idx.query(view, &mut keys);
        assert_eq!(keys, [a, b]);
        assert_eq!(idx.inventory().strokes, 101);
        idx.update(a, None, &|_| unreachable!());
        idx.update(b, Some(&line(1000., 20.)), &|_| unreachable!());
        assert_eq!(idx.inventory().strokes, 100);
        idx.query(view, &mut keys);
        assert!(keys.is_empty());
    }
    #[test]
    #[ignore = "manual release-mode visibility benchmark"]
    fn viewport_cost() {
        for step in [1., 1000.] {
            let mut d = Drawing::default();
            let mut idx = SpatialIndex::default();
            for i in 0..50000 {
                d.add_thing_with_undo(line((i % 1000) as f32 * step, 100.));
            }
            for (k, t) in d.things() {
                idx.update(k, Some(t), &|_| unreachable!());
            }
            let mut keys = vec![];
            let start = std::time::Instant::now();
            for i in 0..100 {
                idx.query(rrect(i as f32, -100., 1280., 720.), &mut keys);
                std::hint::black_box(&keys);
            }
            println!(
                "{} visible of 50000: {:?} per viewport query",
                keys.len(),
                start.elapsed() / 100
            );
        }
    }
}
