use raylib::{
    check_collision_circles,
    color::Color,
    math::{rrect, Vector2},
};
use serde::{Deserialize, Serialize};
use slotmap::SlotMap;

use crate::document::{
    Action, Renderable, ResizeChange, ResizeGeometry, Text, TextSize, Thing, ThingKey,
};

#[derive(Deserialize, Serialize)]
pub struct BackgroundColor(pub Color);

impl Default for BackgroundColor {
    fn default() -> Self {
        Self(Color::WHITE)
    }
}

/// An erased or undone object keeps its slot and stacking position. History
/// and selection can refer to the same key for the life of the drawing.
#[derive(Deserialize, Serialize)]
struct Object {
    thing: Thing,
    visible: bool,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Drawing {
    #[serde(skip)]
    checkpoint: Option<(usize, Color, usize)>,
    objects: SlotMap<ThingKey, Object>,
    #[serde(skip)]
    changed: Vec<ThingKey>,
    undo_actions: Vec<Action>,
    redo_actions: Vec<Action>,
    pub background_color: BackgroundColor,
    pub locations: Vec<crate::document::Location>,
}

impl Drawing {
    pub fn mark_saved(&mut self) {
        self.checkpoint = Some((
            self.undo_actions.len(),
            self.background_color.0,
            self.locations.len(),
        ));
    }

    pub fn dirty(&self) -> bool {
        self.checkpoint
            != Some((
                self.undo_actions.len(),
                self.background_color.0,
                self.locations.len(),
            ))
    }

    fn record(&mut self, action: Action) {
        if self
            .checkpoint
            .is_some_and(|(depth, _, _)| depth > self.undo_actions.len())
        {
            self.checkpoint = None;
        }
        self.redo_actions.clear();
        self.undo_actions.push(action);
    }

    pub fn things(&self) -> impl Iterator<Item = (ThingKey, &Thing)> {
        self.objects
            .iter()
            .filter_map(|(key, object)| object.visible.then_some((key, &object.thing)))
    }

    pub fn thing(&self, key: ThingKey) -> Option<&Thing> {
        self.objects
            .get(key)
            .filter(|object| object.visible)
            .map(|object| &object.thing)
    }

    pub fn take_changed(&mut self) -> Vec<ThingKey> {
        std::mem::take(&mut self.changed)
    }

    fn thing_mut(&mut self, key: ThingKey) -> Option<&mut Thing> {
        self.changed.push(key);
        self.objects
            .get_mut(key)
            .filter(|object| object.visible)
            .map(|object| &mut object.thing)
    }

    pub fn history_depths(&self) -> (usize, usize) {
        (self.undo_actions.len(), self.redo_actions.len())
    }

    pub fn history_counts(&self) -> (usize, usize, usize) {
        (
            self.undo_actions.len(),
            self.redo_actions.len(),
            self.objects
                .values()
                .filter(|object| !object.visible)
                .count(),
        )
    }

    pub fn add_thing_with_undo(&mut self, thing: Thing) -> ThingKey {
        let key = self.import_thing(thing, true);
        self.record(Action::AddThing(key));
        key
    }

    pub fn add_group_with_undo(&mut self, mut things: Vec<Thing>) -> Vec<ThingKey> {
        if things.len() == 1 {
            return vec![self.add_thing_with_undo(things.pop().unwrap())];
        }
        let keys: Vec<_> = things
            .into_iter()
            .map(|thing| self.import_thing(thing, true))
            .collect();
        if !keys.is_empty() {
            self.record(Action::AddGroup(keys.clone()));
        }
        keys
    }

    pub fn remove_group_with_undo(&mut self, mut keys: Vec<ThingKey>) {
        keys.retain(|key| self.set_visible(*key, false));
        match keys.as_slice() {
            [] => {}
            [key] => self.record(Action::RemoveThing(*key)),
            _ => self.record(Action::RemoveGroup(keys)),
        }
    }

    pub(crate) fn import_thing(&mut self, thing: Thing, visible: bool) -> ThingKey {
        let key = self.objects.insert(Object { thing, visible });
        self.changed.push(key);
        key
    }

    pub(crate) fn import_history(&mut self, undo: Vec<Action>, redo: Vec<Action>) {
        self.undo_actions = undo;
        self.redo_actions = redo;
    }

    fn set_visible(&mut self, key: ThingKey, visible: bool) -> bool {
        let Some(object) = self.objects.get_mut(key) else {
            return false;
        };
        let changed = object.visible != visible;
        object.visible = visible;
        if changed {
            self.changed.push(key);
        }
        changed
    }

    pub fn move_things_with_undo(&mut self, keys: &[ThingKey], offset: Vector2) {
        let keys: Vec<_> = keys
            .iter()
            .copied()
            .filter(|&key| self.thing(key).is_some())
            .collect();
        if !keys.is_empty() && offset != Vector2::zero() {
            self.apply_move(&keys, offset);
            self.record(Action::MoveThings(keys, offset));
        }
    }

    fn apply_move(&mut self, keys: &[ThingKey], offset: Vector2) {
        for &key in keys {
            if let Some(thing) = self.thing_mut(key) {
                thing.translate(offset);
            }
        }
    }

    pub fn capture_resize_changes(&self, keys: &[ThingKey]) -> Vec<ResizeChange> {
        keys.iter()
            .filter_map(|&key| {
                let geometry = match &self.thing(key)?.kind {
                    Renderable::Text(text) => ResizeGeometry::Text {
                        position: text.position?,
                        size: text.size,
                    },
                    Renderable::Image(image) => ResizeGeometry::Image { rect: image.rect },
                    Renderable::Stroke(_) => return None,
                };
                Some(ResizeChange {
                    key,
                    before: geometry,
                    after: geometry,
                })
            })
            .collect()
    }

    pub fn preview_resize(&mut self, changes: &mut [ResizeChange], anchor: Vector2, scale: f32) {
        for change in changes {
            change.after = match change.before {
                ResizeGeometry::Text { position, size } => ResizeGeometry::Text {
                    position: anchor + (position - anchor) * scale,
                    size: TextSize(((size.0 as f32 * scale).round() as u32).max(1)),
                },
                ResizeGeometry::Image { rect } => ResizeGeometry::Image {
                    rect: rrect(
                        anchor.x + (rect.x - anchor.x) * scale,
                        anchor.y + (rect.y - anchor.y) * scale,
                        rect.width * scale,
                        rect.height * scale,
                    ),
                },
            };
            self.apply_resize(change.key, change.after);
        }
    }

    pub fn commit_resize_with_undo(&mut self, mut changes: Vec<ResizeChange>) {
        changes.retain(|change| change.before != change.after);
        if !changes.is_empty() {
            self.record(Action::ResizeThings(changes));
        }
    }

    fn apply_resize(&mut self, key: ThingKey, geometry: ResizeGeometry) {
        let Some(thing) = self.thing_mut(key) else {
            return;
        };
        match (&mut thing.kind, geometry) {
            (Renderable::Text(text), ResizeGeometry::Text { position, size }) => {
                text.position = Some(position);
                text.size = size;
            }
            (Renderable::Image(image), ResizeGeometry::Image { rect }) => image.rect = rect,
            _ => {}
        }
    }

    pub fn edit_text_with_undo(&mut self, key: ThingKey, after: Text) {
        let Some(Thing {
            kind: Renderable::Text(text),
        }) = self.thing_mut(key)
        else {
            return;
        };
        if *text == after {
            return;
        }
        if after.content.is_empty() {
            self.remove_thing_with_undo(key);
        } else {
            let before = std::mem::replace(text, after.clone());
            self.record(Action::EditText { key, before, after });
        }
    }

    pub fn undo(&mut self) {
        self.swap_history(false);
    }

    pub fn redo(&mut self) {
        self.swap_history(true);
    }

    fn swap_history(&mut self, forward: bool) {
        loop {
            let action = if forward {
                self.redo_actions.pop()
            } else {
                self.undo_actions.pop()
            };
            let Some(action) = action else {
                return;
            };
            let applied = match &action {
                Action::AddThing(key) => self.set_visible(*key, forward),
                Action::RemoveThing(key) => self.set_visible(*key, !forward),
                Action::AddGroup(keys) | Action::RemoveGroup(keys) => {
                    let visible = matches!(action, Action::AddGroup(_)) == forward;
                    let mut changed = false;
                    for &key in keys {
                        changed |= self.set_visible(key, visible);
                    }
                    changed
                }
                Action::MoveThings(keys, delta) => {
                    self.apply_move(keys, if forward { *delta } else { -*delta });
                    true
                }
                Action::EditText { key, before, after } => {
                    if let Some(Thing {
                        kind: Renderable::Text(text),
                    }) = self.thing_mut(*key)
                    {
                        *text = if forward { after } else { before }.clone();
                        true
                    } else {
                        false
                    }
                }
                Action::ResizeThings(changes) => {
                    for change in changes {
                        self.apply_resize(
                            change.key,
                            if forward { change.after } else { change.before },
                        );
                    }
                    true
                }
            };
            if applied {
                if forward {
                    self.undo_actions.push(action);
                } else {
                    self.redo_actions.push(action);
                }
                return;
            }
        }
    }

    pub fn strokes_within_point(&self, point: Vector2, brush_size: f32) -> Vec<ThingKey> {
        self.things()
            .filter_map(|(key, thing)| {
                let Renderable::Stroke(stroke) = &thing.kind else {
                    return None;
                };
                if stroke.straight {
                    return stroke.hits_path(point, brush_size * 0.5).then_some(key);
                }
                stroke
                    .points
                    .iter()
                    .any(|p| {
                        check_collision_circles(
                            Vector2 { x: p.x, y: p.y },
                            stroke.brush_size / 2.0,
                            point,
                            brush_size / 2.0,
                        )
                    })
                    .then_some(key)
            })
            .collect()
    }

    pub fn delete_strokes(&mut self, keys: Vec<ThingKey>) {
        for key in keys {
            self.remove_thing_with_undo(key);
        }
    }

    fn remove_thing_with_undo(&mut self, key: ThingKey) {
        if self.set_visible(key, false) {
            self.record(Action::RemoveThing(key));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{CanvasImage, Stroke, TextColor};
    use raylib::math::rvec2;

    #[test]
    fn checkpoint_tracks_undo_branches_and_non_history_changes() {
        let mut d = Drawing::default();
        let add = |d: &mut Drawing| {
            d.add_thing_with_undo(Thing {
                kind: Renderable::Stroke(Stroke::new(Color::BLACK, 2.0)),
            })
        };
        add(&mut d);
        d.mark_saved();
        d.undo();
        assert!(d.dirty());
        d.redo();
        assert!(!d.dirty());
        d.undo();
        add(&mut d);
        assert!(d.dirty());
        d.mark_saved();
        d.background_color.0 = Color::BLUE;
        assert!(d.dirty());
        d.mark_saved();
        d.locations
            .push(crate::document::Location::new(Vector2::zero(), 1.));
        assert!(d.dirty());
    }

    #[test]
    fn restored_objects_keep_their_identity_and_stacking_order() {
        let mut drawing = Drawing::default();
        let a = drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke::new(Color::RED, 10.0)),
        });
        let b = drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke::new(Color::BLACK, 10.0)),
        });
        drawing.delete_strokes(vec![a]);
        assert!(drawing.thing(a).is_none());
        assert_eq!(drawing.history_counts(), (3, 0, 1));
        drawing.undo();
        assert_eq!(
            drawing.things().map(|(key, _)| key).collect::<Vec<_>>(),
            [a, b]
        );
        drawing.redo();
        assert!(drawing.thing(a).is_none());
        assert!(drawing.thing(b).is_some());
    }

    #[test]
    fn resize_redo_uses_the_same_ids_as_the_original_edit() {
        let mut drawing = Drawing::default();
        let text = drawing.add_thing_with_undo(Thing {
            kind: Renderable::Text(Text {
                content: "Text".into(),
                position: Some(rvec2(10, 20)),
                size: TextSize(20),
                color: TextColor::default(),
                font: Default::default(),
                scale: 1.,
            }),
        });
        let image = drawing.add_thing_with_undo(Thing {
            kind: Renderable::Image(CanvasImage {
                rect: rrect(30, 40, 100, 50),
                png_data: vec![],
            }),
        });
        let mut changes = drawing.capture_resize_changes(&[text, image]);
        drawing.preview_resize(&mut changes, Vector2::zero(), 2.0);
        drawing.commit_resize_with_undo(changes);
        for _ in 0..3 {
            drawing.undo();
        }
        assert_eq!(drawing.things().count(), 0);
        for _ in 0..3 {
            drawing.redo();
        }
        let Renderable::Text(thing) = &drawing.thing(text).unwrap().kind else {
            panic!("expected text");
        };
        assert_eq!(thing.position, Some(rvec2(20, 40)));
        assert_eq!(thing.size, TextSize(40));
        let Renderable::Image(thing) = &drawing.thing(image).unwrap().kind else {
            panic!("expected image");
        };
        assert_eq!(thing.rect, rrect(60, 80, 200, 100));
    }
}
