//! A local agent can inspect the open drawing and submit a revision-checked batch.
//! The transport never owns the document: all reads and edits run on the canvas thread.
mod socket;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{self, Read},
    path::Path,
    sync::Weak,
    time::Instant,
};

use raylib::{
    color::Color,
    math::{Rectangle, Vector2},
};
use serde::{Deserialize, Serialize};
use slotmap::{Key, KeyData};

use crate::geometry::{rvec2, Camera2D};
use crate::{
    board_metadata::BoardMetadata,
    document::{Location, Point, Renderable, Stroke, Text, TextColor, TextSize, Thing, ThingKey, Typeface},
    drawing::{BoardEdit, Drawing, LayerPlacement},
    navigation::Navigation,
    state::{BrushType, State},
};

pub(crate) const MAX_REQUEST: usize = 64 * 1024;
const MAX_REPLY: usize = 8 * 1024 * 1024;
const MAX_EDITS: usize = 128;

#[derive(Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Inspect {
        since: Option<u64>,
    },
    Query {
        since: Option<u64>,
        scope: Scope,
        #[serde(default)]
        offset: usize,
    },
    Locations { offset: usize },
    Undo { revision: u64 },
    Redo { revision: u64 },
    ReloadHtml {
        revision: u64,
        id: String,
    },
    Apply {
        revision: u64,
        edits: Vec<Edit>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "scope", content = "value", rename_all = "snake_case")]
pub(crate) enum Scope {
    Overview,
    Details,
    Selection,
    Region(String),
    Near(String),
    Ids(Vec<String>),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Edit {
    AddWebView {
        at: [f32; 2],
        url: String,
    },
    AddHtmlFile {
        at: [f32; 2],
        path: String,
    },
    AddLink { at: [f32; 2], url: String },
    AddFile { at: [f32; 2], path: String },
    AddImage { at: [f32; 2], path: String },
    AddText {
        at: [f32; 2],
        text: String,
        #[serde(default)]
        markdown: bool,
        #[serde(default)]
        size: Option<u32>,
        #[serde(default)]
        color: Option<[u8; 4]>,
        #[serde(default)]
        font: Option<String>,
    },
    AddStroke {
        points: Vec<[f32; 2]>,
        #[serde(default)]
        width: Option<f32>,
        #[serde(default)]
        color: Option<[u8; 4]>,
        #[serde(default)]
        smooth: bool,
    },
    AddShape {
        shape: ShapeKind,
        from: [f32; 2],
        to: [f32; 2],
        width: Option<f32>,
        color: Option<[u8; 4]>,
    },
    SetText {
        id: String,
        text: String,
        #[serde(default)]
        markdown: Option<bool>,
    },
    SetObjectColor { id: String, color: [u8; 4] },
    SetTextStyle {
        id: String,
        size: Option<u32>,
        color: Option<[u8; 4]>,
        font: Option<String>,
    },
    SetMetadata {
        metadata: Box<BoardMetadata>,
    },
    SetBackground { color: [u8; 4] },
    AddLocation { at: [f32; 2], zoom: f32, name: Option<String> },
    RenameLocation { index: usize, name: String },
    SetLocationFavourite { index: usize, favourite: bool },
    SetView { at: [f32; 2], zoom: Option<f32> },
    GoToLocation { index: usize },
    FocusObjects { ids: Option<Vec<String>> },
    Move {
        id: String,
        by: [f32; 2],
    },
    Delete {
        id: String,
    },
    Group { ids: Vec<String> },
    Ungroup { ids: Vec<String> },
    Reorder { ids: Vec<String>, placement: Placement, relative_to: Option<String> },
    Duplicate { ids: Vec<String>, by: Option<[f32; 2]> },
    Resize { ids: Vec<String>, anchor: [f32; 2], scale: f32 },
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Placement {
    Front,
    Back,
    Above,
    Below,
}

enum ViewChange {
    Center(Vector2, f32),
    Focus { keys: Vec<ThingKey>, include_created: bool },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ShapeKind {
    Line,
    Arrow,
    Box,
    Oval,
}

impl From<ShapeKind> for BrushType {
    fn from(value: ShapeKind) -> Self {
        match value {
            ShapeKind::Line => Self::Line,
            ShapeKind::Arrow => Self::Arrow,
            ShapeKind::Box => Self::Box,
            ShapeKind::Oval => Self::Oval,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub(crate) enum Reply {
    Board {
        protocol: u32,
        revision: u64,
        document: u64,
        selection: Vec<String>,
        objects: Vec<Object>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<Box<Context>>,
    },
    Unchanged {
        revision: u64,
    },
    Locations {
        revision: u64,
        active_index: Option<usize>,
        locations: Vec<SavedLocation>,
        next_offset: Option<usize>,
    },
    ReloadRequested {
        revision: u64,
        id: String,
    },
    Applied {
        revision: u64,
        created: Vec<String>,
    },
    ViewChanged { revision: u64 },
    Error {
        revision: Option<u64>,
        code: ErrorCode,
        message: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SavedLocation {
    index: usize,
    #[serde(flatten)]
    location: Location,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ErrorCode {
    Busy,
    Conflict,
    Invalid,
    TooLarge,
}

impl Reply {
    fn error(revision: Option<u64>, code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Error {
            revision,
            code,
            message: message.into(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Object {
    pub id: String,
    pub kind: ObjectKind,
    pub z: i64,
    pub bounds: Option<Rectangle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub markdown: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Details>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Context {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_root: Option<String>,
    metadata: BoardMetadata,
    coordinates: String,
    viewport: Viewport,
    background_rgba: [u8; 4],
    bounds: Option<Rectangle>,
    counts: BTreeMap<ObjectKind, usize>,
    matched: usize,
    next_offset: Option<usize>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Viewport {
    center: [f32; 2],
    zoom: f32,
    rotation_degrees: f32,
    bounds: Rectangle,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Details {
    Text {
        at: Option<[f32; 2]>,
        size: u32,
        scale: f32,
        font: String,
        rgba: [u8; 4],
    },
    Stroke {
        points: Vec<[f32; 2]>,
        point_count: usize,
        width: f32,
        straight: bool,
        rgba: [u8; 4],
    },
    Image {
        embedded_bytes: usize,
    },
    Card {
        target_kind: String,
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ObjectKind {
    Text,
    Stroke,
    Image,
    Card,
}

#[derive(Default)]
struct Board {
    revision: u64,
    document: u64,
    observed: Option<Observation>,
    pending_web_views: Vec<ThingKey>,
    last_edited: Vec<ThingKey>,
}

#[derive(PartialEq)]
struct Observation {
    drawing_revision: u64,
    background: Color,
    locations: usize,
    path: Option<std::path::PathBuf>,
    selection: Vec<ThingKey>,
}

impl Board {
    fn observe(&mut self, state: &State) {
        let drawing_revision = state.drawing.revision();
        let background = state.drawing.background_color.0;
        let locations = state.drawing.locations.len();
        if let Some(before) = &self.observed {
            if before.drawing_revision == drawing_revision
                && before.background == background
                && before.locations == locations
                && before.path == state.output_path
                && before.selection == state.selected_things
            {
                return;
            }
            self.revision += 1;
        }
        self.observed = Some(Observation {
            drawing_revision,
            background,
            locations,
            path: state.output_path.clone(),
            selection: state.selected_things.clone(),
        });
    }

    fn replaced(&mut self) {
        self.revision += 1;
        self.document += 1;
        self.observed = None;
        self.pending_web_views.clear();
        self.last_edited.clear();
    }

    fn id(&self, key: ThingKey) -> String {
        format!("{:x}:{:016x}", self.document, key.data().as_ffi())
    }

    fn key(&self, state: &State, id: &str) -> Result<ThingKey, String> {
        let parse = || {
            let (document, key) = id.split_once(':')?;
            if u64::from_str_radix(document, 16).ok()? != self.document {
                return None;
            }
            let key = ThingKey::from(KeyData::from_ffi(u64::from_str_radix(key, 16).ok()?));
            state.drawing.thing(key)?;
            Some(key)
        };
        parse().ok_or_else(|| format!("object {id:?} is not on this board"))
    }

    fn inspect(&self, state: &State, measure: &impl Fn(&Text) -> Vector2) -> Reply {
        let mut groups = HashMap::new();
        for group in state.drawing.groups() {
            if let Some(&first) = group.first() {
                for &key in group {
                    groups.insert(key, first);
                }
            }
        }
        let objects = state
            .drawing
            .things()
            .map(|(key, thing)| {
                let (kind, text) = match &thing.kind {
                    Renderable::Text(text) => (ObjectKind::Text, Some(text.content.clone())),
                    Renderable::Stroke(_) => (ObjectKind::Stroke, None),
                    Renderable::Image(_) => (ObjectKind::Image, None),
                    Renderable::Card(card) => (ObjectKind::Card, Some(card.target.title().into())),
                };
                Object {
                    id: self.id(key),
                    kind,
                    bounds: thing.bounding_box(measure).map(|bounds| bounds.rect()),
                    text,
                    markdown: matches!(&thing.kind, Renderable::Text(text) if text.markdown),
                    z: state.drawing.stacking_rank(key),
                    group: groups.get(&key).map(|&group| self.id(group)),
                    details: None,
                }
            })
            .collect();
        Reply::Board {
            protocol: 1,
            revision: self.revision,
            document: self.document,
            selection: state
                .selected_things
                .iter()
                .map(|&key| self.id(key))
                .collect(),
            objects,
            context: None,
        }
    }

    fn query(
        &self,
        state: &State,
        scope: Scope,
        offset: usize,
        measure: &impl Fn(&Text) -> Vector2,
        media: &crate::media::Media,
    ) -> Result<Reply, String> {
        let region = if let Scope::Near(id) = &scope {
            let key = self.key(state, id)?;
            let r = state.drawing.thing(key).and_then(|thing| thing.bounding_box(measure))
                .ok_or("object has no bounds")?.rect();
            // Keep the neighborhood attached to the object, not to today's camera zoom.
            let margin = r.width.max(r.height).max(320.) * 0.5;
            Some(Rectangle::new(r.x - margin, r.y - margin,
                r.width + margin * 2., r.height + margin * 2.))
        } else if let Scope::Region(name) = &scope {
            Some(
                state
                    .drawing
                    .metadata
                    .regions
                    .iter()
                    .find(|r| &r.name == name)
                    .ok_or_else(|| format!("no region named {name:?}"))?
                    .bounds,
            )
        } else {
            None
        };
        let ids = if let Scope::Ids(ids) = &scope {
            Some(
                ids.iter()
                    .map(|id| self.key(state, id))
                    .collect::<Result<HashSet<_>, _>>()?,
            )
        } else {
            None
        };
        let detailed = !matches!(scope, Scope::Overview);
        let groups: HashMap<_, _> = state
            .drawing
            .groups()
            .flat_map(|group| group.iter().map(|&key| (key, group[0])))
            .collect();
        let selection: HashSet<_> = state.selected_things.iter().copied().collect();
        let mut counts = BTreeMap::new();
        let mut board_bounds = None::<crate::document::BoundingBox2D>;
        let mut matched = Vec::new();
        for (key, thing) in state.drawing.things() {
            let kind = object_kind(&thing.kind);
            *counts.entry(kind).or_default() += 1;
            let bounds = thing.bounding_box(measure);
            if let Some(bounds) = bounds {
                board_bounds = Some(board_bounds.map_or(bounds, |all| all.union(bounds)));
            }
            let rect = bounds.map(|bounds| bounds.rect());
            if (matches!(scope, Scope::Selection) && !selection.contains(&key))
                || ids.as_ref().is_some_and(|ids| !ids.contains(&key))
                || region.is_some_and(|region| !rect.is_some_and(|rect| intersects(rect, region)))
            {
                continue;
            }
            matched.push((key, thing, kind, rect));
        }
        if !detailed {
            matched.sort_by_key(|(key, _, kind, _)| {
                (
                    !selection.contains(key),
                    !matches!(kind, ObjectKind::Text | ObjectKind::Card),
                )
            });
        }
        let limit = if detailed { 24 } else { 40 };
        let object_count = matched.len();
        let objects = matched
            .into_iter()
            .skip(offset)
            .take(limit)
            .map(|(key, thing, kind, bounds)| {
                let text = match &thing.kind {
                    Renderable::Text(text) => Some(text.content.as_str()),
                    Renderable::Card(card) => Some(card.target.title()),
                    _ => None,
                };
                Object {
                    id: self.id(key),
                    kind,
                    bounds,
                    text: text.map(|text| excerpt(text, if detailed { 8192 } else { 160 })),
                    markdown: matches!(&thing.kind, Renderable::Text(text) if text.markdown),
                    z: state.drawing.stacking_rank(key),
                    group: groups.get(&key).map(|&group| self.id(group)),
                    details: detailed.then(|| object_details(&thing.kind, key, media)),
                }
            })
            .collect();
        Ok(Reply::Board {
            protocol: 2,
            revision: self.revision,
            document: self.document,
            selection: state
                .selected_things
                .iter()
                .map(|&key| self.id(key))
                .collect(),
            objects,
            context: Some(Box::new(Context {
                name: state
                    .output_path
                    .as_deref()
                    .and_then(Path::file_stem)
                    .and_then(|name| name.to_str())
                    .unwrap_or("Untitled")
                    .into(),
                project_root: state
                    .project_root
                    .as_deref()
                    .and_then(Path::to_str)
                    .map(str::to_owned),
                metadata: state.drawing.metadata.clone(),
                coordinates: "world units; +x right, +y down".into(),
                viewport: viewport(state.camera),
                background_rgba: rgba(state.drawing.background_color.0),
                bounds: board_bounds.map(|bounds| bounds.rect()),
                counts,
                matched: object_count,
                next_offset: (offset.saturating_add(limit) < object_count).then(|| offset + limit),
            })),
        })
    }

    #[cfg(test)]
    fn respond(&mut self, state: &mut State, request: Request, busy: bool,
        measure: &impl Fn(&Text) -> Vector2) -> Reply {
        self.respond_with_media(state, request, busy, measure, &mut crate::media::Media::default())
    }

    fn respond_with_media(
        &mut self,
        state: &mut State,
        request: Request,
        busy: bool,
        measure: &impl Fn(&Text) -> Vector2,
        media: &mut crate::media::Media,
    ) -> Reply {
        self.observe(state);
        if busy {
            return Reply::error(Some(self.revision), ErrorCode::Busy, "board has an active gesture, text draft, recording or replay; retry after it finishes");
        }
        match request {
            Request::Inspect { since: Some(seen) }
            | Request::Query {
                since: Some(seen), ..
            } if seen == self.revision => Reply::Unchanged {
                revision: self.revision,
            },
            Request::Inspect { .. } => self.inspect(state, measure),
            Request::Query { scope, offset, .. } => self
                .query(state, scope, offset, measure, media)
                .unwrap_or_else(|err| Reply::error(Some(self.revision), ErrorCode::Invalid, err)),
            Request::Locations { offset } => {
                let limit = 64;
                Reply::Locations {
                    revision: self.revision,
                    active_index: state.current_location(),
                    locations: state.drawing.locations.iter().cloned().enumerate().skip(offset).take(limit)
                        .map(|(index, location)| SavedLocation { index, location }).collect(),
                    next_offset: (offset.saturating_add(limit) < state.drawing.locations.len())
                        .then(|| offset + limit),
                }
            }
            Request::Apply { revision, .. } | Request::ReloadHtml { revision, .. }
            | Request::Undo { revision } | Request::Redo { revision }
                if revision != self.revision => Reply::error(
                Some(self.revision),
                ErrorCode::Conflict,
                format!(
                    "expected revision {revision}, but the board is at {}; inspect again",
                    self.revision
                ),
            ),
            Request::Undo { .. } | Request::Redo { .. } => {
                let before = state.drawing.revision();
                if matches!(request, Request::Undo { .. }) {
                    state.drawing.undo();
                } else {
                    state.drawing.redo();
                }
                if before == state.drawing.revision() {
                    Reply::Unchanged { revision: self.revision }
                } else {
                    self.after_edit(state);
                    Reply::Applied { revision: self.revision, created: Vec::new() }
                }
            }
            Request::ReloadHtml { revision, id } => {
                match self.key(state, &id).and_then(|key| {
                    media.reload_html_card(state, key).map_err(str::to_owned)
                }) {
                    Ok(()) => Reply::ReloadRequested { revision, id },
                    Err(message) => Reply::error(Some(revision), ErrorCode::Invalid, message),
                }
            }
            Request::Apply { edits, .. } => self.apply(state, edits, measure, None).0,
        }
    }

    fn apply(
        &mut self,
        state: &mut State,
        edits: Vec<Edit>,
        measure: &impl Fn(&Text) -> Vector2,
        focus_area: Option<Rectangle>,
    ) -> (Reply, &[ThingKey]) {
        let (edits, view) = match self.prepare(state, edits) {
            Ok(edits) => edits,
            Err(message) => return (Reply::error(Some(self.revision), ErrorCode::Invalid, message), &[]),
        };
        let view_only = edits.is_empty();
        let result = state.drawing.commit_batch(edits);
        // Validate before commit, but measure the final geometry, including newly assigned IDs.
        match view {
            Some(ViewChange::Center(target, zoom)) => {
                state.camera.target = target;
                state.camera.zoom = zoom;
            }
            Some(ViewChange::Focus { mut keys, include_created }) => {
                if include_created {
                    keys.extend_from_slice(&result.created);
                }
                let bounds = keys.into_iter().filter_map(|key| {
                    state.drawing.thing(key)?.bounding_box(measure).map(|bounds| bounds.rect())
                });
                focus_bounds(&mut state.camera, bounds, focus_area);
            }
            None => {}
        }
        if view_only {
            return (Reply::ViewChanged { revision: self.revision }, &[]);
        }
        let touched = !result.touched.is_empty();
        if touched {
            self.last_edited = result.touched;
        }
        // Explicit web creation can open a view; copying a card must not.
        self.pending_web_views.extend(result.open_web);
        self.after_edit(state);
        let reply = Reply::Applied {
            revision: self.revision,
            created: result.created.into_iter().map(|key| self.id(key)).collect(),
        };
        // A settings-only turn must not inherit the previous focus_objects target.
        (reply, if touched { &self.last_edited } else { &[] })
    }

    fn after_edit(&mut self, state: &mut State) {
        // Preserve the user's focus and tool without leaving stale keys or
        // partially selected groups after topology changes.
        let mut selection = std::mem::take(&mut state.selected_things);
        selection.retain(|&key| state.drawing.thing(key).is_some());
        state.selected_things = state.drawing.expand_selection(selection);
        self.observe(state);
    }

    fn prepare(&self, state: &State, edits: Vec<Edit>) -> Result<(Vec<BoardEdit>, Option<ViewChange>), String> {
        if edits.is_empty() || edits.len() > MAX_EDITS {
            return Err(format!("send between 1 and {MAX_EDITS} edits"));
        }
        let mut groups = state.drawing.group_plan();
        let mut resize_bounds = edits.iter().any(|edit| matches!(edit, Edit::Resize { .. }))
            .then(HashMap::new);
        if edits.iter().filter(|e| matches!(e, Edit::AddWebView { .. })).count() > 8 {
            return Err("send at most 8 web views per batch".into());
        }
        if edits.iter().filter(|e| matches!(e, Edit::AddImage { .. })).count() > 1 {
            return Err("send at most one image per batch".into());
        }
        let mut view = None;
        let mut prepared = Vec::with_capacity(edits.len());
        for (index, edit) in edits.into_iter().enumerate() {
            if view.is_some() {
                return Err("send at most one camera action, last in the batch".into());
            }
            let key = |id: &str| {
                let key = self.key(state, id)?;
                if groups.was_deleted(key) {
                    Err(format!("object {id:?} was deleted earlier in this batch"))
                } else {
                    Ok(key)
                }
            };
            let text_key = |id: &str| {
                let key = key(id)?;
                if matches!(
                    state.drawing.thing(key).map(|thing| &thing.kind),
                    Some(Renderable::Text(_))
                ) {
                    Ok(key)
                } else {
                    Err(format!("object {id:?} is not text"))
                }
            };
            let keys = |ids: Vec<String>, min| {
                if ids.len() > MAX_EDITS {
                    return Err(format!("send at most {MAX_EDITS} object IDs"));
                }
                let mut keys = ids.iter().map(|id| key(id)).collect::<Result<Vec<_>, _>>()?;
                keys.sort_unstable();
                keys.dedup();
                if keys.len() < min {
                    return Err(format!("send at least {min} distinct object IDs"));
                }
                Ok(keys)
            };
            let item = match edit {
                Edit::AddWebView { at, url } => add_web_card(state, at, url, true),
                Edit::AddLink { at, url } => add_web_card(state, at, url, false),
                Edit::AddHtmlFile { at, path } => add_file_card(state, at, path, true),
                Edit::AddFile { at, path } => add_file_card(state, at, path, false),
                Edit::AddImage { at, path } => add_image(state, at, &path),
                Edit::AddText {
                    at,
                    text,
                    size,
                    color,
                    font,
                    markdown,
                } => add_text(at, text, size, color, font.as_deref(), markdown),
                Edit::AddStroke {
                    points,
                    width,
                    color,
                    smooth,
                } => add_stroke(points, width, color, smooth),
                Edit::AddShape { shape, from, to, width, color } => (|| {
                    let from = check_vector(from)?;
                    let to = check_vector(to)?;
                    let mut stroke = Stroke {
                        points: Vec::new(),
                        color: ink(color),
                        brush_size: check_stroke_width(width)?,
                        straight: true,
                    };
                    crate::canvas::shape(&mut stroke, shape.into(), from, to, state.units_per_pixel());
                    Ok(BoardEdit::Add(Thing { kind: Renderable::Stroke(stroke) }))
                })(),
                Edit::SetText { id, text, markdown } => text_key(&id).and_then(|key| {
                    check_text(&text)?;
                    Ok(BoardEdit::SetText(key, text, markdown))
                }),
                Edit::SetObjectColor { id, color } => key(&id).and_then(|key| {
                    if state.drawing.thing(key).is_some_and(|thing| thing.editable_color().is_some()) {
                        Ok(BoardEdit::SetColor(key, ink(Some(color))))
                    } else {
                        Err("object colour can only be changed on text or strokes (including shapes)".into())
                    }
                }),
                Edit::SetTextStyle { id, size, color, font } => text_key(&id).and_then(|key| {
                    if size.is_none() && color.is_none() && font.is_none() {
                        return Err("set_text_style requires size, color, or font".into());
                    }
                    Ok(BoardEdit::SetTextStyle {
                        key,
                        size: size.map(check_text_size).transpose()?,
                        color: color.map(|rgba| TextColor(ink(Some(rgba)))),
                        font: font.as_deref().map(check_font).transpose()?,
                    })
                }),
                Edit::SetMetadata { metadata } => metadata
                    .validate()
                    .map(|()| BoardEdit::SetMetadata(metadata)),
                Edit::SetBackground { color } => Ok(BoardEdit::SetBackground(ink(Some(color)))),
                Edit::AddLocation { at, zoom, name } => check_vector(at).and_then(|at| {
                    let mut location = Location::new(at, clamp_zoom(zoom)?);
                    location.name = Drawing::location_name(name.as_deref().unwrap_or_default());
                    Ok(BoardEdit::AddLocation(location))
                }),
                Edit::RenameLocation { index, name } => {
                    if index >= state.drawing.locations.len() {
                        Err("location index not found; inspect with board locations".into())
                    } else {
                        Ok(BoardEdit::RenameLocation(index, Drawing::location_name(&name)))
                    }
                },
                Edit::SetView { at, zoom } => {
                    let zoom = zoom.map(clamp_zoom).transpose()?.unwrap_or(state.camera.zoom);
                    view = Some(ViewChange::Center(check_vector(at)?, zoom));
                    continue;
                }
                Edit::SetLocationFavourite { index, favourite } => {
                    if index >= state.drawing.locations.len() {
                        Err("location index not found; inspect with board locations".into())
                    } else {
                        Ok(BoardEdit::SetLocationFavourite(index, favourite))
                    }
                }
                Edit::GoToLocation { index } => {
                    let location = state.drawing.locations.iter().chain(prepared.iter().filter_map(|item| {
                        if let BoardEdit::AddLocation(location) = item { Some(location) } else { None }
                    })).nth(index).ok_or("location index not found")?;
                    view = Some(ViewChange::Center(check_vector([location.x, location.y])?, clamp_zoom(location.zoom)?));
                    continue;
                }
                Edit::FocusObjects { ids } => {
                    view = Some(match ids {
                        Some(ids) => ViewChange::Focus { keys: keys(ids, 1)?, include_created: false },
                        None => self.focus_edits(state, &prepared, |key| groups.was_deleted(key))?,
                    });
                    continue;
                }
                Edit::Move { id, by } => key(&id).and_then(|key| {
                    Ok(BoardEdit::Move(
                        groups.expand(vec![key]),
                        check_vector(by)?,
                    ))
                }),
                Edit::Delete { id } => key(&id).map(|key| BoardEdit::Delete(groups.expand(vec![key]))),
                Edit::Group { ids } => keys(ids, 2)
                    .map(|keys| BoardEdit::ChangeGroups(groups.change(&keys, true))),
                Edit::Ungroup { ids } => keys(ids, 1)
                    .map(|keys| BoardEdit::ChangeGroups(groups.change(&keys, false))),
                Edit::Reorder { ids, placement, relative_to } => (|| {
                    let targets = groups.expand(keys(ids, 1)?);
                    let placement = match (placement, relative_to) {
                        (Placement::Front, None) => LayerPlacement::Front,
                        (Placement::Back, None) => LayerPlacement::Back,
                        (Placement::Above | Placement::Below, Some(id)) => {
                            let reference = key(&id)?;
                            if targets.contains(&reference) {
                                return Err("relative_to must be outside the moved objects and their groups".into());
                            }
                            if matches!(placement, Placement::Above) {
                                LayerPlacement::Above(reference)
                            } else {
                                LayerPlacement::Below(reference)
                            }
                        }
                        _ => return Err("supply relative_to exactly when placement is above or below".into()),
                    };
                    Ok(BoardEdit::Restack(targets, placement))
                })(),
                Edit::Duplicate { ids, by } => keys(ids, 1).and_then(|keys| {
                    let by = by.map(check_vector).transpose()?
                        .unwrap_or_else(|| rvec2(24., 24.) * state.units_per_pixel());
                    Ok(BoardEdit::Duplicate(groups.expand(keys), by))
                }),
                Edit::Resize { ids, anchor, scale } => keys(ids, 1).and_then(|keys| {
                    if !(0.05..=100.).contains(&scale) {
                        return Err("resize scale must be between 0.05 and 100".into());
                    }
                    Ok(BoardEdit::Resize(groups.expand(keys), check_vector(anchor)?, scale))
                }),
            }
            .map_err(|error| format!("edit {}: {error}", index + 1))?;
            if let BoardEdit::Delete(keys) = &item {
                groups.delete(keys);
            }
            if let Some(bounds) = &mut resize_bounds {
                project_resize_bounds(state, bounds, &item)
                    .map_err(|error| format!("edit {}: {error}", index + 1))?;
            }
            prepared.push(item);
        }
        Ok((prepared, view))
    }

    fn focus_edits(&self, state: &State, edits: &[BoardEdit], deleted: impl Fn(ThingKey) -> bool) -> Result<ViewChange, String> {
        let mut keys = Vec::new();
        let mut include_created = false;
        for edit in edits {
            match edit {
                BoardEdit::Add(_) | BoardEdit::AddWebPreview(_) | BoardEdit::Duplicate(..) => include_created = true,
                BoardEdit::SetText(key, ..) | BoardEdit::SetColor(key, _) | BoardEdit::SetTextStyle { key, .. } => keys.push(*key),
                BoardEdit::Move(ids, _) | BoardEdit::Resize(ids, ..) | BoardEdit::Delete(ids)
                | BoardEdit::Restack(ids, _) => keys.extend_from_slice(ids),
                BoardEdit::ChangeGroups(change) => keys.extend(change.members()),
                BoardEdit::SetMetadata(_) | BoardEdit::SetBackground(_) | BoardEdit::AddLocation(_)
                | BoardEdit::RenameLocation(..) | BoardEdit::SetLocationFavourite(..) => {}
            }
        }
        if keys.is_empty() && !include_created {
            keys.clone_from(&self.last_edited);
        }
        keys.sort_unstable();
        keys.dedup();
        keys.retain(|&key| !deleted(key) && state.drawing.thing(key).is_some());
        if keys.is_empty() && !include_created {
            return Err("no objects to focus; supply object IDs or make a drawing edit first".into());
        }
        Ok(ViewChange::Focus { keys, include_created })
    }
}

// Validate the geometry of sequential transforms before changing the drawing.
// Text is represented by its origin: its integer font size is handled separately
// by Drawing, not used to transform its position.
fn project_resize_bounds(
    state: &State,
    projected: &mut HashMap<ThingKey, Option<crate::document::BoundingBox2D>>,
    edit: &BoardEdit,
) -> Result<(), String> {
    let keys = match edit {
        BoardEdit::Move(keys, _) | BoardEdit::Resize(keys, ..) => keys,
        _ => return Ok(()),
    };
    let point = |p: Vector2| match edit {
        BoardEdit::Move(_, delta) => p + *delta,
        BoardEdit::Resize(_, anchor, scale) if *scale != 1. => *anchor + (p - *anchor) * *scale,
        _ => p,
    };
    for key in keys {
        let bounds = projected.entry(*key).or_insert_with(|| {
            state.drawing.thing(*key)?.bounding_box(&|_| Vector2::zero())
        });
        if let Some(bounds) = bounds {
            let min = point(bounds.min);
            let max = point(bounds.max);
            if matches!(edit, BoardEdit::Resize(..)) {
                check_vector([min.x, min.y])?;
                check_vector([max.x, max.y])?;
            }
            bounds.min = min;
            bounds.max = max;
        }
    }
    Ok(())
}

fn object_kind(renderable: &Renderable) -> ObjectKind {
    match renderable {
        Renderable::Text(_) => ObjectKind::Text,
        Renderable::Stroke(_) => ObjectKind::Stroke,
        Renderable::Image(_) => ObjectKind::Image,
        Renderable::Card(_) => ObjectKind::Card,
    }
}

fn rgba(color: Color) -> [u8; 4] {
    [color.r, color.g, color.b, color.a]
}

fn excerpt(text: &str, limit: usize) -> String {
    match text.char_indices().nth(limit) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.into(),
    }
}

fn object_details(renderable: &Renderable, key: ThingKey, media: &crate::media::Media) -> Details {
    match renderable {
        Renderable::Text(text) => Details::Text {
            at: text.position.map(|p| [p.x, p.y]),
            size: text.size.0,
            scale: text.scale,
            font: text.font.label().into(),
            rgba: rgba(text.color.0),
        },
        Renderable::Stroke(stroke) => {
            let count = stroke.points.len();
            let sample = count.min(512);
            let points = (0..sample)
                .map(|i| {
                    let p = &stroke.points[i * (count - 1) / (sample - 1).max(1)];
                    [p.x, p.y]
                })
                .collect();
            Details::Stroke {
                points,
                point_count: count,
                width: stroke.brush_size,
                straight: stroke.straight,
                rgba: rgba(stroke.color),
            }
        }
        Renderable::Image(image) => Details::Image {
            embedded_bytes: image.png_data.len(),
        },
        Renderable::Card(card) => Details::Card {
            preview: (card.target.html_path().is_some() || matches!(card.target, crate::card::CardTarget::Web(_)))
                .then(|| media.preview_status(key).into()),
            target_kind: match card.target {
                crate::card::CardTarget::Web(_) => "url",
                crate::card::CardTarget::File(_) => "file",
            }
            .into(),
            target: card.target.plain_text().map(|s| excerpt(s, 8192)),
        },
    }
}

fn intersects(a: Rectangle, b: Rectangle) -> bool {
    a.x <= b.x + b.width && b.x <= a.x + a.width && a.y <= b.y + b.height && b.y <= a.y + a.height
}

fn viewport(camera: Camera2D) -> Viewport {
    // The editor centers camera.offset in the window. Transform its four
    // corners so the reported bounds also enclose a rotated view.
    let (sin, cos) = camera.rotation.to_radians().sin_cos();
    let half_width = camera.offset.x / camera.zoom.max(f32::EPSILON);
    let half_height = camera.offset.y / camera.zoom.max(f32::EPSILON);
    let x = cos.abs() * half_width + sin.abs() * half_height;
    let y = sin.abs() * half_width + cos.abs() * half_height;
    Viewport {
        center: [camera.target.x, camera.target.y],
        zoom: camera.zoom,
        rotation_degrees: camera.rotation,
        bounds: Rectangle::new(camera.target.x - x, camera.target.y - y, 2. * x, 2. * y),
    }
}

fn check_vector([x, y]: [f32; 2]) -> Result<Vector2, String> {
    if x.abs() <= 1.0e7 && y.abs() <= 1.0e7 {
        Ok(rvec2(x, y))
    } else {
        Err("coordinates must be finite and within ±10,000,000 world units".into())
    }
}

fn clamp_zoom(zoom: f32) -> Result<f32, String> {
    if zoom.is_finite() {
        Ok(zoom.clamp(1. / 4096., 4096.))
    } else {
        Err("zoom must be finite".into())
    }
}

fn check_text(text: &str) -> Result<(), String> {
    if !text.trim().is_empty() && text.len() <= 8192 && !text.contains('\0') {
        Ok(())
    } else {
        Err("text must be nonempty, at most 8192 bytes and contain no NUL characters".into())
    }
}

fn ink(color: Option<[u8; 4]>) -> Color {
    color
        .map(|[r, g, b, a]| Color::new(r, g, b, a))
        .unwrap_or(Color::BLACK)
}

fn add_web_card(state: &State, at: [f32; 2], url: String, preview: bool) -> Result<BoardEdit, String> {
    use crate::card::CardTarget;
    check_text(&url)?;
    let parsed = CardTarget::web_url(&url)
        .ok_or("web views require an absolute HTTP(S) URL")?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("web view URLs must not contain credentials".into());
    }
    let at = check_vector(at)?;
    let target = CardTarget::Web(url);
    if preview {
        let card = crate::canvas::preview_at(state, at, target);
        Ok(BoardEdit::AddWebPreview(Thing { kind: Renderable::Card(card) }))
    } else {
        let card = crate::canvas::card_at(state, at, target);
        Ok(BoardEdit::Add(Thing { kind: Renderable::Card(card) }))
    }
}

fn local_file(path: &str) -> Result<&Path, String> {
    check_text(path)?;
    let path = Path::new(path);
    if !path.is_absolute() || !path.is_file() {
        return Err("provide an absolute path to an existing file".into());
    }
    Ok(path)
}

fn add_file_card(state: &State, at: [f32; 2], path: String, html_required: bool) -> Result<BoardEdit, String> {
    use crate::card::{CardTarget, resolve_html};
    let at = check_vector(at)?;
    let target = CardTarget::File(local_file(&path)?.to_path_buf());
    if html_required || target.html_path().is_some() {
        resolve_html(Path::new(&path))?;
    }
    Ok(BoardEdit::Add(Thing { kind: Renderable::Card(crate::canvas::card_at(state, at, target)) }))
}

fn add_image(state: &State, at: [f32; 2], path: &str) -> Result<BoardEdit, String> {
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    let at = check_vector(at)?;
    let path = local_file(path)?;
    // Decoding runs on the canvas thread. Bound input and output separately.
    let decode = || -> image::ImageResult<_> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "image exceeds 16 MiB").into());
        }
        let mut reader = image::ImageReader::new(io::Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        crate::clipboard::embedded_image(reader.decode()?)
    };
    let crate::canvas::Paste::Image { width, height, png_data } = decode().map_err(|error| format!("cannot import image: {error}"))?
    else { unreachable!("image embedding always creates an image") };
    let image = crate::canvas::image_at(state, at, width, height, png_data);
    Ok(BoardEdit::Add(Thing { kind: Renderable::Image(image) }))
}

fn check_text_size(size: u32) -> Result<TextSize, String> {
    if (10..=512).contains(&size) {
        Ok(TextSize(size))
    } else {
        Err("font size must be between 10 and 512".into())
    }
}

fn check_font(font: &str) -> Result<Typeface, String> {
    Typeface::ALL.into_iter()
        .find(|face| face.label().eq_ignore_ascii_case(font))
        .ok_or_else(|| format!("unknown font {font:?}; use Pixel, Plex Sans, Plex Serif, or Plex Mono"))
}

fn add_text(
    at: [f32; 2],
    text: String,
    size: Option<u32>,
    color: Option<[u8; 4]>,
    font: Option<&str>,
    markdown: bool,
) -> Result<BoardEdit, String> {
    check_text(&text)?;
    Ok(BoardEdit::Add(Thing {
        kind: Renderable::Text(Text {
            content: text,
            markdown,
            position: Some(check_vector(at)?),
            size: check_text_size(size.unwrap_or(24))?,
            color: TextColor(ink(color)),
            font: font.map(check_font).transpose()?.unwrap_or_default(),
            scale: 1.,
        }),
    }))
}

fn check_stroke_width(width: Option<f32>) -> Result<f32, String> {
    let width = width.unwrap_or(3.);
    if (0.1..=1024.).contains(&width) {
        Ok(width)
    } else {
        Err("stroke width must be between 0.1 and 1024 world units".into())
    }
}

fn add_stroke(
    points: Vec<[f32; 2]>,
    width: Option<f32>,
    color: Option<[u8; 4]>,
    smooth: bool,
) -> Result<BoardEdit, String> {
    let width = check_stroke_width(width)?;
    if !(2..=1024).contains(&points.len()) {
        return Err("stroke must have between 2 and 1024 points".into());
    }
    let points = points
        .into_iter()
        .map(|point| check_vector(point).map(|p| Point { x: p.x, y: p.y }))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(BoardEdit::Add(Thing {
        kind: Renderable::Stroke(Stroke {
            points,
            color: ink(color),
            brush_size: width,
            straight: !smooth,
        }),
    }))
}

#[derive(Default, Deserialize, Serialize)]
pub(crate) struct BoardIdentity {
    revision: u64,
    document: u64,
}

enum Transport {
    Socket(socket::Inbox),
    #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
    #[allow(dead_code)] // Constructed by the editor dylib.
    Host(crate::reload_abi::Host),
}

pub(crate) struct LiveBoard {
    transport: Transport,
    board: Board,
}

impl LiveBoard {
    pub fn start() -> io::Result<Self> {
        Ok(Self {
            transport: Transport::Socket(socket::Inbox::bind()?),
            board: Board::default(),
        })
    }

    pub fn restart_in(directory: &Path, identity: BoardIdentity) -> io::Result<Self> {
        Ok(Self::with_transport(Transport::Socket(socket::Inbox::bind_in(directory)?), identity))
    }

    #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
    #[allow(dead_code)] // Used by the editor dylib, not the resident binary.
    pub fn connect_host(host: crate::reload_abi::Host, identity: BoardIdentity) -> Self {
        Self::with_transport(Transport::Host(host), identity)
    }

    fn with_transport(transport: Transport, identity: BoardIdentity) -> Self {
        Self { transport, board: Board {
            revision: identity.revision,
            document: identity.document,
            ..Board::default()
        } }
    }

    pub fn next_identity(&mut self, state: &State) -> BoardIdentity {
        self.board.observe(state);
        BoardIdentity {
            revision: self.board.revision + 1,
            document: self.board.document,
        }
    }

    pub fn endpoint(&self) -> &Path {
        match &self.transport {
            Transport::Socket(socket) => socket.path(),
            #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
            Transport::Host(_) => unreachable!("the reload host owns the endpoint"),
        }
    }
}

fn focus_bounds(camera: &mut Camera2D, bounds: impl Iterator<Item = Rectangle>, area: Option<Rectangle>) {
    let screen = camera.offset * 2.;
    let area = area.unwrap_or(Rectangle::new(0., 0., screen.x, screen.y));
    let mut navigation = Navigation::from_camera(camera);
    navigation.fit(bounds, rvec2(area.width, area.height));
    navigation.pan(camera.offset - rvec2(area.x + area.width / 2., area.y + area.height / 2.));
    navigation.project(camera);
}

pub(crate) enum EditTarget {
    Objects(Vec<(ThingKey, Rectangle)>),
    Location(Location),
}

impl EditTarget {
    pub fn focus(&self, state: &mut State, measure: &impl Fn(&Text) -> Vector2, area: Option<Rectangle>) {
        match self {
            Self::Objects(objects) => {
                let bounds = objects.iter().map(|&(key, original)| {
                    state.drawing.thing(key).and_then(|t| t.bounding_box(measure))
                        .map_or(original, |b| b.rect())
                });
                focus_bounds(&mut state.camera, bounds, area);
            }
            Self::Location(location) => {
                state.camera.target = rvec2(location.x, location.y);
                state.camera.zoom = location.zoom;
            }
        }
    }
}

pub(crate) struct PromptReply {
    pub message: String,
    pub target: Option<EditTarget>,
}

impl PromptReply {
    pub fn plain(message: String) -> Self {
        Self { message, target: None }
    }
}

/// Private to one conversation. No listener, path, or transport.
#[derive(Default)]
pub(crate) struct PromptBoard {
    board: Board,
    snapshot: Option<PromptSnapshot>,
    proposal: Option<Proposal>,
}

struct PromptSnapshot {
    objects: HashMap<ThingKey, (Weak<Thing>, i64)>,
    groups: Vec<Vec<ThingKey>>,
    locations: Vec<Location>,
    background: Color,
}

impl PromptSnapshot {
    fn capture(state: &State) -> Self {
        Self {
            objects: state.drawing.thing_versions().map(|(key, thing)| {
                (key, (thing, state.drawing.stacking_rank(key)))
            }).collect(),
            groups: state.drawing.groups().map(<[_]>::to_vec).collect(),
            locations: state.drawing.locations.clone(),
            background: state.drawing.background_color.0,
        }
    }

    fn conflicts(&self, board: &Board, state: &State, edits: &[Edit]) -> bool {
        let unchanged = |key, check_rank: bool| match (self.objects.get(&key), state.drawing.thing(key)) {
            (Some((before, z)), Some(now)) => std::ptr::eq(before.as_ptr(), now)
                && (!check_rank || *z == state.drawing.stacking_rank(key)),
            (None, None) => true, // A hidden member can be part of a group.
            _ => false,
        };
        let mut group_targets = HashSet::new();
        let mut layer_targets = HashSet::new();
        for edit in edits {
            let (ids, expands_group) = match edit {
                Edit::SetText { id, .. } | Edit::SetObjectColor { id, .. } | Edit::SetTextStyle { id, .. } => (std::slice::from_ref(id), false),
                Edit::Move { id, .. } | Edit::Delete { id } => (std::slice::from_ref(id), true),
                Edit::Group { ids } | Edit::Ungroup { ids } | Edit::Duplicate { ids, .. }
                | Edit::Resize { ids, .. } => (ids.as_slice(), true),
                Edit::Reorder { ids, relative_to, .. } => {
                    for id in ids.iter().chain(relative_to) {
                        match board.key(state, id) {
                            Ok(key) if unchanged(key, true) => { layer_targets.insert(key); }
                            _ => return true,
                        }
                    }
                    (ids.as_slice(), true)
                }
                Edit::SetBackground { .. } if self.background != state.drawing.background_color.0 => return true,
                Edit::RenameLocation { index, .. } | Edit::SetLocationFavourite { index, .. }
                | Edit::GoToLocation { index }
                    if self.locations.get(*index) != state.drawing.locations.get(*index) => return true,
                _ => continue,
            };
            for id in ids {
                match board.key(state, id) {
                    Ok(key) if unchanged(key, false) => {
                        if expands_group {
                            group_targets.insert(key);
                        }
                    }
                    _ => return true,
                }
            }
        }
        group_targets.extend(&layer_targets);
        if group_targets.is_empty() {
            return false;
        }
        let targeted = |group: &[ThingKey]| group.iter().any(|key| group_targets.contains(key));
        let mut before: Vec<_> = self.groups.iter().map(Vec::as_slice).filter(|g| targeted(g)).collect();
        let mut now: Vec<_> = state.drawing.groups().filter(|g| targeted(g)).collect();
        before.sort_unstable();
        now.sort_unstable();
        before != now || now.into_iter().any(|group| {
            let check_rank = group.iter().any(|key| layer_targets.contains(key));
            group.iter().any(|&key| !unchanged(key, check_rank))
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    message: String,
    edits: Vec<Edit>,
}

impl PromptBoard {
    pub fn prompt_context(
        &mut self,
        state: &State,
        pointer: Vector2,
        measure: &impl Fn(&Text) -> Vector2,
    ) -> serde_json::Value {
        self.board.observe(state);
        self.snapshot = Some(PromptSnapshot::capture(state));
        self.proposal = None;
        let overview = self.board.query(state, Scope::Overview, 0, measure, &crate::media::Media::default());
        let Ok(Reply::Board { objects, selection, context: Some(context), .. }) = overview else {
            unreachable!("overview always returns a board with context")
        };
        let view = viewport(state.camera);
        let mut pointer_hits: Vec<_> = state
            .drawing
            .things()
            .filter_map(|(key, thing)| {
                let bounds = thing.bounding_box(measure)?.rect();
                bounds
                    .check_collision_point_rec(pointer)
                    .then_some(key)
            })
            .collect();
        pointer_hits.sort_unstable_by_key(|&key| std::cmp::Reverse(state.drawing.stacking_rank(key)));
        let under_pointer: Vec<_> = pointer_hits.into_iter().take(16).map(|key| self.board.id(key)).collect();
        let nearby: Vec<_> = state
            .drawing
            .locations
            .iter()
            .enumerate()
            .filter(|(_, p)| view.bounds.check_collision_point_rec(Vector2::new(p.x, p.y)))
            .take(32)
            .map(|(index, p)| serde_json::json!({"index":index, "name":p.name, "x":p.x, "y":p.y, "zoom":p.zoom}))
            .collect();
        let prototypes: Vec<_> = state.drawing.things().filter_map(|(key, thing)| {
            let Renderable::Card(card) = &thing.kind else { return None };
            card.target.html_path()?;
            intersects(card.rect, view.bounds).then(|| self.board.id(key))
        }).take(16).collect();
        let current_location = state.current_location().map(|i| &state.drawing.locations[i]);
        let saved_locations: Vec<_> = state.drawing.locations.iter().take(64).cloned().enumerate()
            .map(|(index, location)| SavedLocation { index, location }).collect();
        serde_json::json!({
            "objects": objects, "viewport": view, "selection": selection,
            "project_root": context.project_root,
            "pointer_world": [pointer.x, pointer.y], "bounds_at_pointer": under_pointer,
            "current_location": current_location, "visible_locations": nearby,
            "saved_locations": saved_locations, "location_count": state.drawing.locations.len(),
            "can_focus_last_edit": self.board.last_edited.iter().any(|&key| state.drawing.thing(key).is_some()),
            "visible_html_cards": prototypes,
        })
    }

    pub fn ready(&self) -> bool {
        self.proposal.is_some()
    }

    pub fn cancel(&mut self) {
        self.snapshot = None;
        self.proposal = None;
    }

    pub fn receive(&mut self, output: &str) -> Option<PromptReply> {
        if self.snapshot.is_none() || self.ready() {
            return Some(PromptReply::plain("No pending request. No edits applied.".into()));
        }
        let message = match serde_json::from_str::<Proposal>(output) {
            Err(_) => "Invalid Pi response. No edits applied.".into(),
            Ok(proposal) if proposal.edits.is_empty() => proposal.message,
            Ok(proposal) if proposal.edits.len() > MAX_EDITS =>
                format!("No edits applied: send between 1 and {MAX_EDITS} edits"),
            // Positive allowlist BEFORE prepare(): even preparing an import can read disk.
            Ok(proposal) if proposal.edits.iter().all(|edit| matches!(edit,
                Edit::AddText { .. } | Edit::AddStroke { .. } | Edit::AddShape { .. }
                | Edit::SetText { .. } | Edit::SetObjectColor { .. } | Edit::SetTextStyle { .. } | Edit::SetBackground { .. }
                | Edit::Move { .. } | Edit::Delete { .. } | Edit::Group { .. } | Edit::Ungroup { .. }
                | Edit::Reorder { .. } | Edit::Duplicate { .. } | Edit::Resize { .. } | Edit::AddLocation { .. }
                | Edit::RenameLocation { .. } | Edit::SetLocationFavourite { .. }
                | Edit::SetView { .. } | Edit::GoToLocation { .. }
                | Edit::FocusObjects { .. }
            )) => {
                self.proposal = Some(proposal);
                return None;
            }
            Ok(_) => "Only whiteboard edits are allowed. No edits applied.".into(),
        };
        self.cancel();
        Some(PromptReply::plain(message))
    }

    pub fn finish(
        &mut self,
        state: &mut State,
        busy: bool,
        measure: &impl Fn(&Text) -> Vector2,
        focus_area: Option<Rectangle>,
    ) -> Option<PromptReply> {
        if busy {
            return None;
        }
        let Proposal { message, edits } = self.proposal.take()?;
        let snapshot = self.snapshot.take().expect("queued proposal has a snapshot");
        if snapshot.conflicts(&self.board, state, &edits) {
            return Some(PromptReply::plain("A target of Pi’s edits changed or is missing. No edits applied. Send again to retry.".into()));
        }
        let location = edits.iter().find_map(|edit| match edit {
            Edit::AddLocation { .. } => Some(state.drawing.locations.len()),
            Edit::RenameLocation { index, .. } | Edit::SetLocationFavourite { index, .. } => Some(*index),
            _ => None,
        });
        let (reply, touched) = self.board.apply(state, edits, measure, focus_area);
        Some(match reply {
            Reply::Applied { .. } => {
                let objects: Vec<_> = touched.iter().filter_map(|&key| {
                    // Deletions are already hidden. Retain bounds, not the old object or its assets.
                    let bounds = match state.drawing.thing(key) {
                        Some(thing) => thing.bounding_box(measure),
                        None => snapshot.objects.get(&key)?.0.upgrade()?.bounding_box(measure),
                    }?;
                    Some((key, bounds.rect()))
                }).collect();
                let target = if objects.is_empty() {
                    location.and_then(|i| {
                        let saved = state.drawing.locations.get(i)?;
                        (snapshot.locations.get(i) != Some(saved)).then(|| EditTarget::Location(saved.clone()))
                    })
                } else {
                    Some(EditTarget::Objects(objects))
                };
                PromptReply { message: format!("{message}\nApplied to board · Undo to revert"), target }
            }
            Reply::ViewChanged { .. } => PromptReply::plain(message),
            Reply::Error { message, .. } => PromptReply::plain(format!("No edits applied: {message}")),
            _ => unreachable!("apply returns Applied or Error"),
        })
    }

    #[cfg(test)]
    pub(crate) fn finish_response(&mut self, state: &mut State, output: &str) -> String {
        self.receive(output).or_else(|| self.finish(state, false, &|_| Vector2::new(60., 24.), None)).unwrap().message
    }
}

impl LiveBoard {
    pub fn take_web_views(&mut self) -> Vec<ThingKey> {
        std::mem::take(&mut self.board.pending_web_views)
    }

    pub fn replaced_drawing(&mut self) {
        self.board.replaced();
    }

    pub fn poll(&mut self, state: &mut State, busy: bool, measure: &impl Fn(&Text) -> Vector2,
        media: &mut crate::media::Media) {
        self.board.observe(state);
        for _ in 0..8 {
            match &self.transport {
                Transport::Socket(socket) => {
                    let Some(exchange) = socket.next() else { break };
                    if Instant::now() <= exchange.deadline {
                        let reply = self.board.respond_with_media(state, exchange.request, busy, measure, media);
                        let _ = exchange.reply.send(reply);
                    }
                }
                #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
                Transport::Host(host) => {
                    use crate::reload_abi::{NEXT_BOARD_REQUEST, REPLY_TO_BOARD};
                    let request = host.request(NEXT_BOARD_REQUEST, &[]);
                    if request.is_empty() { break; }
                    let reply = match serde_json::from_slice(&request) {
                        Ok(request) => self.board.respond_with_media(state, request, busy, measure, media),
                        Err(error) => Reply::error(None, ErrorCode::Invalid, error.to_string()),
                    };
                    if let Ok(bytes) = serde_json::to_vec(&reply) {
                        host.request(REPLY_TO_BOARD, &bytes);
                    }
                }
            }
        }
    }
}

pub(crate) use socket::request;

/// The resident host owns the listener; generations borrow the request/reply transport.
#[cfg(all(target_os = "macos", feature = "shared-raylib"))]
pub(crate) struct HostInbox {
    socket: socket::Inbox,
    pending: Option<socket::Exchange>,
}

#[cfg(all(target_os = "macos", feature = "shared-raylib"))]
impl HostInbox {
    pub fn bind(directory: &Path) -> io::Result<Self> {
        Ok(Self { socket: socket::Inbox::bind_in(directory)?, pending: None })
    }

    pub fn endpoint(&self) -> &Path { self.socket.path() }

    pub fn next(&mut self) -> Vec<u8> {
        self.pending = self.socket.next().filter(|exchange| Instant::now() <= exchange.deadline);
        self.pending.as_ref().and_then(|exchange| serde_json::to_vec(&exchange.request).ok()).unwrap_or_default()
    }

    pub fn reply(&mut self, bytes: &[u8]) {
        if let Some(exchange) = self.pending.take() {
            let reply = serde_json::from_slice(bytes).unwrap_or_else(|error| Reply::error(None, ErrorCode::Invalid, error.to_string()));
            let _ = exchange.reply.send(reply);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{Canvas, Paste, selection_bounds, thing_at};

    fn measure(_: &Text) -> Vector2 {
        rvec2(20., 12.)
    }

    fn label(text: &str) -> Edit {
        Edit::AddText {
            at: [20., 30.],
            text: text.into(),
            markdown: false,
            size: None,
            color: None,
            font: None,
        }
    }

    #[test]
    fn prompt_rejects_non_board_actions_before_applying_any_edit() {
        let mut state = State::default();
        let mut board = PromptBoard::default();
        let before = state.drawing.revision();
        for forbidden in [
            serde_json::json!({"op":"add_image","at":[0,0],"path":"/test.png"}),
            serde_json::json!({"op":"add_file","at":[0,0],"path":"/test"}),
            serde_json::json!({"op":"add_html_file","at":[0,0],"path":"/test.html"}),
            serde_json::json!({"op":"add_web_view","at":[0,0],"url":"https://example.com"}),
            serde_json::json!({"op":"add_link","at":[0,0],"url":"https://example.com"}),
            serde_json::json!({"op":"shell","command":"echo test"}),
        ] {
            board.prompt_context(&state, Vector2::zero(), &measure);
            let response = serde_json::json!({"message":"Done", "edits":[label("No"), forbidden, {"op":"set_view","at":[80,90]}]});
            let result = board.finish_response(&mut state, &response.to_string());
            assert!(result.contains("No edits applied"));
            assert_eq!(state.drawing.revision(), before);
            assert_eq!(state.camera.target, Vector2::zero());
            assert!(board.board.pending_web_views.is_empty());
        }
    }

    #[test]
    fn prompt_smooth_stroke_validates_point_count_and_undoes() {
        let mut state = State::default();
        let mut board = PromptBoard::default();
        for count in 1..=3 {
            board.prompt_context(&state, Vector2::zero(), &measure);
            let points = [[0, 0], [4, 8], [8, 0]];
            let response = serde_json::json!({"message":"Ink", "edits":[{
                "op":"add_stroke", "points": &points[..count], "smooth":true
            }]});
            let result = board.finish_response(&mut state, &response.to_string());
            if count == 1 {
                assert!(result.contains("No edits applied"));
            } else {
                assert!(result.contains("Applied to board"));
                let (_, thing) = state.drawing.things().next().unwrap();
                let Renderable::Stroke(stroke) = &thing.kind else { panic!("missing stroke") };
                assert!(!stroke.straight);
                assert_eq!(stroke.points.len(), count);
                state.drawing.undo();
            }
            assert_eq!(state.drawing.things().count(), 0);
        }
    }

    #[test]
    fn prompt_edits_unchanged_target_after_user_edits_another_object() {
        let mut state = State::default();
        let mut board = PromptBoard::default();
        let mut canvas = Canvas::default();
        canvas.paste(&mut state, rvec2(0., 0.), Paste::Text("Target".into()));
        let target = state.selected_things[0];
        canvas.paste(&mut state, rvec2(80., 40.), Paste::Text("Other".into()));
        let other = state.selected_things[0];
        board.prompt_context(&state, Vector2::zero(), &measure);
        state.drawing.move_things_with_undo(&[other], rvec2(20., 10.));
        state.selected_things.clear();
        let response = serde_json::json!({"message":"Updated", "edits":[
            {"op":"set_text", "id":board.board.id(target), "text":"Updated"}
        ]}).to_string();
        let reply = board.finish_response(&mut state, &response);
        assert!(reply.contains("Applied to board"), "{reply}");
        let bounds = |state: &State| state.drawing.thing(other).unwrap().bounding_box(&measure).unwrap().rect();
        let other_position = bounds(&state);
        state.drawing.undo();
        assert_eq!(bounds(&state), other_position);
        assert!(matches!(&state.drawing.thing(target).unwrap().kind,
            Renderable::Text(text) if text.content == "Target"));
    }

    #[test]
    fn prompt_rejects_entire_batch_if_target_or_its_group_changes_while_waiting() {
        for change in ["target", "group member", "membership", "deleted"] {
            let mut state = State::default();
            let mut board = PromptBoard::default();
            let mut canvas = Canvas::default();
            let keys: Vec<_> = ["Target", "Grouped", "Other"].into_iter().map(|name| {
                canvas.paste(&mut state, rvec2(0., 0.), Paste::Text(name.into()));
                state.selected_things[0]
            }).collect();
            let [target, member, other] = keys.as_slice() else { unreachable!() };
            state.drawing.group_with_undo(&[*target, *member]);
            board.prompt_context(&state, Vector2::zero(), &measure);
            let response = serde_json::json!({"message":"Moved", "edits":[
                label("Must not be added"), {"op":"move", "id":board.board.id(*target), "by":[10., 0.]}
            ]}).to_string();
            assert!(board.receive(&response).is_none());
            assert!(board.finish(&mut state, true, &measure, None).is_none());
            match change {
                "target" => state.drawing.move_things_with_undo(&[*target], rvec2(15., 0.)),
                "group member" => state.drawing.move_things_with_undo(&[*member], rvec2(15., 0.)),
                "membership" => state.drawing.group_with_undo(&[*member, *other]),
                "deleted" => state.drawing.remove_group_with_undo(vec![*target, *member]),
                _ => unreachable!(),
            }
            let revision = state.drawing.revision();
            let count = state.drawing.things().count();
            let reply = board.finish(&mut state, false, &measure, None).unwrap();
            assert!(reply.target.is_none());
            let reply = reply.message;
            assert!(reply.contains("target of Pi’s edits changed"), "{change}: {reply}");
            assert_eq!(state.drawing.revision(), revision);
            assert_eq!(state.drawing.things().count(), count);
        }
    }

    #[test]
    fn prompt_reorders_groups_and_rejects_invalid_or_stale_targets_atomically() {
        let mut state = State::default();
        let mut board = PromptBoard::default();
        let mut canvas = Canvas::default();
        let mut add = |name: &str| {
            canvas.paste(&mut state, Vector2::zero(), Paste::Text(name.into()));
            state.selected_things[0]
        };
        let (a, anchor, b) = (add("A"), add("Anchor"), add("B"));
        state.drawing.group_with_undo(&[a, b]);
        let context = board.prompt_context(&state, Vector2::zero(), &measure);
        let [id_a, id_b, id_anchor] = [a,b,anchor].map(|key| board.board.id(key));
        assert_eq!(context["bounds_at_pointer"][0], id_b);
        assert!(context["objects"].as_array().unwrap().iter().all(|obj| obj["z"].is_i64()));
        let reorder = |relative_to: &str| serde_json::json!({
            "op":"reorder", "ids":[id_a], "placement":"below", "relative_to":relative_to
        });
        let reply = |edit| serde_json::json!({"message":"Stacked", "edits":[label("New note"), edit]}).to_string();
        let ranks = |state: &State| [a, anchor, b].map(|key| state.drawing.stacking_rank(key));
        let original = ranks(&state);
        assert!(board.finish_response(&mut state, &reply(reorder(&id_b))).contains("No edits applied"));
        assert_eq!(ranks(&state), original);
        assert_eq!(state.drawing.things().count(), 3);

        board.prompt_context(&state, Vector2::zero(), &measure);
        assert!(board.finish_response(&mut state, &reply(reorder(&id_anchor))).contains("Applied to board"));
        let [a_z, anchor_z, b_z] = ranks(&state);
        assert!(a_z < b_z && b_z < anchor_z);
        state.drawing.undo();
        assert_eq!(ranks(&state), original);
        assert_eq!(state.drawing.things().count(), 3);

        board.prompt_context(&state, Vector2::zero(), &measure);
        state.drawing.restack_with_undo(&[anchor], LayerPlacement::Back);
        let current = ranks(&state);
        assert!(board.finish_response(&mut state, &reply(reorder(&id_anchor))).contains("No edits applied"));
        assert_eq!(ranks(&state), current);
        assert_eq!(state.drawing.things().count(), 3);
    }

    #[test]
    fn prompt_detects_conflicts_only_on_targeted_board_settings() {
        let mut state = State::default();
        let mut board = PromptBoard::default();
        state.drawing.add_location_with_undo(Location::new(Vector2::zero(), 1.));
        board.prompt_context(&state, Vector2::zero(), &measure);
        state.drawing.name_location(0, "User location");
        let reply = board.finish_response(&mut state, r#"{"message":"Renamed","edits":[{"op":"rename_location","index":0,"name":"Pi location"}]}"#);
        assert!(reply.contains("No edits applied"));
        assert_eq!(state.drawing.locations[0].name, "User location");

        board.prompt_context(&state, Vector2::zero(), &measure);
        state.drawing.background_color.0 = Color::RED;
        let reply = board.finish_response(&mut state, r#"{"message":"Changed color","edits":[{"op":"set_background","color":[0,0,0,255]}]}"#);
        assert!(reply.contains("No edits applied"));
        assert_eq!(state.drawing.background_color.0, Color::RED);

        board.prompt_context(&state, Vector2::zero(), &measure);
        state.drawing.background_color.0 = Color::BLUE;
        state.drawing.add_location_with_undo(Location::new(rvec2(10., 10.), 1.));
        let reply = board.finish_response(&mut state, r#"{"message":"Renamed","edits":[{"op":"rename_location","index":0,"name":"Pi location"}]}"#);
        assert!(reply.contains("Applied to board"));
        assert_eq!(state.drawing.locations[0].name, "Pi location");
        assert_eq!(state.drawing.locations.len(), 2);
        assert_eq!(state.drawing.background_color.0, Color::BLUE);
    }

    #[test]
    fn reply_targets_come_from_the_committed_turn_not_the_message_or_last_edit() {
        let mut state = State::default();
        state.camera.offset = rvec2(500, 350);
        state.camera.zoom = 1.;
        let mut board = PromptBoard::default();
        let mut turn = |state: &mut State, edit: serde_json::Value| {
            board.prompt_context(state, Vector2::zero(), &measure);
            let response = serde_json::json!({"message":"Applied to board", "edits":[edit]});
            assert!(board.receive(&response.to_string()).is_none());
            board.finish(state, false, &measure, None).unwrap().target
        };
        let target = turn(&mut state, serde_json::json!({"op":"add_text","at":[3000,2000],"text":"Label"}));
        assert!(matches!(target, Some(EditTarget::Objects(_))));
        for edit in [
            serde_json::json!({"op":"set_background","color":[43,55,90,255]}),
            serde_json::json!({"op":"focus_objects"}),
            serde_json::json!({"op":"add_stroke","points":[]}),
        ] {
            assert!(turn(&mut state, edit).is_none());
        }
        let saved = turn(&mut state, serde_json::json!({
            "op":"add_location", "at":[-1000,500], "zoom":2, "name":"Review"
        })).unwrap();
        saved.focus(&mut state, &measure, None);
        assert_eq!(state.camera.target, rvec2(-1000, 500));
        assert_eq!(state.camera.zoom, 2.);
        let id = board.board.id(state.drawing.things().next().unwrap().0);
        board.prompt_context(&state, Vector2::zero(), &measure);
        let response = serde_json::json!({"message":"Removed", "edits":[{"op":"delete", "id":id}]});
        assert!(board.receive(&response.to_string()).is_none());
        let deleted = board.finish(&mut state, false, &measure, None).unwrap().target.unwrap();
        deleted.focus(&mut state, &measure, None);
        assert!(state.camera.target.x >= 3000.);
        assert_eq!(state.drawing.things().count(), 0);
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 1);
    }

    #[test]
    fn prompt_edits_and_focuses_in_one_reply() {
        let mut state = State::default();
        state.camera.offset = rvec2(500, 350);
        state.camera.zoom = 1.;
        let mut board = PromptBoard::default();
        board.prompt_context(&state, Vector2::zero(), &measure);
        let response = r#"{"message":"Added and centered","edits":[{"op":"add_text","at":[3000,2000],"text":"Act I"},{"op":"focus_objects"}]}"#;
        assert!(board.receive(response).is_none());
        let reply = board.finish(&mut state, false, &measure, None).unwrap();
        assert!(reply.target.is_some(), "{}", reply.message);
        let center = state.camera.target;
        assert!(center.x >= 3000. && center.y >= 2000.);
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 0);
        assert_eq!(state.camera.target, center);
    }

    #[test]
    fn prompt_focus_validates_surviving_targets_and_uses_post_move_bounds() {
        let mut state = State::default();
        state.camera.offset = rvec2(500, 350);
        state.camera.zoom = 1.;
        Canvas::default().paste(&mut state, Vector2::zero(), Paste::Text("Before".into()));
        let mut board = PromptBoard::default();
        let snapshot = board.prompt_context(&state, Vector2::zero(), &measure);
        let id = &snapshot["objects"][0]["id"];
        let revision = state.drawing.revision();
        for focus in [serde_json::json!({"op":"focus_objects"}), serde_json::json!({"op":"focus_objects","ids":[id]})] {
            board.prompt_context(&state, Vector2::zero(), &measure);
            let response = serde_json::json!({"message":"Removed","edits":[{"op":"delete","id":id},focus]});
            assert!(board.finish_response(&mut state, &response.to_string()).contains("No edits applied"));
            assert_eq!(state.drawing.revision(), revision);
            assert_eq!(state.camera.target, Vector2::zero());
        }
        board.prompt_context(&state, Vector2::zero(), &measure);
        let response = serde_json::json!({"message":"Rewritten and centered","edits":[
            {"op":"set_text","id":id,"text":"Act I"}, {"op":"move","id":id,"by":[4000,3000]},
            {"op":"focus_objects","ids":[id]}
        ]});
        assert!(board.finish_response(&mut state, &response.to_string()).contains("Applied to board"));
        assert_eq!(state.camera.target, rvec2(4030, 3012));
        state.drawing.undo();
        let snapshot = board.prompt_context(&state, Vector2::zero(), &measure);
        assert_eq!(snapshot["objects"][0]["text"], "Before");
        assert_eq!(state.camera.target, rvec2(4030, 3012));
    }

    #[test]
    fn prompt_can_save_and_visit_in_one_reply() {
        let mut state = State::default();
        let mut board = PromptBoard::default();
        board.prompt_context(&state, Vector2::zero(), &measure);
        let response = r#"{"message":"Saved and visited","edits":[{"op":"add_location","at":[100,200],"zoom":3},{"op":"go_to_location","index":0}]}"#;
        assert!(board.finish_response(&mut state, response).contains("Applied to board"));
        assert_eq!(state.camera.target, rvec2(100, 200));
        assert_eq!(state.camera.zoom, 3.);
        state.drawing.undo();
        assert!(state.drawing.locations.is_empty());
    }

    #[test]
    fn prompt_can_save_and_visit_an_offscreen_location() {
        let mut state = State::default();
        state.camera.offset = rvec2(500., 350.);
        state.camera.zoom = 1.;
        let mut board = PromptBoard::default();
        board.prompt_context(&state, Vector2::zero(), &measure);
        let reply = board.finish_response(&mut state, r#"{"message":"Saved","edits":[{"op":"add_location","at":[3000,2000],"zoom":9000,"name":"Translation"}]}"#);
        assert!(reply.contains("Applied to board"));
        assert_eq!(state.camera.target, Vector2::zero());
        let snapshot = board.prompt_context(&state, Vector2::zero(), &measure);
        assert_eq!(snapshot["visible_locations"], serde_json::json!([]));
        assert_eq!(snapshot["saved_locations"][0]["name"], "Translation");
        assert_eq!(snapshot["saved_locations"][0]["zoom"], 4096.);
        let rev = state.drawing.revision();
        let reply = board.finish_response(&mut state, r#"{"message":"Went to Translation","edits":[{"op":"go_to_location","index":0}]}"#);
        assert_eq!(reply, "Went to Translation");
        assert_eq!(state.camera.target, rvec2(3000, 2000));
        assert_eq!(state.camera.zoom, 4096.);
        assert_eq!(state.drawing.revision(), rev);
        state.drawing.undo();
        assert!(state.drawing.locations.is_empty());
        assert_eq!(state.camera.target, rvec2(3000, 2000));
    }

    #[test]
    fn prompt_can_format_text_and_recolour_a_shape_as_one_undoable_edit() {
        let mut state = State::default();
        let mut board = PromptBoard::default();
        board.prompt_context(&state, Vector2::zero(), &measure);
        let add = r##"{"message":"Added","edits":[{"op":"add_text","at":[20,80],"text":"# Notes","markdown":true},{"op":"add_shape","shape":"box","from":[20,150],"to":[100,200]}]}"##;
        assert!(board.finish_response(&mut state, add).contains("Applied to board"));
        let snapshot = board.prompt_context(&state, Vector2::zero(), &measure);
        let objects = snapshot["objects"].as_array().unwrap();
        let text = objects.iter().find(|o| o["kind"] == "text").unwrap();
        let shape = objects.iter().find(|o| o["kind"] == "stroke").unwrap();
        assert_eq!(text["markdown"], true);
        let change = serde_json::json!({"message":"Updated","edits":[
            {"op":"set_text","id":text["id"],"text":"- **Retry**"},
            {"op":"set_object_color","id":shape["id"],"color":[34,51,68,255]}
        ]});
        assert!(board.finish_response(&mut state, &change.to_string()).contains("Applied to board"));
        let check = |state: &State, source, color| {
            assert!(state.drawing.things().any(|(_, t)| matches!(&t.kind, Renderable::Text(label) if label.content == source && label.markdown)));
            assert!(state.drawing.things().any(|(_, t)| matches!(&t.kind, Renderable::Stroke(stroke) if stroke.straight && stroke.color == color)));
        };
        check(&state, "- **Retry**", Color::new(34, 51, 68, 255));
        state.drawing.undo();
        check(&state, "# Notes", Color::BLACK);
        board.prompt_context(&state, Vector2::zero(), &measure);
        let invalid = serde_json::json!({"message":"Invalid","edits":[
            {"op":"set_text","id":text["id"],"text":"Should not change","markdown":false},
            {"op":"set_object_color","id":"missing","color":[0,0,0,255]}
        ]});
        assert!(board.finish_response(&mut state, &invalid.to_string()).contains("No edits applied"));
        check(&state, "# Notes", Color::BLACK);
    }

    #[test]
    fn prompt_can_favourite_a_saved_location_and_rejects_stale_or_invalid_targets() {
        let mut state = State::default();
        state.drawing.add_location_with_undo(Location::new(rvec2(100, 200), 2.));
        let mut board = PromptBoard::default();
        let edit = r#"{"message":"Favourited","edits":[{"op":"set_location_favourite","index":0,"favourite":true}]}"#;
        board.prompt_context(&state, Vector2::zero(), &measure);
        assert!(board.finish_response(&mut state, edit).contains("Applied to board"));
        assert_eq!(state.camera.target, Vector2::zero());
        let snapshot = board.prompt_context(&state, Vector2::zero(), &measure);
        assert_eq!(snapshot["saved_locations"][0]["favourite"], true);
        state.drawing.undo();
        assert!(!state.drawing.locations[0].favourite);
        let revision = state.drawing.revision();
        assert!(board.finish_response(&mut state, edit).contains("No edits applied"));
        board.prompt_context(&state, Vector2::zero(), &measure);
        let invalid = r#"{"message":"Favourited","edits":[{"op":"set_location_favourite","index":0,"favourite":true},{"op":"set_location_favourite","index":1,"favourite":true}]}"#;
        assert!(board.finish_response(&mut state, invalid).contains("No edits applied"));
        assert_eq!(state.drawing.revision(), revision);
        assert!(!state.drawing.locations[0].favourite);
    }

    #[test]
    fn live_client_can_set_and_inspect_view_without_changing_revision() {
        let mut state = State::default();
        let mut board = Board::default();
        let set = |at, zoom| Edit::SetView { at, zoom };
        let camera = |state: &State| (state.camera.target, state.camera.zoom);
        for (edit, target, zoom) in [
            (set([100., 20.], Some(-2.)), rvec2(100, 20), 1. / 4096.),
            (set([12., 70.], None), rvec2(12, 70), 1. / 4096.),
            (set([100., 20.], Some(1.0e6)), rvec2(100, 20), 4096.),
        ] {
            let request = Request::Apply { revision: 0, edits: vec![edit] };
            assert!(matches!(board.respond(&mut state, request, false, &measure),
                Reply::ViewChanged { revision: 0 }));
            assert_eq!(camera(&state), (target, zoom));
        }
        let before = camera(&state);
        for edits in [
            vec![set([0., 0.], Some(f32::INFINITY))],
            vec![label("Must not be added"), set([0., 0.], Some(f32::INFINITY))],
            vec![label("Must not be added"), set([0., 0.], None), set([1., 1.], None)],
            vec![Edit::GoToLocation { index: 0 }],
            vec![Edit::FocusObjects { ids: Some(vec!["missing".into()]) }],
        ] {
            let request = Request::Apply { revision: 0, edits };
            assert!(matches!(board.respond(&mut state, request, false, &measure),
                Reply::Error { code: ErrorCode::Invalid, .. }));
            assert_eq!(camera(&state), before);
            assert_eq!(state.drawing.revision(), 0);
        }
        let Reply::Board { context: Some(context), .. } = board.respond(&mut state,
            Request::Query { since: None, scope: Scope::Overview, offset: 0 }, false, &measure
        ) else { panic!("view was not reported") };
        assert_eq!(context.viewport.center, [100., 20.]);
        assert_eq!(context.viewport.zoom, 4096.);
    }

    #[test]
    fn prompt_additions_wait_for_busy_board_and_commit_once_after_unrelated_edit() {
        let mut state = State::default();
        let mut board = PromptBoard::default();
        board.prompt_context(&state, Vector2::zero(), &measure);
        let response = serde_json::json!({"message":"Two notes", "edits":[label("A"),label("B")]}).to_string();
        assert!(board.receive(&response).is_none());
        assert!(board.finish(&mut state, true, &measure, None).is_none());
        assert_eq!(state.drawing.things().count(), 0);
        Canvas::default().paste(&mut state, rvec2(80., 40.), Paste::Text("User note".into()));
        assert!(board.finish(&mut state, false, &measure, None).unwrap().message.contains("Applied to board"));
        assert!(board.finish(&mut state, false, &measure, None).is_none());
        assert_eq!(state.drawing.things().count(), 3);
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 1);
    }

    #[test]
    fn web_views_open_only_after_a_valid_commit_and_undo_with_the_batch() {
        let mut state = State::default();
        state.camera.zoom = 2.;
        let mut board = Board::default();
        let url = "https://jira.example.com/browse/PROD-1234";
        let view = |url: &str| serde_json::from_value(serde_json::json!({
            "op": "add_web_view", "url": url, "at": [12, 34]
        })).unwrap();
        for invalid in ["file:///tmp/file", "javascript:alert(1)", "https://u:p@example.com"] {
            let request = Request::Apply {
                revision: 0,
                edits: vec![view(url), view(invalid)],
            };
            assert!(matches!(board.respond(&mut state, request, false, &measure),
                Reply::Error { code: ErrorCode::Invalid, .. }));
            assert!(board.pending_web_views.is_empty());
            assert_eq!(state.drawing.things().count(), 0);
        }
        let request = Request::Apply {
            revision: 0,
            edits: vec![label("Ticket"), view(url)],
        };
        let Reply::Applied { created, .. } = board.respond(&mut state, request, false, &measure)
        else { panic!("web view not created") };
        let pending = std::mem::take(&mut board.pending_web_views);
        assert_eq!(pending.len(), 1);
        assert_eq!(board.id(pending[0]), created[1]);
        let query = Request::Query {
            since: None,
            scope: Scope::Ids(vec![created[1].clone()]),
            offset: 0,
        };
        let Reply::Board { objects, .. } = board.respond(&mut state, query, false, &measure)
        else { panic!("missing card") };
        assert_eq!(objects[0].bounds, Some(Rectangle::new(12., 34., 320., 240.)));
        assert!(matches!(&objects[0].details, Some(Details::Card {
            target_kind, target: Some(target), ..
        }) if target_kind == "url" && target == url));
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 0);
        state.drawing.redo();
        assert_eq!(state.drawing.things().count(), 2);
        assert!(board.pending_web_views.is_empty());
    }

    #[test]
    fn html_file_card_is_inspectable_and_undoable_but_never_queues_a_preview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("my page.HTML");
        std::fs::write(&path, "<script>document.title = 'Preview';</script>").unwrap();
        let mut state = State::default();
        let mut board = Board::default();
        let add = |path: &std::path::Path| {
            serde_json::from_value(serde_json::json!({
                "op": "add_html_file", "path": path, "at": [12, 34]
            }))
            .unwrap()
        };
        let invalid = Request::Apply {
            revision: 0,
            edits: vec![add(&path), add(&dir.path().join("missing.htm"))],
        };
        assert!(matches!(
            board.respond(&mut state, invalid, false, &measure),
            Reply::Error {
                code: ErrorCode::Invalid,
                ..
            }
        ));
        assert_eq!(state.drawing.things().count(), 0);
        let request = Request::Apply {
            revision: 0,
            edits: vec![add(&path)],
        };
        let Reply::Applied { created, .. } = board.respond(&mut state, request, false, &measure)
        else {
            panic!("HTML card not created")
        };
        assert!(board.pending_web_views.is_empty());
        let query = Request::Query {
            since: None,
            scope: Scope::Ids(created),
            offset: 0,
        };
        let Reply::Board { objects, .. } = board.respond(&mut state, query, false, &measure)
        else {
            panic!("HTML card not inspectable")
        };
        assert!(matches!(&objects[0].details, Some(Details::Card { target_kind, target: Some(target), preview: Some(status) })
            if status == "closed" && target_kind == "file" && Some(target.as_str()) == path.to_str()));
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 0);
        state.drawing.redo();
        assert_eq!(state.drawing.things().count(), 1);
        assert!(board.pending_web_views.is_empty());
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn pi_can_find_a_prototype_and_its_notes_but_cannot_start_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.html");
        std::fs::write(&path, "<input>").unwrap();
        let mut state = State::default();
        state.camera.zoom = 2.;
        state.camera.target = Vector2::zero();
        state.camera.offset = rvec2(640., 360.);
        let mut live = LiveBoard::start().unwrap();
        let request = Request::Apply {
            revision: 0,
            edits: serde_json::from_value(serde_json::json!([
                {"op":"add_html_file", "at":[-200,-120], "path":path},
                {"op":"add_text", "at":[140,-60], "text":"Increase contrast"},
                {"op":"add_stroke", "points":[[125,-60],[135,-60]]},
                {"op":"add_text", "at":[1000,1000], "text":"Elsewhere"}
            ])).unwrap(),
        };
        let Reply::Applied { created, revision } = live.board.respond(&mut state, request, false, &measure)
        else { panic!("creation failed") };
        let id = created[0].clone();
        let context = PromptBoard::default().prompt_context(&state, Vector2::zero(), &measure);
        assert_eq!(context["visible_html_cards"], serde_json::json!([id]));
        assert_eq!(context["bounds_at_pointer"], serde_json::json!([id]));
        let query = Request::Query { since: None, scope: Scope::Near(id.clone()), offset: 0 };
        let Reply::Board { objects, .. } = live.board.respond(&mut state, query, false, &measure)
        else { panic!("near query failed") };
        assert_eq!(objects.len(), 3);
        assert_eq!(objects[0].bounds, Some(Rectangle::new(-200., -120., 320., 240.)));
        assert_eq!(objects[1].text.as_deref(), Some("Increase contrast"));
        assert_eq!(objects[2].kind, ObjectKind::Stroke);
        let reload = |revision| Request::ReloadHtml { id: id.clone(), revision };
        for (request, code) in [(reload(0), ErrorCode::Conflict), (reload(revision), ErrorCode::Invalid)] {
            assert!(matches!(live.board.respond(&mut state, request, false, &measure),
                Reply::Error { code: actual, .. } if actual == code));
        }
        assert_eq!(live.board.revision, revision);
        assert!(live.board.pending_web_views.is_empty());
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 0);
    }

    #[test]
    fn overview_is_bounded_and_scoped_queries_include_geometry() {
        let mut state = State::default();
        let mut board = Board::default();
        let mut edits = (0..45).map(|_| label(&"é".repeat(200))).collect::<Vec<_>>();
        edits.push(Edit::AddStroke {
            points: vec![[120., 120.], [130., 130.]],
            width: Some(2.),
            color: None,
            smooth: false,
        });
        edits.push(Edit::SetMetadata { metadata: Box::new(serde_json::from_value(serde_json::json!({
            "title": "Ticket 123",
            "regions": [{"name": "Map", "bounds": {"x": 100., "y": 100., "width": 50., "height": 50.}}]
        })).unwrap()) });
        let Reply::Applied { created, .. } = board.respond(
            &mut state,
            Request::Apply { revision: 0, edits },
            false,
            &measure,
        ) else {
            panic!("batch not applied");
        };
        let query = |scope, offset| Request::Query {
            since: None,
            scope,
            offset,
        };
        let Reply::Board {
            context: Some(context),
            objects,
            ..
        } = board.respond(&mut state, query(Scope::Overview, 0), false, &measure)
        else {
            panic!("missing overview");
        };
        assert_eq!(context.metadata.title, "Ticket 123");
        assert_eq!(context.matched, 46);
        assert_eq!(context.next_offset, Some(40));
        assert_eq!(context.counts[&ObjectKind::Stroke], 1);
        assert_eq!(objects.len(), 40);
        assert!(objects
            .iter()
            .all(|o| o.details.is_none() && o.text.as_ref().unwrap().ends_with('…')));
        let Reply::Board {
            context: Some(context),
            objects,
            ..
        } = board.respond(&mut state, query(Scope::Overview, 40), false, &measure)
        else {
            panic!("missing next page");
        };
        assert_eq!(context.next_offset, None);
        assert_eq!(objects.len(), 6);
        let Reply::Board { objects, .. } = board.respond(
            &mut state,
            query(Scope::Region("Map".into()), 0),
            false,
            &measure,
        ) else {
            panic!("missing region");
        };
        assert_eq!(objects.len(), 1);
        assert_eq!(&objects[0].id, created.last().unwrap());
        assert!(
            matches!(&objects[0].details, Some(Details::Stroke { points, width: 2., .. }) if points.len() == 2)
        );
        state.select(vec![board.key(&state, &created[0]).unwrap()]);
        let Reply::Board { objects, .. } =
            board.respond(&mut state, query(Scope::Selection, 0), false, &measure)
        else {
            panic!("missing selection");
        };
        assert_eq!(objects.len(), 1);
        assert!(matches!(&objects[0].details, Some(Details::Text { .. })));
        assert!(matches!(
            board.respond(
                &mut state,
                query(Scope::Ids(vec!["not-on-this-board".into()]), 0),
                false,
                &measure
            ),
            Reply::Error {
                code: ErrorCode::Invalid,
                ..
            }
        ));
    }

    #[test]
    fn metadata_is_validated_atomically_and_round_trips_with_undo_and_redo() {
        let mut state = State::default();
        let mut board = Board::default();
        let edits = vec![
            label("must not leak"),
            Edit::SetMetadata {
                metadata: Box::new(BoardMetadata {
                    links: vec![crate::board_metadata::BoardLink {
                        label: "Ticket".into(),
                        url: "file:///tmp/ticket".into(),
                    }],
                    ..BoardMetadata::default()
                }),
            },
        ];
        assert!(matches!(
            board.respond(
                &mut state,
                Request::Apply { revision: 0, edits },
                false,
                &measure
            ),
            Reply::Error {
                code: ErrorCode::Invalid,
                ..
            }
        ));
        assert_eq!(state.drawing.things().count(), 0);
        let edits = vec![
            label("flow"),
            Edit::SetMetadata {
                metadata: Box::new(BoardMetadata {
                    title: "Ticket 123".into(),
                    purpose: "Decide retry behavior".into(),
                    ..BoardMetadata::default()
                }),
            },
        ];
        assert!(matches!(
            board.respond(
                &mut state,
                Request::Apply { revision: 0, edits },
                false,
                &measure
            ),
            Reply::Applied { revision: 1, .. }
        ));
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ticket.draw");
        crate::persistence::save(&state, &path).unwrap();
        let mut drawing = crate::persistence::load(&path).unwrap().drawing;
        assert_eq!(drawing.metadata.title, "Ticket 123");
        drawing.undo();
        assert!(drawing.metadata.is_empty());
        assert_eq!(drawing.things().count(), 0);
        drawing.redo();
        assert_eq!(drawing.metadata.title, "Ticket 123");
        assert_eq!(drawing.things().count(), 1);
    }

    #[test]
    fn documented_request_flow_draws_two_labeled_boxes_and_an_arrow_in_one_batch() {
        let edits =
            serde_json::from_str(include_str!("../docs/examples/request-flow.json")).unwrap();
        let mut state = State::default();
        let mut board = Board::default();
        let reply = board.respond(
            &mut state,
            Request::Apply { revision: 0, edits },
            false,
            &measure,
        );
        assert!(matches!(reply, Reply::Applied { revision: 1, created } if created.len() == 6));
        let mut labels = Vec::new();
        let mut paths = Vec::new();
        for (_, thing) in state.drawing.things() {
            match &thing.kind {
                Renderable::Text(text) => labels.push(text.content.as_str()),
                Renderable::Stroke(stroke) if stroke.straight => paths.push(&stroke.points),
                kind => panic!("unexpected diagram object: {kind:?}"),
            }
        }
        assert_eq!(labels, ["Request", "Response"]);
        assert_eq!(
            paths.iter().map(|path| path.len()).collect::<Vec<_>>(),
            [5, 5, 2, 3]
        );
        assert!(paths[..2].iter().all(|path| path.first() == path.last()));
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 0);
    }

    #[test]
    fn documented_review_marks_keep_their_text_and_stroke_styles() {
        let edits =
            serde_json::from_str(include_str!("../docs/examples/review-marks.json")).unwrap();
        let mut state = State::default();
        let mut board = Board::default();
        let reply = board.respond(
            &mut state,
            Request::Apply { revision: 0, edits },
            false,
            &measure,
        );
        assert!(matches!(reply, Reply::Applied { created, .. } if created.len() == 6));

        let mut labels = Vec::new();
        let mut strokes = Vec::new();
        for (_, thing) in state.drawing.things() {
            match &thing.kind {
                Renderable::Text(text) => labels.push((text.content.as_str(), text.size.0)),
                Renderable::Stroke(stroke) => strokes.push(stroke),
                kind => panic!("unexpected review object: {kind:?}"),
            }
        }
        assert_eq!(
            labels,
            [("Review notes", 32), ("Ready to ship", 22), ("Check retry limit", 22)]
        );
        assert_eq!(strokes[0].points.len(), 3);
        assert_eq!(strokes[1].points.first(), strokes[1].points.last());
        assert_eq!(strokes[2].brush_size, 9.);
        assert_eq!(rgba(strokes[2].color), [15, 98, 254, 96]);
    }

    #[test]
    fn agent_batch_is_one_undoable_edit_and_stale_writes_do_not_overwrite_human_work() {
        let mut state = State::default();
        Canvas::default().paste(
            &mut state,
            rvec2(10., 10.),
            Paste::Text("Human text".into()),
        );
        let human = state.selected_things[0];
        let mut board = Board::default();
        let Reply::Board {
            revision,
            selection,
            ..
        } = board.respond(
            &mut state,
            Request::Inspect { since: None },
            false,
            &measure,
        )
        else {
            panic!("expected board view")
        };
        assert_eq!(selection, [board.id(human)]);
        let edits = vec![
            Edit::Move {
                id: selection[0].clone(),
                by: [25., 0.],
            },
            Edit::SetText {
                id: selection[0].clone(),
                text: "Reworded".into(),
                markdown: None,
            },
            label("Agent label"),
        ];
        let reply = board.respond(
            &mut state,
            Request::Apply { revision, edits },
            false,
            &measure,
        );
        let Reply::Applied {
            revision: edited,
            created,
        } = reply
        else {
            panic!("{reply:?}")
        };
        assert_eq!(edited, revision + 1);
        assert_eq!(created.len(), 1);
        assert_eq!(state.selected_things, [human]);
        assert_eq!(state.drawing.history_depths(), (2, 0));
        let human_label = |state: &State| match &state.drawing.thing(human).unwrap().kind {
            Renderable::Text(text) => (text.content.clone(), text.position),
            _ => panic!("not a label"),
        };
        assert_eq!(
            human_label(&state),
            ("Reworded".into(), Some(rvec2(35., 10.)))
        );
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 1);
        assert_eq!(
            human_label(&state),
            ("Human text".into(), Some(rvec2(10., 10.)))
        );
        assert!(matches!(
            board.respond(
                &mut state,
                Request::Apply {
                    revision: edited,
                    edits: vec![label("Stale")]
                },
                false,
                &measure
            ),
            Reply::Error {
                code: ErrorCode::Conflict,
                ..
            }
        ));
        state.drawing.redo();
        assert_eq!(state.drawing.things().count(), 2);
        assert_eq!(
            human_label(&state),
            ("Reworded".into(), Some(rvec2(35., 10.)))
        );
    }

    #[test]
    fn agents_can_edit_inspect_and_restore_background_and_saved_locations() {
        let mut state = State::default();
        state.drawing.add_location_with_undo(Location::new(state.camera.target, state.camera.zoom));
        let mut board = Board::default();
        let list = || Request::Locations { offset: 0 };
        let Reply::Locations { revision, active_index: Some(0), .. } =
            board.respond(&mut state, list(), false, &measure)
        else { panic!("expected the current location") };
        let request = Request::Apply {
            revision,
            edits: serde_json::from_value(serde_json::json!([
                {"op":"rename_location","index":0,"name":"Sketch"},
                {"op":"add_location","at":[120,140],"zoom":2,"name":"Details"},
                {"op":"set_background","color":[240,242,246,255]}
            ])).unwrap(),
        };
        let Reply::Applied { revision: edited, .. } = board.respond(&mut state, request, false, &measure)
        else { panic!("board edit failed") };
        let Reply::Locations { locations, .. } = board.respond(&mut state, list(), false, &measure)
        else { panic!("expected saved locations") };
        assert_eq!(locations[0].location.name, "Sketch");
        assert_eq!(locations[1].index, 1);
        assert_eq!(locations[1].location.name, "Details");
        assert_eq!(locations[1].location.zoom, 2.);
        let inspect = |board: &mut Board, state: &mut State| {
            let request = Request::Query { since: None, scope: Scope::Overview, offset: 0 };
            let Reply::Board { context: Some(context), .. } = board.respond(state, request, false, &measure)
            else { panic!("expected board context") };
            context.background_rgba
        };
        assert_eq!(inspect(&mut board, &mut state), [240, 242, 246, 255]);
        assert!(matches!(board.respond(&mut state, Request::Undo { revision }, false, &measure),
            Reply::Error { code: ErrorCode::Conflict, .. }));
        let Reply::Applied { revision: undone, .. } = board.respond(
            &mut state, Request::Undo { revision: edited }, false, &measure)
        else { panic!("undo failed") };
        assert_eq!(inspect(&mut board, &mut state), [255; 4]);
        assert_eq!(state.drawing.locations.len(), 1);
        assert!(state.drawing.locations[0].name.is_empty());
        let redo = Request::Redo { revision: undone };
        assert!(matches!(board.respond(&mut state, redo, false, &measure), Reply::Applied { .. }));
        assert_eq!(state.drawing.locations.len(), 2);
        assert_eq!(state.drawing.locations[0].name, "Sketch");
    }

    #[test]
    fn agent_geometry_batches_resolve_groups_in_order_and_undo_as_one_edit() {
        let mut state = State::default();
        let mut board = Board::default();
        let apply = |revision, edits| Request::Apply {
            revision,
            edits: serde_json::from_value(edits).unwrap(),
        };
        let start = apply(0, serde_json::json!([
            {"op":"add_text","text":"A","at":[10,10]},
            {"op":"add_text","text":"B","at":[30,10]}
        ]));
        let Reply::Applied { revision, created } = board.respond(&mut state, start, false, &measure)
        else { panic!("labels not created") };
        let (a, b) = (&created[0], &created[1]);
        let group = serde_json::json!({"op":"group", "ids":[a,b]});
        let invalid = apply(revision, serde_json::json!([
            group, {"op":"delete","id":b}, {"op":"move","id":a,"by":[1,1]}
        ]));
        assert!(matches!(board.respond(&mut state, invalid, false, &measure),
            Reply::Error { code: ErrorCode::Invalid, .. }));
        assert_eq!(state.drawing.groups().count(), 0);
        assert_eq!(state.drawing.things().count(), 2);
        let transform = apply(revision, serde_json::json!([
            group,
            {"op":"resize","ids":[a,b],"anchor":[10,10],"scale":2},
            {"op":"duplicate","ids":[b],"by":[0,100]},
            {"op":"ungroup","ids":[a]},
            {"op":"move","id":b,"by":[5,0]}
        ]));
        let Reply::Applied { revision: edited, created: copies } = board.respond(&mut state, transform, false, &measure)
        else { panic!("geometry batch failed") };
        assert_eq!(edited, revision + 1);
        assert_eq!(copies.len(), 2);
        assert!(state.selected_things.is_empty());
        let inspect = |board: &mut Board, state: &mut State, ids: Vec<String>| {
            let query = Request::Query { since: None, scope: Scope::Ids(ids), offset: 0 };
            let Reply::Board { objects, .. } = board.respond(state, query, false, &measure)
            else { panic!("expected object details") };
            objects
        };
        let original = inspect(&mut board, &mut state, created.clone());
        let copied = inspect(&mut board, &mut state, copies.clone());
        let position_and_size = |object: &Object| match &object.details {
            Some(Details::Text { at: Some(at), size, .. }) => (*at, *size),
            _ => panic!("expected a positioned label"),
        };
        assert_eq!(position_and_size(&original[0]), ([10., 10.], 48));
        assert_eq!(position_and_size(&original[1]), ([55., 10.], 48));
        assert!(original.iter().all(|obj| obj.group.is_none()));
        assert_eq!(position_and_size(&copied[0]), ([10., 110.], 48));
        assert_eq!(position_and_size(&copied[1]), ([50., 110.], 48));
        assert!(copied[0].group.is_some() && copied[0].group == copied[1].group);
        assert_eq!(state.drawing.history_depths(), (2, 0));
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 2);
        let restored = inspect(&mut board, &mut state, created);
        assert_eq!(position_and_size(&restored[1]), ([30., 10.], 24));
        state.drawing.redo();
        assert_eq!(inspect(&mut board, &mut state, copies)[1].bounds, copied[1].bounds);
    }

    #[test]
    fn agents_can_import_an_image_and_create_shapes_and_inert_links() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image.png");
        image::DynamicImage::new_rgb8(12, 8).save(&path).unwrap();
        let mut state = State::default();
        state.camera.zoom = 2.;
        let mut board = Board::default();
        let request = Request::Apply {
            revision: 0,
            edits: serde_json::from_value(serde_json::json!([
                {"op":"add_image","at":[20,30],"path":path},
                {"op":"add_shape","shape":"box","from":[10,11],"to":[30,31],"width":2},
                {"op":"add_link","at":[90,100],"url":"https://example.com/"},
                {"op":"add_file","at":[90,110],"path":path}
            ])).unwrap(),
        };
        let Reply::Applied { created, .. } = board.respond(&mut state, request, false, &measure)
        else { panic!("creation failed") };
        assert!(board.pending_web_views.is_empty());
        // The image is embedded, not a link to the original file.
        std::fs::remove_file(&path).unwrap();
        let query = Request::Query { since: None, scope: Scope::Ids(created), offset: 0 };
        let Reply::Board { objects, .. } = board.respond(&mut state, query, false, &measure)
        else { panic!("objects not inspectable") };
        assert_eq!(objects[0].bounds, Some(Rectangle::new(20., 30., 6., 4.)));
        assert!(matches!(objects[0].details, Some(Details::Image { embedded_bytes }) if embedded_bytes > 0));
        assert!(matches!(&objects[1].details, Some(Details::Stroke { points, width: 2., straight: true, .. })
            if points == &[[10., 11.], [30., 11.], [30., 31.], [10., 31.], [10., 11.]]));
        assert!(matches!(objects[2].details, Some(Details::Card { .. })));
        assert!(matches!(objects[3].details, Some(Details::Card { .. })));
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 0);
    }

    #[test]
    fn a_resize_that_exceeds_world_limits_after_a_move_does_not_apply_either_edit() {
        let mut state = State::default();
        let mut board = Board::default();
        let create = Request::Apply { revision: 0, edits: vec![label("A")] };
        let Reply::Applied { revision, created } = board.respond(&mut state, create, false, &measure)
        else { panic!("label not created") };
        let invalid = Request::Apply {
            revision,
            edits: serde_json::from_value(serde_json::json!([
                {"op":"move","id":created[0],"by":[8_000_000,0]},
                {"op":"resize","ids":created,"anchor":[0,0],"scale":2}
            ])).unwrap(),
        };
        assert!(matches!(board.respond(&mut state, invalid, false, &measure),
            Reply::Error { code: ErrorCode::Invalid, .. }));
        assert_eq!(state.drawing.history_depths(), (1, 0));
        assert_eq!(state.drawing.things().next().unwrap().1.bounding_box(&measure).unwrap().min, rvec2(20., 30.));
    }

    #[test]
    fn agent_copying_a_browser_card_does_not_open_it() {
        let mut state = State::default();
        let mut board = Board::default();
        let request = |revision, edits| Request::Apply {
            revision,
            edits: serde_json::from_value(edits).unwrap(),
        };
        let add = request(0, serde_json::json!([
            {"op":"add_web_view","at":[0,0],"url":"https://example.com/"}
        ]));
        let Reply::Applied { revision, created } = board.respond(&mut state, add, false, &measure)
        else { panic!("web card not created") };
        assert_eq!(std::mem::take(&mut board.pending_web_views).len(), 1);
        let duplicate = request(revision, serde_json::json!([
            {"op":"duplicate","ids":created,"by":[800,0]}
        ]));
        assert!(matches!(board.respond(&mut state, duplicate, false, &measure),
            Reply::Applied { created, .. } if created.len() == 1));
        assert!(board.pending_web_views.is_empty());
    }

    #[test]
    fn an_agent_can_inspect_restyle_and_undo_a_label() {
        let mut state = State::default();
        let mut board = Board::default();
        let apply = |revision, edits| Request::Apply {
            revision,
            edits: serde_json::from_value(edits).unwrap(),
        };
        let create = apply(0, serde_json::json!([
            {"op":"add_text", "text":"Original", "at":[20,30], "font":"Pixel"}
        ]));
        let Reply::Applied { revision, created } = board.respond(&mut state, create, false, &measure)
        else {
            panic!("label creation failed")
        };
        let id = &created[0];
        let rename = serde_json::json!({"op":"set_text", "id":id, "text":"Renamed"});
        let invalid = apply(revision, serde_json::json!([
            rename, {"op":"set_text_style", "id":id, "font":"Missing Font"}
        ]));
        assert!(matches!(board.respond(&mut state, invalid, false, &measure),
            Reply::Error { code: ErrorCode::Invalid, .. }));
        assert_eq!(state.drawing.history_depths(), (1, 0));
        let valid = apply(revision, serde_json::json!([
            rename, {"op":"set_text_style", "id":id, "font":"Plex Serif", "size":36, "color":[1,2,3,255]}
        ]));
        assert!(matches!(board.respond(&mut state, valid, false, &measure), Reply::Applied { .. }));
        let inspect = |board: &mut Board, state: &mut State| {
            let request = Request::Query { since: None, scope: Scope::Ids(created.clone()), offset: 0 };
            let Reply::Board { mut objects, .. } = board.respond(state, request, false, &measure)
            else {
                panic!("expected label details")
            };
            objects.remove(0)
        };
        let edited = inspect(&mut board, &mut state);
        assert_eq!(edited.text.as_deref(), Some("Renamed"));
        assert!(matches!(edited.details, Some(Details::Text { at: Some([20., 30.]), size: 36,
            ref font, rgba: [1, 2, 3, 255], .. }) if font == "Plex Serif"));
        assert!(state.selected_things.is_empty());
        state.drawing.undo();
        let restored = inspect(&mut board, &mut state);
        assert_eq!(restored.text.as_deref(), Some("Original"));
        assert!(matches!(restored.details, Some(Details::Text { size: 24, ref font, .. }) if font == "Pixel"));
    }

    #[test]
    fn inspected_pixel_label_bounds_match_canvas_selection_after_an_agent_edit() {
        let mut state = State::default();
        state.font = crate::document::Typeface::Pixel;
        Canvas::default().paste(&mut state, rvec2(10., 20.), Paste::Text("Before".into()));
        let key = state.selected_things[0];
        let mut board = Board::default();
        let id = board.id(key);
        let measure = |text: &Text| match text.content.as_str() {
            "Before" => rvec2(32., 12.),
            "First\nSecond" => rvec2(36., 26.),
            _ => panic!("unexpected label"),
        };
        let query = || Request::Query {
            since: None,
            scope: Scope::Ids(vec![id.clone()]),
            offset: 0,
        };
        let Reply::Board { revision, .. } = board.respond(&mut state, query(), false, &measure)
        else {
            panic!("label not inspectable")
        };
        let request = Request::Apply {
            revision,
            edits: vec![Edit::SetText {
                id: id.clone(),
                text: "First\nSecond".into(),
                markdown: None,
            }],
        };
        assert!(matches!(
            board.respond(&mut state, request, false, &measure),
            Reply::Applied { .. }
        ));
        let Reply::Board { objects, .. } = board.respond(&mut state, query(), false, &measure)
        else {
            panic!("edited label not inspectable")
        };
        let bounds = Rectangle::new(10., 20., 36., 26.);
        assert_eq!(objects[0].bounds, Some(bounds));
        assert_eq!(selection_bounds(&state, &measure)[0].rect(), bounds);
        assert!(thing_at(&state, rvec2(45., 45.), &measure).is_some());
        assert!(thing_at(&state, rvec2(47., 45.), &measure).is_none());

        state.drawing.undo();
        let Reply::Board { objects, .. } = board.respond(&mut state, query(), false, &measure)
        else {
            panic!("restored label not inspectable")
        };
        assert_eq!(objects[0].bounds, Some(Rectangle::new(10., 20., 32., 12.)));
    }

    #[test]
    fn invalid_or_busy_patches_are_atomic_and_old_document_ids_cannot_edit_a_new_drawing() {
        let mut board = Board::default();
        let mut state = State::default();
        let reply = board.respond(
            &mut state,
            Request::Apply {
                revision: 0,
                edits: vec![label("Valid"), Edit::Delete { id: "bogus".into() }],
            },
            false,
            &measure,
        );
        assert!(matches!(
            reply,
            Reply::Error {
                revision: Some(0),
                code: ErrorCode::Invalid,
                ..
            }
        ));
        assert_eq!(state.drawing.things().count(), 0);
        assert!(matches!(
            board.respond(
                &mut state,
                Request::Apply {
                    revision: 0,
                    edits: vec![label("Busy")]
                },
                true,
                &measure
            ),
            Reply::Error {
                code: ErrorCode::Busy,
                ..
            }
        ));
        assert_eq!(state.drawing.history_depths(), (0, 0));
        let first = match board.respond(
            &mut state,
            Request::Apply {
                revision: 0,
                edits: vec![label("Old board")],
            },
            false,
            &measure,
        ) {
            Reply::Applied { created, .. } => created[0].clone(),
            reply => panic!("{reply:?}"),
        };
        board.replaced();
        state = State::default();
        let reply = board.respond(
            &mut state,
            Request::Apply {
                revision: 2,
                edits: vec![label("New board")],
            },
            false,
            &measure,
        );
        assert!(matches!(reply, Reply::Applied { revision: 3, .. }));
        let reply = board.respond(
            &mut state,
            Request::Apply {
                revision: 3,
                edits: vec![Edit::Delete { id: first }],
            },
            false,
            &measure,
        );
        assert!(matches!(
            reply,
            Reply::Error {
                code: ErrorCode::Invalid,
                ..
            }
        ));
        assert_eq!(state.drawing.things().count(), 1);
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn local_socket_round_trip_reads_applies_and_watches_without_a_window() {
        use std::{thread, time::Duration};
        #[cfg(unix)]
        use std::os::unix::fs::PermissionsExt;

        let mut live = LiveBoard::start().unwrap();
        let endpoint = live.endpoint().to_owned();
        #[cfg(unix)]
        assert_eq!(
            std::fs::metadata(endpoint.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let mut state = State::default();
        thread::scope(|scope| {
            let client = scope.spawn(|| {
                assert!(matches!(
                    request(&endpoint, &Request::Inspect { since: None }).unwrap(),
                    Reply::Board { revision: 0, .. }
                ));
                assert!(matches!(
                    request(
                        &endpoint,
                        &Request::Apply {
                            revision: 0,
                            edits: vec![label("From terminal")]
                        }
                    )
                    .unwrap(),
                    Reply::Applied { revision: 1, .. }
                ));
                assert!(matches!(
                    request(&endpoint, &Request::Inspect { since: Some(1) }).unwrap(),
                    Reply::Unchanged { revision: 1 }
                ));
                let Reply::Board { objects, .. } =
                    request(&endpoint, &Request::Inspect { since: Some(0) }).unwrap()
                else {
                    panic!("missing update")
                };
                assert_eq!(objects[0].text.as_deref(), Some("From terminal"));
            });
            let deadline = Instant::now() + Duration::from_secs(4);
            while !client.is_finished() && Instant::now() < deadline {
                live.poll(&mut state, false, &measure, &mut crate::media::Media::default());
                thread::sleep(Duration::from_millis(5));
            }
            client.join().unwrap();
        });
        assert_eq!(state.drawing.things().count(), 1);
        drop(live);
        assert!(!endpoint.exists());
    }
}
