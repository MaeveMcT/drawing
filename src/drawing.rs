use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{Arc, Weak},
};

use raylib::{
    check_collision_circles,
    color::Color,
    math::{Rectangle, Vector2},
};
use serde::{Deserialize, Serialize};
use slotmap::{Key, SlotMap};

use crate::board_metadata::BoardMetadata;
use crate::document::{
    Action, Location, MoveChange, Renderable, ResizeChange, ResizeGeometry, Text, TextColor,
    TextSize, Thing, ThingKey, Typeface,
};
use crate::geometry::rrect;
use crate::history::{History, HistoryDelta, HistoryId};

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
    thing: Arc<Thing>,
    visible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    z: Option<i64>,
}

fn slot_rank(key: ThingKey) -> i64 {
    i64::from(key.data().as_ffi() as u32)
}

impl Object {
    fn stacking_rank(&self, key: ThingKey) -> i64 {
        self.z.unwrap_or_else(|| {
            // Pre-layering boards painted by type, then by slot within each type.
            let band = match self.thing.kind {
                Renderable::Image(_) => -3,
                Renderable::Text(_) | Renderable::Card(_) => -2,
                Renderable::Stroke(_) => -1,
            };
            (band << 32) + slot_rank(key)
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum LayerPlacement {
    Front,
    Back,
    Forward,
    Backward,
    Above(ThingKey),
    Below(ThingKey),
}

pub(crate) type SaveCheckpoint = Option<(HistoryId, HistoryId, usize, Color, usize)>;

#[derive(Default, Deserialize, Serialize)]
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
    #[serde(default)]
    pub(crate) history: History,
    #[serde(default, skip_serializing)]
    undo_actions: Vec<Action>,
    #[serde(default, skip_serializing)]
    redo_actions: Vec<Action>,
    #[serde(skip)]
    journal_objects: HashMap<ThingKey, ObjectChange>,
    #[serde(skip)]
    journal_groups: bool,
    #[serde(skip)]
    journal_layers: HashSet<ThingKey>,
    #[serde(skip)]
    layers_changed: bool,
    #[serde(skip)]
    journal_metadata: bool,
    #[serde(skip)]
    journal_locations: bool,
    pub background_color: BackgroundColor,
    pub locations: Vec<crate::document::Location>,
    #[serde(default, skip_serializing_if = "BoardMetadata::is_empty")]
    pub(crate) metadata: BoardMetadata,
}

/// A committed patch for autosave: only touched objects, new history and changed properties.
#[derive(Deserialize, Serialize)]
pub(crate) struct DrawingDelta {
    history: HistoryDelta,
    objects: Vec<(ThingKey, ObjectPatch)>,
    groups: Option<Vec<Vec<ThingKey>>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    layers: Vec<(ThingKey, i64)>,
    metadata: Option<BoardMetadata>,
    locations: Option<Vec<Location>>,
    background: BackgroundColor,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ObjectChange {
    Visibility,
    Geometry,
    Added,
}

#[derive(Deserialize, Serialize)]
enum ObjectPatch {
    Added(Object),
    Visibility(bool),
    ImageRect { rect: Rectangle, visible: bool },
    Replace(Object),
}

/// Edits already checked against the drawing by the command adapter.
pub(crate) enum BoardEdit {
    Add(Thing),
    AddWebPreview(Thing),
    SetText(ThingKey, String, Option<bool>),
    SetColor(ThingKey, Color),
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
    SetLocationFavourite(usize, bool),
    Move(Vec<ThingKey>, Vector2),
    Delete(Vec<ThingKey>),
    ChangeGroups(GroupChange),
    Restack(Vec<ThingKey>, LayerPlacement),
    Duplicate(Vec<ThingKey>, Vector2),
    Resize(Vec<ThingKey>, Vector2, f32),
}

#[derive(Default)]
pub(crate) struct BatchResult {
    pub created: Vec<ThingKey>,
    pub open_web: Vec<ThingKey>,
    pub touched: Vec<ThingKey>,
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

    pub(crate) fn members(&self) -> impl Iterator<Item = ThingKey> + '_ {
        self.before.iter().chain(&self.after).flatten().copied()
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

    pub(crate) fn toggle_location_favourite(&mut self, index: usize) {
        if let Some(location) = self.locations.get(index)
            && let Some(action) = self.location_favourite_change(index, !location.favourite)
        {
            self.apply_action(&action, true);
            self.record(action);
        }
    }

    fn location_favourite_change(&self, index: usize, after: bool) -> Option<Action> {
        let before = self.locations.get(index)?.favourite;
        (before != after).then_some(Action::SetLocationFavourite { index, before, after })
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
        self.checkpoint = Some(self.save_position());
    }

    pub fn dirty(&self) -> bool {
        self.checkpoint
            .is_none_or(|(current, _, _, background, locations)| {
                current != self.history.current()
                    || background != self.background_color.0
                    || locations != self.locations.len()
            })
    }

    /// The canvas can look unchanged while a new branch still needs saving.
    pub fn unsaved(&self) -> bool {
        self.checkpoint != Some(self.save_position())
    }

    fn save_position(&self) -> (HistoryId, HistoryId, usize, Color, usize) {
        (
            self.history.current(),
            self.history.tip(),
            self.history.len(),
            self.background_color.0,
            self.locations.len(),
        )
    }

    fn record(&mut self, action: Action) {
        self.history.record(action);
        self.revision += 1;
    }

    pub fn things(&self) -> impl Iterator<Item = (ThingKey, &Thing)> {
        self.objects
            .iter()
            .filter_map(|(key, object)| object.visible.then_some((key, object.thing.as_ref())))
    }

    pub(crate) fn stacking_rank(&self, key: ThingKey) -> i64 {
        self.objects[key].stacking_rank(key)
    }

    pub(crate) fn take_layers_changed(&mut self) -> bool {
        std::mem::take(&mut self.layers_changed)
    }

    pub fn thing(&self, key: ThingKey) -> Option<&Thing> {
        self.objects
            .get(key)
            .filter(|object| object.visible)
            .map(|object| object.thing.as_ref())
    }

    // A weak handle identifies the captured geometry without retaining it or
    // forcing edits to clone it. Arc::make_mut invalidates the old handle.
    pub(crate) fn thing_versions(&self) -> impl Iterator<Item = (ThingKey, Weak<Thing>)> + '_ {
        self.objects
            .iter()
            .filter(|(_, object)| object.visible)
            .map(|(key, object)| (key, Arc::downgrade(&object.thing)))
    }

    fn mark_changed(&mut self, key: ThingKey, change: ObjectChange) {
        self.changed.push(key);
        self.journal_objects
            .entry(key)
            .and_modify(|prior| *prior = (*prior).max(change))
            .or_insert(change);
    }

    pub(crate) fn has_pending_changes(&self) -> bool {
        !self.changed.is_empty()
    }

    pub fn take_changed(&mut self) -> Vec<ThingKey> {
        std::mem::take(&mut self.changed)
    }

    fn thing_mut(&mut self, key: ThingKey) -> Option<&mut Thing> {
        self.mark_changed(key, ObjectChange::Geometry);
        self.objects
            .get_mut(key)
            .filter(|object| object.visible)
            .map(|object| Arc::make_mut(&mut object.thing))
    }

    pub fn history_depths(&self) -> (usize, usize) {
        let undo = self.history.depth(self.history.current());
        (undo, self.history.depth(self.history.tip()) - undo)
    }

    pub fn history_counts(&self) -> (usize, usize, usize) {
        let (undo, redo) = self.history_depths();
        (
            undo,
            redo,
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
        let (keys, action) = self.import_objects(things, groups);
        if let Some(action) = action {
            self.record(action);
        }
        keys
    }

    fn import_objects(
        &mut self,
        things: Vec<Thing>,
        groups: Vec<Vec<usize>>,
    ) -> (Vec<ThingKey>, Option<Action>) {
        let keys: Vec<_> = things
            .into_iter()
            .map(|thing| self.import_thing(thing, true))
            .collect();
        let action = match keys.as_slice() {
            [] => None,
            [key] => Some(Action::AddThing(*key)),
            _ if groups.is_empty() => Some(Action::AddGroup(keys.clone())),
            _ => {
                let after = groups
                    .into_iter()
                    .map(|group| {
                        let mut members: Vec<_> =
                            group.into_iter().map(|index| keys[index]).collect();
                        members.sort_unstable();
                        members
                    })
                    .collect();
                let grouping = Action::ChangeGroups {
                    before: Vec::new(),
                    after,
                };
                self.apply_action(&grouping, true);
                Some(Action::Batch(vec![
                    Action::AddGroup(keys.clone()),
                    grouping,
                ]))
            }
        };
        (keys, action)
    }

    pub fn copy_objects(&self, keys: &[ThingKey]) -> (Vec<Thing>, Vec<Vec<usize>>) {
        let mut indices = HashMap::new();
        let mut things = Vec::new();
        let mut ordered: Vec<_> = keys.iter().copied().filter(|&key| self.thing(key).is_some()).collect();
        ordered.sort_unstable_by_key(|&key| self.stacking_rank(key));
        ordered.dedup();
        for key in ordered {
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

    pub(crate) fn restack_with_undo(&mut self, keys: &[ThingKey], placement: LayerPlacement) {
        let keys = self.expand_selection(keys.to_vec());
        if let Some(action) = self.restack(&keys, placement) {
            self.apply_action(&action, true);
            self.record(action);
        }
    }

    fn restack(&self, keys: &[ThingKey], placement: LayerPlacement) -> Option<Action> {
        use LayerPlacement::*;
        if keys.is_empty() {
            return None;
        }
        let selected: HashSet<_> = keys.iter().copied().collect();
        let mut before: Vec<_> = self.things().map(|(key, _)| (self.stacking_rank(key), key)).collect();
        before.sort_unstable();
        let (block, mut remaining): (Vec<_>, Vec<_>) = before.iter().copied()
            .partition(|&(_, key)| selected.contains(&key));
        let back = block.first()?;
        let front = block.last()?;
        let placement = match placement {
            Forward => Above(remaining.iter().find(|entry| *entry > front)?.1),
            Backward => Below(remaining.iter().rev().find(|entry| *entry < back)?.1),
            other => other,
        };
        let insertion = match placement {
            Front => remaining.len(),
            Back => 0,
            Above(key) | Below(key) => {
                let references: HashSet<_> = self.expand_selection(vec![key]).into_iter().collect();
                if references.iter().any(|key| selected.contains(key)) {
                    return None;
                }
                let is_reference = |&(_, key): &(i64, ThingKey)| references.contains(&key);
                if matches!(placement, Above(_)) {
                    remaining.iter().rposition(is_reference)? + 1
                } else {
                    remaining.iter().position(is_reference)?
                }
            }
            Forward | Backward => unreachable!(),
        };
        remaining.splice(insertion..insertion, block);
        // Permute existing ranks rather than assigning new ones. New slots
        // always have a larger rank, even after undo or a branch switch.
        let changes: Vec<_> = before.into_iter().zip(remaining)
            .filter_map(|((after, _), (before, key))| (before != after).then_some((key, before, after)))
            .collect();
        (!changes.is_empty()).then_some(Action::Restack(changes))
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
        self.insert_thing(thing, visible, false)
    }

    pub(crate) fn import_legacy_thing(&mut self, thing: Thing, visible: bool) -> ThingKey {
        self.insert_thing(thing, visible, true)
    }

    fn insert_thing(&mut self, thing: Thing, visible: bool, legacy: bool) -> ThingKey {
        let key = self.objects.insert_with_key(|key| Object {
            thing: Arc::new(thing),
            visible,
            z: (!legacy).then(|| slot_rank(key)),
        });
        self.mark_changed(key, ObjectChange::Added);
        key
    }

    pub(crate) fn import_history(&mut self, undo: Vec<Action>, redo: Vec<Action>) {
        let current = undo.len();
        for action in undo.into_iter().chain(redo.into_iter().rev()) {
            self.history.record(action);
        }
        self.history.arrive(current, &[]);
        self.clear_journal_changes();
    }

    pub(crate) fn prepare_history(&mut self) -> bool {
        let undo = std::mem::take(&mut self.undo_actions);
        let redo = std::mem::take(&mut self.redo_actions);
        if !undo.is_empty() || !redo.is_empty() {
            if self.history.len() != 0 {
                return false;
            }
            self.import_history(undo, redo);
        }
        if !self.history.valid() {
            return false;
        }
        self.history.rebuild_forks();
        true
    }

    pub(crate) fn clear_journal_changes(&mut self) {
        self.journal_objects.clear();
        self.journal_groups = false;
        self.journal_layers.clear();
        self.journal_locations = false;
        self.journal_metadata = false;
        self.history.clear_changes();
    }

    pub(crate) fn checkpoint_copy(&self) -> Self {
        Self {
            objects: self.objects.clone(),
            groups: self.groups.clone(),
            history: self.history.checkpoint_copy(),
            background_color: self.background_color.clone(),
            locations: self.locations.clone(),
            metadata: self.metadata.clone(),
            ..Self::default()
        }
    }

    pub(crate) fn capture_delta(&mut self, start: usize, locations_changed: bool) -> DrawingDelta {
        let mut objects: Vec<_> = self
            .journal_objects
            .drain()
            .filter_map(|(key, change)| {
                let object = self.objects.get(key)?;
                let patch = match (change, &object.thing.kind) {
                    (ObjectChange::Added, _) => ObjectPatch::Added(object.clone()),
                    (ObjectChange::Visibility, _) => ObjectPatch::Visibility(object.visible),
                    (ObjectChange::Geometry, Renderable::Image(image)) => ObjectPatch::ImageRect {
                        rect: image.rect,
                        visible: object.visible,
                    },
                    (ObjectChange::Geometry, _) => ObjectPatch::Replace(object.clone()),
                };
                Some((key, patch))
            })
            .collect();
        // New objects must be inserted in their original slot order on recovery.
        objects.sort_unstable_by_key(|(key, _)| key.data().as_ffi());
        DrawingDelta {
            history: self.history.capture(start),
            objects,
            groups: std::mem::take(&mut self.journal_groups).then(|| self.groups.clone()),
            layers: std::mem::take(&mut self.journal_layers).into_iter()
                .map(|key| (key, self.stacking_rank(key))).collect(),
            metadata: std::mem::take(&mut self.journal_metadata).then(|| self.metadata.clone()),
            locations: (std::mem::take(&mut self.journal_locations) || locations_changed)
                .then(|| self.locations.clone()),
            background: self.background_color.clone(),
        }
    }

    pub(crate) fn apply_delta(&mut self, delta: DrawingDelta) -> bool {
        for (key, patch) in delta.objects {
            if let ObjectPatch::Added(object) = patch {
                if self.objects.insert(object) != key {
                    return false;
                }
                continue;
            }
            let Some(existing) = self.objects.get_mut(key) else {
                return false;
            };
            match patch {
                ObjectPatch::Added(_) => unreachable!(),
                ObjectPatch::Visibility(visible) => existing.visible = visible,
                ObjectPatch::Replace(object) => *existing = object,
                ObjectPatch::ImageRect { rect, visible } => {
                    let Renderable::Image(image) = &mut Arc::make_mut(&mut existing.thing).kind
                    else {
                        return false;
                    };
                    image.rect = rect;
                    existing.visible = visible;
                }
            }
        }
        if let Some(groups) = delta.groups {
            self.groups = groups;
        }
        for (key, z) in delta.layers {
            let Some(object) = self.objects.get_mut(key) else { return false };
            object.z = Some(z);
        }
        if let Some(metadata) = delta.metadata {
            self.metadata = metadata;
        }
        if let Some(locations) = delta.locations {
            self.locations = locations;
        }
        self.background_color = delta.background;
        self.history.apply(delta.history)
    }

    fn set_visible(&mut self, key: ThingKey, visible: bool) -> bool {
        let Some(object) = self.objects.get_mut(key) else {
            return false;
        };
        let changed = object.visible != visible;
        object.visible = visible;
        if changed {
            self.mark_changed(key, ObjectChange::Visibility);
        }
        changed
    }

    pub fn move_things_with_undo(&mut self, keys: &[ThingKey], offset: Vector2) {
        if let Some(action) = self.translate_action(keys, offset) {
            self.record(action);
        }
    }

    fn translate_action(&mut self, keys: &[ThingKey], offset: Vector2) -> Option<Action> {
        if offset == Vector2::zero() {
            return None;
        }
        let mut changes = Vec::new();
        for &key in keys {
            let Some(thing) = self.thing_mut(key) else {
                continue;
            };
            let mut undo_corrections = Vec::new();
            thing.map_positions(|i, before| {
                let after = before + offset;
                if after - offset != before {
                    undo_corrections.push((i, before));
                }
                after
            });
            changes.push(MoveChange {
                key,
                undo_corrections,
            });
        }
        (!changes.is_empty()).then_some(Action::TranslateThings(changes, offset))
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
        let first_change = self.changed.len();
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
                    let (keys, action) = self.import_objects(things, groups);
                    result.created.extend(keys);
                    actions.extend(action);
                    continue;
                }
                BoardEdit::ChangeGroups(change) => {
                    if change.before != change.after {
                        result.touched.extend(change.members());
                    }
                    match change.action() {
                        Some(action) => action,
                        None => continue,
                    }
                }
                BoardEdit::Restack(keys, placement) => {
                    let Some(action) = self.restack(&keys, placement) else { continue };
                    result.touched.extend(keys);
                    action
                }
                BoardEdit::Resize(keys, anchor, scale) => {
                    let mut changes = self.capture_resize_changes(&keys);
                    Self::scale_geometry(&mut changes, anchor, scale);
                    changes.retain(|change| change.before != change.after);
                    if changes.is_empty() {
                        continue;
                    }
                    Action::ResizeThings(changes)
                }
                BoardEdit::SetText(key, content, markdown) => {
                    let Some(edit) = self.text_edit(key, |text| {
                        text.content = content;
                        text.markdown = markdown.unwrap_or(text.markdown);
                    }) else {
                        continue;
                    };
                    edit
                }
                BoardEdit::SetColor(key, after) => {
                    match self.thing(key).map(|thing| &thing.kind) {
                        Some(Renderable::Stroke(stroke)) if stroke.color != after => Action::StrokeColor { key, before: stroke.color, after },
                        Some(Renderable::Text(_)) => {
                            let Some(action) = self.text_edit(key, |text| text.color = TextColor(after)) else { continue; };
                            action
                        }
                        _ => continue,
                    }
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
                BoardEdit::SetLocationFavourite(index, favourite) => {
                    match self.location_favourite_change(index, favourite) {
                        Some(action) => action,
                        None => continue,
                    }
                }
                BoardEdit::RenameLocation(index, name) => match self.rename_location(index, name) {
                    Some(action) => action,
                    None => continue,
                },
                BoardEdit::Move(keys, delta) => {
                    actions.extend(self.translate_action(&keys, delta));
                    continue;
                }
                BoardEdit::Delete(keys) => Action::RemoveGroup(keys),
            };
            if self.apply_action(&action, true) {
                actions.push(action);
            }
        }
        if !actions.is_empty() {
            self.record(Action::Batch(actions));
        }
        result.touched.extend(self.changed[first_change..].iter().copied());
        result.touched.sort_unstable();
        result.touched.dedup();
        result
    }

    pub fn undo(&mut self) {
        if let Some(edit) = self.history.edit(self.history.current()) {
            self.restore_history(edit.parent);
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.history.preferred(self.history.current()) {
            self.restore_history(next);
        }
    }

    pub(crate) fn restore_history(&mut self, target: HistoryId) -> bool {
        let Some((undo, redo)) = self.history.route(target) else {
            return false;
        };
        if undo.is_empty() && redo.is_empty() {
            return false;
        }
        for (ids, forward) in [(&undo, false), (&redo, true)] {
            for &id in ids {
                let action = Arc::clone(&self.history.edit(id).unwrap().action);
                self.apply_action(&action, forward);
            }
        }
        self.history.arrive(target, &redo);
        self.revision += 1;
        true
    }

    /// A disposable canvas state, sharing geometry until a historical edit touches it.
    /// The live board, edit tree, dirty state and revision never change.
    pub(crate) fn preview_history(&self, target: HistoryId) -> Option<Self> {
        let mut view = Self {
            objects: self.objects.clone(),
            groups: self.groups.clone(),
            background_color: self.background_color.clone(),
            locations: self.locations.clone(),
            metadata: self.metadata.clone(),
            ..Self::default()
        };
        self.update_history_preview(&mut view, self.history.current(), target)
            .then_some(view)
    }

    pub(crate) fn update_history_preview(
        &self,
        view: &mut Self,
        from: HistoryId,
        target: HistoryId,
    ) -> bool {
        let Some((undo, redo)) = self.history.route_from(from, target) else {
            return false;
        };
        for (ids, forward) in [(undo, false), (redo, true)] {
            for id in ids {
                view.apply_action(&self.history.edit(id).unwrap().action, forward);
            }
        }
        view.clear_journal_changes();
        true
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
                self.journal_groups = true;
                if forward {
                    replace_groups(&mut self.groups, before, after);
                } else {
                    replace_groups(&mut self.groups, after, before);
                }
                true
            }
            Action::Restack(changes) => {
                for &(key, before, after) in changes {
                    if let Some(object) = self.objects.get_mut(key) {
                        object.z = Some(if forward { after } else { before });
                        self.journal_layers.insert(key);
                    }
                }
                self.layers_changed = true;
                true
            }
            Action::MoveThings(keys, delta) => {
                self.apply_move(keys, if forward { *delta } else { -*delta });
                true
            }
            Action::TranslateThings(changes, delta) => {
                let mut changed = false;
                // Undo in reverse order, even if a legacy caller supplied duplicate keys.
                let mut order = changes.iter();
                while let Some(change) = if forward {
                    order.next()
                } else {
                    order.next_back()
                } {
                    let Some(thing) = self.thing_mut(change.key) else {
                        continue;
                    };
                    changed = true;
                    if forward {
                        thing.translate(*delta);
                    } else {
                        let mut corrections = change.undo_corrections.iter().peekable();
                        thing.map_positions(|i, point| {
                            if corrections.peek().is_some_and(|(index, _)| *index == i) {
                                corrections.next().unwrap().1
                            } else {
                                point - *delta
                            }
                        });
                    }
                }
                changed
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
            Action::StrokeColor { key, before, after } => {
                let Some(Thing { kind: Renderable::Stroke(stroke) }) = self.thing_mut(*key) else { return false; };
                stroke.color = if forward { *after } else { *before };
                true
            }
            Action::BoardMetadata { before, after } => {
                self.journal_metadata = true;
                self.metadata = (**if forward { after } else { before }).clone();
                true
            }
            Action::BoardBackground { before, after } => {
                self.background_color.0 = if forward { *after } else { *before };
                true
            }
            Action::AddLocation { index, location } => {
                self.journal_locations = true;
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
            Action::RenameLocation {
                index,
                before,
                after,
            } => {
                self.journal_locations = true;
                let Some(location) = self.locations.get_mut(*index) else {
                    return false;
                };
                location.name = if forward { after } else { before }.clone();
                true
            }
            Action::SetLocationFavourite { index, before, after } => {
                let Some(location) = self.locations.get_mut(*index) else {
                    return false;
                };
                location.favourite = if forward { *after } else { *before };
                self.journal_locations = true;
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
    fn jumping_between_move_branches_does_not_accumulate_rounding_errors() {
        let mut drawing = Drawing::default();
        let key = drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke {
                points: vec![Point { x: 0.125, y: 0.5 }],
                ..Stroke::new(Color::BLACK, 2.)
            }),
        });
        drawing.move_things_with_undo(&[key], rvec2(9_000_000., 0.));
        drawing.undo();
        drawing.move_things_with_undo(&[key], rvec2(2., 0.));
        let x = |d: &Drawing| match &d.thing(key).unwrap().kind {
            Renderable::Stroke(stroke) => stroke.points[0].x,
            _ => unreachable!(),
        };
        for _ in 0..10 {
            assert!(drawing.restore_history(2));
            assert_eq!(x(&drawing), 9_000_000.);
            assert!(drawing.restore_history(3));
            assert_eq!(x(&drawing), 2.125);
        }
        drawing.undo();
        assert_eq!(x(&drawing), 0.125);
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
                markdown: false,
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
