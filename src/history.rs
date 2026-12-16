//! Stable edit IDs and a preferred redo path. The root (0) has no edit.
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::document::Action;

pub(crate) type HistoryId = usize;

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Edit {
    pub parent: HistoryId,
    pub action: Arc<Action>,
    depth: usize,
    preferred: Option<HistoryId>,
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct History {
    edits: Vec<Edit>,
    root_preferred: Option<HistoryId>,
    current: HistoryId,
    tip: HistoryId,
    #[serde(skip)]
    changed: HashSet<HistoryId>,
    #[serde(skip)]
    forks: HashMap<HistoryId, Vec<HistoryId>>,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct HistoryDelta {
    start: usize,
    edits: Vec<Edit>,
    preferences: Vec<(HistoryId, HistoryId)>,
    current: HistoryId,
    tip: HistoryId,
}

impl History {
    pub fn current(&self) -> HistoryId {
        self.current
    }
    pub fn tip(&self) -> HistoryId {
        self.tip
    }
    pub fn len(&self) -> usize {
        self.edits.len()
    }
    pub fn depth(&self, id: HistoryId) -> usize {
        self.edit(id).map_or(0, |edit| edit.depth)
    }
    pub fn edit(&self, id: HistoryId) -> Option<&Edit> {
        self.edits.get(id.checked_sub(1)?)
    }
    pub fn preferred(&self, id: HistoryId) -> Option<HistoryId> {
        if id == 0 {
            self.root_preferred
        } else {
            self.edit(id)?.preferred
        }
    }
    fn prefer(&mut self, parent: HistoryId, child: HistoryId) {
        let slot = if parent == 0 {
            &mut self.root_preferred
        } else {
            &mut self.edits[parent - 1].preferred
        };
        if *slot != Some(child) {
            *slot = Some(child);
            self.changed.insert(parent);
        }
    }
    pub fn alternatives(&self, parent: HistoryId) -> &[HistoryId] {
        self.forks.get(&parent).map_or(&[], Vec::as_slice)
    }

    pub fn rebuild_forks(&mut self) {
        self.forks.clear();
        for (index, edit) in self.edits.iter().enumerate() {
            let id = index + 1;
            let preferred = if edit.parent == 0 {
                self.root_preferred
            } else {
                self.edits[edit.parent - 1].preferred
            };
            if let Some(preferred) = preferred.filter(|&preferred| preferred != id) {
                self.forks
                    .entry(edit.parent)
                    .or_insert_with(|| vec![preferred])
                    .push(id);
            }
        }
        for children in self.forks.values_mut() {
            children.sort_unstable();
        }
    }

    pub fn checkpoint_copy(&self) -> Self {
        Self {
            edits: self.edits.clone(),
            root_preferred: self.root_preferred,
            current: self.current,
            tip: self.tip,
            ..Self::default()
        }
    }

    pub fn record(&mut self, action: Action) {
        let parent = self.current;
        let id = self.len() + 1;
        if let Some(previous) = self.preferred(parent) {
            self.forks
                .entry(parent)
                .or_insert_with(|| vec![previous])
                .push(id);
        }
        self.edits.push(Edit {
            parent,
            action: Arc::new(action),
            depth: self.depth(parent) + 1,
            preferred: None,
        });
        self.current = self.len();
        self.tip = self.current;
        self.prefer(parent, self.current);
    }

    // The two paths meet at their common ancestor. Never walk the rest of the tree.
    pub fn route(&self, target: HistoryId) -> Option<(Vec<HistoryId>, Vec<HistoryId>)> {
        self.route_from(self.current, target)
    }

    pub fn route_from(
        &self,
        mut a: HistoryId,
        mut b: HistoryId,
    ) -> Option<(Vec<HistoryId>, Vec<HistoryId>)> {
        if a > self.len() || b > self.len() {
            return None;
        }
        let mut undo = Vec::new();
        let mut redo = Vec::new();
        while a != b {
            let da = self.depth(a);
            let db = self.depth(b);
            if da >= db {
                undo.push(a);
                a = self.edits[a - 1].parent;
            }
            if db >= da {
                redo.push(b);
                b = self.edits[b - 1].parent;
            }
        }
        redo.reverse();
        Some((undo, redo))
    }

    pub fn arrive(&mut self, target: HistoryId, redo: &[HistoryId]) {
        let mut switched = false;
        for &id in redo {
            let parent = self.edits[id - 1].parent;
            switched |= self.preferred(parent) != Some(id);
            self.prefer(parent, id);
        }
        self.current = target;
        if switched {
            self.tip = self.branch_tip(target);
        }
    }

    pub fn branch_tip(&self, mut node: HistoryId) -> HistoryId {
        while let Some(next) = self.preferred(node) {
            node = next;
        }
        node
    }

    /// Update a timeline snapshot in proportion to the path that changed.
    pub fn update_path(&self, path: &mut Vec<HistoryId>, tip: HistoryId) {
        let mut next = tip;
        let mut suffix = Vec::new();
        loop {
            let depth = self.depth(next);
            if path.get(depth) == Some(&next) {
                path.truncate(depth + 1);
                break;
            }
            suffix.push(next);
            if let Some(edit) = self.edit(next) {
                next = edit.parent;
            } else {
                path.clear();
                break;
            }
        }
        path.extend(suffix.into_iter().rev());
    }

    pub fn capture(&mut self, start: usize) -> HistoryDelta {
        let preferences = self
            .changed
            .drain()
            .map(|parent| {
                let child = if parent == 0 {
                    self.root_preferred
                } else {
                    self.edits[parent - 1].preferred
                };
                (parent, child.expect("changed preference"))
            })
            .collect();
        HistoryDelta {
            start,
            edits: self.edits[start..].to_vec(),
            preferences,
            current: self.current,
            tip: self.tip,
        }
    }

    pub fn clear_changes(&mut self) {
        self.changed.clear();
    }

    pub fn apply(&mut self, delta: HistoryDelta) -> bool {
        if delta.start != self.len() {
            return false;
        }
        let end = delta.start + delta.edits.len();
        if delta.current > end || delta.tip > end {
            return false;
        }
        for edit in delta.edits {
            if edit.parent > self.len() || edit.depth != self.depth(edit.parent) + 1 {
                return false;
            }
            self.edits.push(edit);
        }
        for (parent, child) in delta.preferences {
            if self.edit(child).is_none_or(|edit| edit.parent != parent) {
                return false;
            }
            self.prefer(parent, child);
        }
        self.current = delta.current;
        self.tip = delta.tip;
        self.clear_changes();
        true
    }

    pub fn valid(&self) -> bool {
        let valid_edge = |parent, child| self.edit(child).is_some_and(|edit| edit.parent == parent);
        self.current <= self.len()
            && self.tip <= self.len()
            && self.root_preferred.is_none_or(|child| valid_edge(0, child))
            && self.edits.iter().enumerate().all(|(i, edit)| {
                edit.parent <= i
                    && edit.depth == self.depth(edit.parent) + 1
                    && edit.preferred.is_none_or(|child| valid_edge(i + 1, child))
                    && self.preferred(edit.parent).is_some()
            })
            && self.preferred(self.tip).is_none()
            && {
                let mut node = self.tip;
                let mut saw_current = node == self.current;
                while let Some(edit) = self.edit(node) {
                    if self.preferred(edit.parent) != Some(node) {
                        return false;
                    }
                    node = edit.parent;
                    saw_current |= node == self.current;
                }
                saw_current
            }
    }
}
