//! A local agent can inspect the open drawing and submit a revision-checked batch.
//! The transport never owns the document: all reads and edits run on the canvas thread.
mod socket;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    path::Path,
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
    document::{Point, Renderable, Stroke, Text, TextColor, TextSize, Thing, ThingKey, Typeface},
    drawing::BoardEdit,
    state::State,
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
    AddText {
        at: [f32; 2],
        text: String,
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
    },
    SetText {
        id: String,
        text: String,
    },
    SetTextStyle {
        id: String,
        size: Option<u32>,
        color: Option<[u8; 4]>,
        font: Option<String>,
    },
    SetMetadata {
        metadata: Box<BoardMetadata>,
    },
    Move {
        id: String,
        by: [f32; 2],
    },
    Delete {
        id: String,
    },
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
    ReloadRequested {
        revision: u64,
        id: String,
    },
    Applied {
        revision: u64,
        created: Vec<String>,
    },
    Error {
        revision: Option<u64>,
        code: ErrorCode,
        message: String,
    },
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
    pub bounds: Option<Rectangle>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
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
            Request::Apply { revision, .. } | Request::ReloadHtml { revision, .. }
                if revision != self.revision => Reply::error(
                Some(self.revision),
                ErrorCode::Conflict,
                format!(
                    "expected revision {revision}, but the board is at {}; inspect again",
                    self.revision
                ),
            ),
            Request::ReloadHtml { revision, id } => {
                match self.key(state, &id).and_then(|key| {
                    media.reload_html_card(state, key).map_err(str::to_owned)
                }) {
                    Ok(()) => Reply::ReloadRequested { revision, id },
                    Err(message) => Reply::error(Some(revision), ErrorCode::Invalid, message),
                }
            }
            Request::Apply { edits, .. } => match self.prepare(state, edits) {
                Ok(edits) => {
                    let created = state.drawing.commit_batch(edits);
                    // Queue remote views only after the entire batch commits. Local scripts
                    // require explicit activation and consent in the UI.
                    self.pending_web_views.extend(created.iter().copied().filter(|&key| {
                        matches!(state.card_target(key), Some(crate::card::CardTarget::Web(_)))
                    }));
                    // Do not take over the user's selection or active tool. Just
                    // remove selected objects that no longer exist on the board.
                    if state
                        .selected_things
                        .iter()
                        .any(|&key| state.drawing.thing(key).is_none())
                    {
                        state.select(
                            state
                                .selected_things
                                .iter()
                                .copied()
                                .filter(|&key| state.drawing.thing(key).is_some())
                                .collect(),
                        );
                    }
                    self.observe(state);
                    Reply::Applied {
                        revision: self.revision,
                        created: created.into_iter().map(|key| self.id(key)).collect(),
                    }
                }
                Err(message) => Reply::error(Some(self.revision), ErrorCode::Invalid, message),
            },
        }
    }

    fn prepare(&self, state: &State, edits: Vec<Edit>) -> Result<Vec<BoardEdit>, String> {
        if edits.is_empty() || edits.len() > MAX_EDITS {
            return Err(format!("send between 1 and {MAX_EDITS} edits"));
        }
        let mut deleted = HashSet::new();
        if edits.iter().filter(|e| matches!(e, Edit::AddWebView { .. })).count() > 8 {
            return Err("send at most 8 web views per batch".into());
        }
        let mut prepared = Vec::with_capacity(edits.len());
        for (index, edit) in edits.into_iter().enumerate() {
            let key = |id: &str| {
                let key = self.key(state, id)?;
                if deleted.contains(&key) {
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
            let item = match edit {
                Edit::AddWebView { at, url } => add_web_view(state, at, url),
                Edit::AddHtmlFile { at, path } => {
                    use crate::card::{resolve_html, CardTarget};
                    check_text(&path).and_then(|()| {
                        let path = std::path::PathBuf::from(path);
                        resolve_html(&path)?;
                        let card = crate::canvas::card_at(
                            state,
                            check_vector(at)?,
                            CardTarget::File(path),
                        );
                        Ok(BoardEdit::Add(Thing {
                            kind: Renderable::Card(card),
                        }))
                    })
                },
                Edit::AddText {
                    at,
                    text,
                    size,
                    color,
                    font,
                } => add_text(at, text, size, color, font.as_deref()),
                Edit::AddStroke {
                    points,
                    width,
                    color,
                } => add_stroke(points, width, color),
                Edit::SetText { id, text } => text_key(&id).and_then(|key| {
                    check_text(&text)?;
                    Ok(BoardEdit::SetText(key, text))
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
                Edit::Move { id, by } => key(&id).and_then(|key| {
                    Ok(BoardEdit::Move(
                        state.drawing.expand_selection(vec![key]),
                        check_vector(by)?,
                    ))
                }),
                Edit::Delete { id } => {
                    key(&id).map(|key| BoardEdit::Delete(state.drawing.expand_selection(vec![key])))
                }
            }
            .map_err(|error| format!("edit {}: {error}", index + 1))?;
            if let BoardEdit::Delete(keys) = &item {
                deleted.extend(keys.iter().copied());
            }
            prepared.push(item);
        }
        Ok(prepared)
    }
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

fn add_web_view(state: &State, at: [f32; 2], url: String) -> Result<BoardEdit, String> {
    use crate::card::CardTarget;
    check_text(&url)?;
    let parsed = CardTarget::web_url(&url)
        .ok_or("web views require an absolute HTTP(S) URL")?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("web view URLs must not contain credentials".into());
    }
    let card = crate::canvas::preview_at(state, check_vector(at)?, CardTarget::Web(url));
    Ok(BoardEdit::Add(Thing { kind: Renderable::Card(card) }))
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
) -> Result<BoardEdit, String> {
    check_text(&text)?;
    Ok(BoardEdit::Add(Thing {
        kind: Renderable::Text(Text {
            content: text,
            position: Some(check_vector(at)?),
            size: check_text_size(size.unwrap_or(24))?,
            color: TextColor(ink(color)),
            font: font.map(check_font).transpose()?.unwrap_or_default(),
            scale: 1.,
        }),
    }))
}

fn add_stroke(
    points: Vec<[f32; 2]>,
    width: Option<f32>,
    color: Option<[u8; 4]>,
) -> Result<BoardEdit, String> {
    let width = width.unwrap_or(3.);
    if !(0.1..=1024.).contains(&width) {
        return Err("stroke width must be between 0.1 and 1024 world units".into());
    }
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
            straight: true,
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

    pub fn prompt_context(
        &self,
        state: &State,
        pointer: Vector2,
        measure: &impl Fn(&Text) -> Vector2,
    ) -> serde_json::Value {
        let view = viewport(state.camera);
        let selected: Vec<_> = state
            .selected_things
            .iter()
            .map(|&k| self.board.id(k))
            .collect();
        let under_pointer: Vec<_> = state
            .drawing
            .things()
            .filter_map(|(key, thing)| {
                let bounds = thing.bounding_box(measure)?.rect();
                bounds
                    .check_collision_point_rec(pointer)
                    .then(|| self.board.id(key))
            })
            .take(16)
            .collect();
        let nearby: Vec<_> = state
            .drawing
            .locations
            .iter()
            .filter(|p| {
                view.bounds
                    .check_collision_point_rec(Vector2::new(p.x, p.y))
            })
            .take(32)
            .collect();
        let prototypes: Vec<_> = state.drawing.things().filter_map(|(key, thing)| {
            let Renderable::Card(card) = &thing.kind else { return None };
            card.target.html_path()?;
            intersects(card.rect, view.bounds).then(|| self.board.id(key))
        }).take(16).collect();
        let current_location = state.current_location().map(|i| &state.drawing.locations[i]);
        serde_json::json!({"viewport":view,"pointer_world":[pointer.x,pointer.y],"bounds_at_pointer":under_pointer,"selection":selected,"current_location":current_location,"visible_locations":nearby,"visible_html_cards":prototypes})
    }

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
            size: None,
            color: None,
            font: None,
        }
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
        let context = live.prompt_context(&state, Vector2::zero(), &measure);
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
