use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

use raylib::{
    check_collision_circles,
    color::Color,
    math::Vector2,
};
use serde::{Deserialize, Serialize};
use slotmap::SlotMap;

use crate::board_metadata::BoardMetadata;
use crate::geometry::rrect;
use crate::document::{
    Action, Location, Renderable, ResizeChange, ResizeGeometry, Text, TextColor, TextSize, Thing,
    ThingKey, Typeface,
};

#[derive(Clone, Deserialize, Serialize)]
pub struct BackgroundColor(pub Color);

impl Default for BackgroundColor {
    fn default() -> Self {
        Self(Color::WHITE)
    }
}

/// An erased or undone object keeps its slot and stacking position. History
/// and selection can refer to the same key for the life of the drawing.
#[derive(Clone, Deserialize, Serialize)]
struct Object {
    thing: Thing,
    visible: bool,
}

pub(crate) type SaveCheckpoint = Option<(usize, Color, usize)>;

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct Drawing {
    #[serde(skip)]
    pub(crate) checkpoint: SaveCheckpoint,
    #[serde(skip)]
    revision: u64,
    objects: SlotMap<ThingKey, Object>,
    // A key belongs to at most one group. Keep hidden members for undo/redo.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<Vec<ThingKey>>,
    #[serde(skip)]
    changed: Vec<ThingKey>,
    undo_actions: Vec<Action>,
    redo_actions: Vec<Action>,
    pub background_color: BackgroundColor,
    pub locations: Vec<crate::document::Location>,
    #[serde(default, skip_serializing_if = "BoardMetadata::is_empty")]
    pub(crate) metadata: BoardMetadata,
}

/// Edits already checked against the drawing by the command adapter.
pub(crate) enum BoardEdit {
    Add(Thing),
    AddWebPreview(Thing),
    SetText(ThingKey, String),
    SetTextStyle {
        key: ThingKey,
        size: Option<TextSize>,
        color: Option<TextColor>,
        font: Option<Typeface>,
    },
    SetMetadata(Box<BoardMetadata>),
    SetBackground(Color),
    AddLocation(Location),
    RenameLocation(usize, String),
    Move(Vec<ThingKey>, Vector2),
    Delete(Vec<ThingKey>),
    ChangeGroups(GroupChange),
    Duplicate(Vec<ThingKey>, Vector2),
    Resize(Vec<ThingKey>, Vector2, f32),
}

#[derive(Default)]
pub(crate) struct BatchResult {
    pub created: Vec<ThingKey>,
    pub open_web: Vec<ThingKey>,
}

pub(crate) struct GroupChange {
    before: Vec<Vec<ThingKey>>,
    after: Vec<Vec<ThingKey>>,
}

impl GroupChange {
    fn new(groups: &[Vec<ThingKey>], keys: &[ThingKey], group: bool) -> Self {
        let before: Vec<_> = intersecting_groups(groups, keys).cloned().collect();
        let after = if group {
            let mut members = keys.to_vec();
            members.extend(before.iter().flatten().copied());
            members.sort_unstable();
            members.dedup();
            vec![members]
        } else {
            Vec::new()
        };
        Self { before, after }
    }

    fn action(self) -> Option<Action> {
        (self.before != self.after).then_some(Action::ChangeGroups {
            before: self.before,
            after: self.after,
        })
    }
}

fn intersecting_groups<'a>(
    groups: &'a [Vec<ThingKey>],
    keys: &[ThingKey],
) -> impl Iterator<Item = &'a Vec<ThingKey>> + use<'a> {
    let keys: HashSet<_> = keys.iter().copied().collect();
    groups
        .iter()
        .filter(move |group| group.iter().any(|key| keys.contains(key)))
}

fn expand_groups(
    groups: &[Vec<ThingKey>],
    mut keys: Vec<ThingKey>,
    visible: impl Fn(ThingKey) -> bool,
) -> Vec<ThingKey> {
    if !keys.is_empty() && !groups.is_empty() {
        let initial_len = keys.len();
        let members: Vec<_> = intersecting_groups(groups, &keys)
            .flatten()
            .copied()
            .filter(|&key| visible(key))
            .collect();
        keys.extend(members);
        if keys.len() != initial_len {
            keys.sort_unstable();
            keys.dedup();
        }
    }
    keys
}

fn replace_groups(
    groups: &mut Vec<Vec<ThingKey>>,
    removed: &[Vec<ThingKey>],
    added: &[Vec<ThingKey>],
) {
    // The first member identifies the group even if hidden.
    let removed: HashSet<_> = removed.iter().filter_map(|group| group.first()).collect();
    groups.retain(|group| group.first().is_none_or(|key| !removed.contains(key)));
    groups.extend_from_slice(added);
}

/// Projects only visibility and group membership while validating a batch.
/// New objects cannot be referenced until their IDs are returned on commit.
pub(crate) struct GroupPlan<'a> {
    drawing: &'a Drawing,
    groups: Cow<'a, [Vec<ThingKey>]>,
    deleted: HashSet<ThingKey>,
}

impl GroupPlan<'_> {
    pub fn was_deleted(&self, key: ThingKey) -> bool {
        self.deleted.contains(&key)
    }

    pub fn expand(&self, keys: Vec<ThingKey>) -> Vec<ThingKey> {
        expand_groups(&self.groups, keys, |key| {
            !self.was_deleted(key) && self.drawing.thing(key).is_some()
        })
    }

    pub fn delete(&mut self, keys: &[ThingKey]) {
        self.deleted.extend(keys.iter().copied());
    }

    pub fn change(&mut self, keys: &[ThingKey], group: bool) -> GroupChange {
        let change = GroupChange::new(&self.groups, keys, group);
        if change.before != change.after {
            replace_groups(self.groups.to_mut(), &change.before, &change.after);
        }
        change
    }
}

impl Drawing {
    pub fn group_plan(&self) -> GroupPlan<'_> {
        GroupPlan {
            drawing: self,
            groups: Cow::Borrowed(&self.groups),
            deleted: HashSet::new(),
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn location_name(name: &str) -> String {
        name.trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect()
    }

    pub fn name_location(&mut self, index: usize, name: &str) {
        if let Some(action) = self.rename_location(index, Self::location_name(name)) {
            self.apply_action(&action, true);
            self.record(action);
        }
    }

    fn rename_location(&self, index: usize, after: String) -> Option<Action> {
        let before = &self.locations.get(index)?.name;
        (*before != after).then(|| Action::RenameLocation {
            index,
            before: before.clone(),
            after,
        })
    }

    pub fn add_location_with_undo(&mut self, location: Location) {
        let action = Action::AddLocation {
            index: self.locations.len(),
            location,
        };
        self.apply_action(&action, true);
        self.record(action);
    }

    pub fn commit_background_with_undo(&mut self, before: Color) {
        if let Some(action) = Self::background_change(before, self.background_color.0) {
            self.record(action);
        }
    }

    fn background_change(before: Color, after: Color) -> Option<Action> {
        (before != after).then_some(Action::BoardBackground { before, after })
    }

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
        self.revision += 1;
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

    pub fn add_objects_with_undo(
        &mut self,
        things: Vec<Thing>,
        groups: Vec<Vec<usize>>,
    ) -> Vec<ThingKey> {
        let keys = self.import_objects(things, groups);
        match keys.as_slice() {
            [] => {}
            [key] => self.record(Action::AddThing(*key)),
            _ => self.record(Action::AddGroup(keys.clone())),
        }
        keys
    }

    fn import_objects(&mut self, things: Vec<Thing>, groups: Vec<Vec<usize>>) -> Vec<ThingKey> {
        let keys: Vec<_> = things
            .into_iter()
            .map(|thing| self.import_thing(thing, true))
            .collect();
        self.groups.extend(groups.into_iter().map(|group| {
            let mut members: Vec<_> = group.into_iter().map(|index| keys[index]).collect();
            members.sort_unstable();
            members
        }));
        keys
    }

    pub fn copy_objects(&self, keys: &[ThingKey]) -> (Vec<Thing>, Vec<Vec<usize>>) {
        let mut indices = HashMap::new();
        let mut things = Vec::new();
        for &key in keys {
            if let Some(thing) = self.thing(key) {
                indices.insert(key, things.len());
                things.push(thing.clone());
            }
        }
        let groups = self
            .groups_intersecting(keys)
            .map(|group| {
                group
                    .iter()
                    .filter_map(|key| indices.get(key).copied())
                    .collect::<Vec<_>>()
            })
            .filter(|group| group.len() > 1)
            .collect();
        (things, groups)
    }

    pub fn groups(&self) -> impl Iterator<Item = &[ThingKey]> {
        self.groups.iter().map(Vec::as_slice)
    }

    pub fn groups_intersecting<'a>(
        &'a self,
        keys: &[ThingKey],
    ) -> impl Iterator<Item = &'a Vec<ThingKey>> + use<'a> {
        intersecting_groups(&self.groups, keys)
    }

    pub fn expand_selection(&self, keys: Vec<ThingKey>) -> Vec<ThingKey> {
        expand_groups(&self.groups, keys, |key| self.thing(key).is_some())
    }

    pub fn group_with_undo(&mut self, keys: &[ThingKey]) {
        if keys.len() >= 2 {
            self.change_groups_with_undo(keys, true);
        }
    }

    pub fn ungroup_with_undo(&mut self, keys: &[ThingKey]) {
        self.change_groups_with_undo(keys, false);
    }

    fn change_groups_with_undo(&mut self, keys: &[ThingKey], group: bool) {
        if let Some(action) = GroupChange::new(&self.groups, keys, group).action() {
            self.apply_action(&action, true);
            self.record(action);
        }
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
                    Renderable::Card(card) => ResizeGeometry::Card { rect: card.rect },
                    Renderable::Stroke(stroke) => ResizeGeometry::Stroke {
                        points: stroke.points.clone(),
                        brush_size: stroke.brush_size,
                    },
                };
                Some(ResizeChange {
                    key,
                    after: geometry.clone(),
                    before: geometry,
                })
            })
            .collect()
    }

    pub fn preview_resize(&mut self, changes: &mut [ResizeChange], anchor: Vector2, scale: f32) {
        Self::scale_geometry(changes, anchor, scale);
        for change in changes {
            self.apply_resize(change.key, &change.after);
        }
    }

    fn scale_geometry(changes: &mut [ResizeChange], anchor: Vector2, scale: f32) {
        let coordinate = |value: f32, origin: f32| {
            if scale == 1. {
                value
            } else {
                origin + (value - origin) * scale
            }
        };
        for change in changes {
            match (&change.before, &mut change.after) {
                (
                    ResizeGeometry::Text { position, size },
                    ResizeGeometry::Text {
                        position: out_position,
                        size: out_size,
                    },
                ) => {
                    out_position.x = coordinate(position.x, anchor.x);
                    out_position.y = coordinate(position.y, anchor.y);
                    *out_size = if scale == 1. {
                        *size
                    } else {
                        TextSize(((size.0 as f32 * scale).round() as u32).max(1))
                    };
                }
                (ResizeGeometry::Image { rect }, ResizeGeometry::Image { rect: out })
                | (ResizeGeometry::Card { rect }, ResizeGeometry::Card { rect: out }) => {
                    *out = rrect(
                        coordinate(rect.x, anchor.x),
                        coordinate(rect.y, anchor.y),
                        rect.width * scale,
                        rect.height * scale,
                    );
                }
                (
                    ResizeGeometry::Stroke { points, brush_size },
                    ResizeGeometry::Stroke {
                        points: out_points,
                        brush_size: out_size,
                    },
                ) => {
                    // Reuse the captured output buffer on each pointer update.
                    for (point, out) in points.iter().zip(out_points) {
                        out.x = coordinate(point.x, anchor.x);
                        out.y = coordinate(point.y, anchor.y);
                    }
                    *out_size = brush_size * scale;
                }
                _ => unreachable!("resize preserves the geometry type"),
            }
        }
    }

    pub fn commit_resize_with_undo(&mut self, mut changes: Vec<ResizeChange>) {
        changes.retain(|change| change.before != change.after);
        if !changes.is_empty() {
            self.record(Action::ResizeThings(changes));
        }
    }

    fn apply_resize(&mut self, key: ThingKey, geometry: &ResizeGeometry) {
        let Some(thing) = self.thing_mut(key) else {
            return;
        };
        match (&mut thing.kind, geometry) {
            (Renderable::Text(text), ResizeGeometry::Text { position, size }) => {
                text.position = Some(*position);
                text.size = *size;
            }
            (Renderable::Image(image), ResizeGeometry::Image { rect }) => image.rect = *rect,
            (Renderable::Card(card), ResizeGeometry::Card { rect }) => card.rect = *rect,
            (Renderable::Stroke(stroke), ResizeGeometry::Stroke { points, brush_size }) => {
                stroke.points.clone_from(points);
                stroke.brush_size = *brush_size;
            }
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

    fn text_edit(&self, key: ThingKey, patch: impl FnOnce(&mut Text)) -> Option<Action> {
        let Renderable::Text(before) = &self.thing(key)?.kind else {
            return None;
        };
        let mut after = before.clone();
        patch(&mut after);
        (after != *before).then(|| Action::EditText {
            key,
            before: before.clone(),
            after,
        })
    }

    pub(crate) fn commit_batch(&mut self, edits: Vec<BoardEdit>) -> BatchResult {
        let mut result = BatchResult::default();
        let mut actions = Vec::new();
        for edit in edits {
            let open_web = matches!(&edit, BoardEdit::AddWebPreview(_));
            let action = match edit {
                BoardEdit::Add(thing) | BoardEdit::AddWebPreview(thing) => {
                    let key = self.import_thing(thing, true);
                    result.created.push(key);
                    if open_web {
                        result.open_web.push(key);
                    }
                    actions.push(Action::AddThing(key));
                    continue;
                }
                BoardEdit::Duplicate(keys, delta) => {
                    let (mut things, groups) = self.copy_objects(&keys);
                    for thing in &mut things {
                        thing.translate(delta);
                    }
                    let keys = self.import_objects(things, groups);
                    result.created.extend(keys.iter().copied());
                    match keys.as_slice() {
                        [] => {}
                        [key] => actions.push(Action::AddThing(*key)),
                        _ => actions.push(Action::AddGroup(keys)),
                    }
                    continue;
                }
                BoardEdit::ChangeGroups(change) => match change.action() {
                    Some(action) => action,
                    None => continue,
                },
                BoardEdit::Resize(keys, anchor, scale) => {
                    let mut changes = self.capture_resize_changes(&keys);
                    Self::scale_geometry(&mut changes, anchor, scale);
                    changes.retain(|change| change.before != change.after);
                    if changes.is_empty() {
                        continue;
                    }
                    Action::ResizeThings(changes)
                }
                BoardEdit::SetText(key, content) => {
                    let Some(edit) = self.text_edit(key, |text| text.content = content) else {
                        continue;
                    };
                    edit
                }
                BoardEdit::SetTextStyle {
                    key,
                    size,
                    color,
                    font,
                } => {
                    let Some(edit) = self.text_edit(key, |text| {
                        text.size = size.unwrap_or(text.size);
                        text.color = color.unwrap_or(text.color);
                        text.font = font.unwrap_or(text.font);
                    }) else {
                        continue;
                    };
                    edit
                }
                BoardEdit::SetMetadata(after) if *after != self.metadata => Action::BoardMetadata {
                    before: Box::new(self.metadata.clone()),
                    after,
                },
                BoardEdit::SetMetadata(_) => continue,
                BoardEdit::SetBackground(after) => {
                    match Self::background_change(self.background_color.0, after) {
                        Some(action) => action,
                        None => continue,
                    }
                }
                BoardEdit::AddLocation(location) => Action::AddLocation {
                    index: self.locations.len(),
                    location,
                },
                BoardEdit::RenameLocation(index, name) => match self.rename_location(index, name) {
                    Some(action) => action,
                    None => continue,
                },
                BoardEdit::Move(keys, delta) if delta != Vector2::zero() => {
                    Action::MoveThings(keys, delta)
                }
                BoardEdit::Move(_, _) => continue,
                BoardEdit::Delete(keys) => Action::RemoveGroup(keys),
            };
            if self.apply_action(&action, true) {
                actions.push(action);
            }
        }
        if !actions.is_empty() {
            self.record(Action::Batch(actions));
        }
        result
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
            if self.apply_action(&action, forward) {
                self.revision += 1;
                if forward {
                    self.undo_actions.push(action);
                } else {
                    self.redo_actions.push(action);
                }
                return;
            }
        }
    }

    fn apply_action(&mut self, action: &Action, forward: bool) -> bool {
        match action {
            Action::Batch(actions) => {
                let mut changed = false;
                if forward {
                    for action in actions {
                        changed |= self.apply_action(action, true);
                    }
                } else {
                    for action in actions.iter().rev() {
                        changed |= self.apply_action(action, false);
                    }
                }
                changed
            }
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
            Action::ChangeGroups { before, after } => {
                if forward {
                    replace_groups(&mut self.groups, before, after);
                } else {
                    replace_groups(&mut self.groups, after, before);
                }
                true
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
            Action::BoardMetadata { before, after } => {
                self.metadata = (**if forward { after } else { before }).clone();
                true
            }
            Action::BoardBackground { before, after } => {
                self.background_color.0 = if forward { *after } else { *before };
                true
            }
            Action::AddLocation { index, location } => {
                if forward && *index <= self.locations.len() {
                    self.locations.insert(*index, location.clone());
                    true
                } else if !forward && *index < self.locations.len() {
                    self.locations.remove(*index);
                    true
                } else {
                    false
                }
            }
            Action::RenameLocation { index, before, after } => {
                let Some(location) = self.locations.get_mut(*index) else {
                    return false;
                };
                location.name = if forward { after } else { before }.clone();
                true
            }
            Action::ResizeThings(changes) => {
                for change in changes {
                    let geometry = if forward {
                        &change.after
                    } else {
                        &change.before
                    };
                    self.apply_resize(change.key, geometry);
                }
                true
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
    use crate::document::{CanvasImage, Point, Stroke, TextColor};
    use crate::geometry::rvec2;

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
    fn merging_groups_is_flat_and_undo_restores_the_previous_groups() {
        let mut drawing = Drawing::default();
        let keys = drawing.add_objects_with_undo(
            (0..4)
                .map(|_| Thing {
                    kind: Renderable::Stroke(Stroke::new(Color::BLACK, 2.)),
                })
                .collect(),
            Vec::new(),
        );
        drawing.group_with_undo(&keys[..2]);
        drawing.group_with_undo(&keys[2..]);
        drawing.group_with_undo(&keys);
        assert_eq!(drawing.expand_selection(vec![keys[0]]), keys);
        drawing.group_with_undo(&keys);
        assert_eq!(drawing.history_depths(), (4, 0));
        drawing.undo();
        assert_eq!(drawing.expand_selection(vec![keys[0]]), keys[..2]);
        assert_eq!(drawing.expand_selection(vec![keys[3]]), keys[2..]);
        drawing.redo();
        drawing.ungroup_with_undo(&keys);
        assert_eq!(drawing.expand_selection(vec![keys[0]]), [keys[0]]);
        assert_eq!(drawing.expand_selection(vec![keys[3]]), [keys[3]]);
    }

    #[test]
    fn mixed_resize_undoes_as_one_edit_and_redoes_with_the_same_ids() {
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
                png_data: Default::default(),
            }),
        });
        let ink = drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke {
                points: vec![Point { x: 2., y: 4. }, Point { x: 6., y: 8. }],
                brush_size: 3.,
                color: Color::RED,
                straight: true,
            }),
        });
        let keys = [text, image, ink];
        let originals = keys.map(|key| drawing.thing(key).unwrap().clone());
        let mut changes = drawing.capture_resize_changes(&keys);
        drawing.preview_resize(&mut changes, Vector2::zero(), 2.0);
        drawing.commit_resize_with_undo(changes);
        drawing.undo();
        for (key, original) in keys.into_iter().zip(&originals) {
            assert_eq!(drawing.thing(key), Some(original));
        }
        for _ in keys {
            drawing.undo();
        }
        assert_eq!(drawing.things().count(), 0);
        for _ in 0..4 {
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
        let Renderable::Stroke(thing) = &drawing.thing(ink).unwrap().kind else {
            panic!("expected stroke");
        };
        assert_eq!(
            thing.points,
            [Point { x: 4., y: 8. }, Point { x: 12., y: 16. }]
        );
        assert_eq!(thing.brush_size, 6.);
        assert_eq!(thing.color, Color::RED);
        assert!(thing.straight);
    }
}
