//! A local agent can inspect the open drawing and submit a revision-checked batch.
//! The transport never owns the document: all reads and edits run on the canvas thread.
mod socket;

use std::{
    collections::{HashMap, HashSet},
    io,
    path::Path,
    time::Instant,
};

use raylib::{
    color::Color,
    math::{rvec2, Rectangle, Vector2},
};
use serde::{Deserialize, Serialize};
use slotmap::{Key, KeyData};

use crate::{
    document::{Point, Renderable, Stroke, Text, TextColor, TextSize, Thing, ThingKey},
    drawing::BoardEdit,
    state::State,
};

pub(crate) const MAX_REQUEST: usize = 64 * 1024;
const MAX_REPLY: usize = 8 * 1024 * 1024;
const MAX_EDITS: usize = 128;

#[derive(Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    Inspect { since: Option<u64> },
    Apply { revision: u64, edits: Vec<Edit> },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Edit {
    AddText {
        at: [f32; 2],
        text: String,
        #[serde(default)]
        size: Option<u32>,
        #[serde(default)]
        color: Option<[u8; 4]>,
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
    },
    Unchanged {
        revision: u64,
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
}

#[derive(Debug, Serialize, Deserialize)]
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
}

#[derive(PartialEq)]
struct Observation {
    drawing_revision: u64,
    background: Color,
    locations: usize,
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
            selection: state.selected_things.clone(),
        });
    }

    fn replaced(&mut self) {
        self.revision += 1;
        self.document += 1;
        self.observed = None;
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
        }
    }

    fn respond(
        &mut self,
        state: &mut State,
        request: Request,
        busy: bool,
        measure: &impl Fn(&Text) -> Vector2,
    ) -> Reply {
        self.observe(state);
        if busy {
            return Reply::error(Some(self.revision), ErrorCode::Busy, "board has an active gesture, text draft, recording or replay; retry after it finishes");
        }
        match request {
            Request::Inspect { since: Some(seen) } if seen == self.revision => Reply::Unchanged {
                revision: self.revision,
            },
            Request::Inspect { .. } => self.inspect(state, measure),
            Request::Apply { revision, .. } if revision != self.revision => Reply::error(
                Some(self.revision),
                ErrorCode::Conflict,
                format!(
                    "expected revision {revision}, but the board is at {}; inspect again",
                    self.revision
                ),
            ),
            Request::Apply { edits, .. } => match self.prepare(state, edits) {
                Ok(edits) => {
                    let created = state.drawing.commit_batch(edits);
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
            let item = match edit {
                Edit::AddText {
                    at,
                    text,
                    size,
                    color,
                } => add_text(at, text, size, color),
                Edit::AddStroke {
                    points,
                    width,
                    color,
                } => add_stroke(points, width, color),
                Edit::SetText { id, text } => key(&id).and_then(|key| {
                    if !matches!(
                        state.drawing.thing(key).map(|thing| &thing.kind),
                        Some(Renderable::Text(_))
                    ) {
                        return Err(format!("object {id:?} is not text"));
                    }
                    check_text(&text)?;
                    Ok(BoardEdit::SetText(key, text))
                }),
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

fn add_text(
    at: [f32; 2],
    text: String,
    size: Option<u32>,
    color: Option<[u8; 4]>,
) -> Result<BoardEdit, String> {
    check_text(&text)?;
    let size = size.unwrap_or(24);
    if !(10..=512).contains(&size) {
        return Err("font size must be between 10 and 512".into());
    }
    Ok(BoardEdit::Add(Thing {
        kind: Renderable::Text(Text {
            content: text,
            position: Some(check_vector(at)?),
            size: TextSize(size),
            color: TextColor(ink(color)),
            font: crate::document::Typeface::Plex,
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
            observed: None,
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

    pub fn replaced_drawing(&mut self) {
        self.board.replaced();
    }

    pub fn poll(&mut self, state: &mut State, busy: bool, measure: &impl Fn(&Text) -> Vector2) {
        self.board.observe(state);
        for _ in 0..8 {
            match &self.transport {
                Transport::Socket(socket) => {
                    let Some(exchange) = socket.next() else { break };
                    if Instant::now() <= exchange.deadline {
                        let reply = self.board.respond(state, exchange.request, busy, measure);
                        let _ = exchange.reply.send(reply);
                    }
                }
                #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
                Transport::Host(host) => {
                    use crate::reload_abi::{NEXT_BOARD_REQUEST, REPLY_TO_BOARD};
                    let request = host.request(NEXT_BOARD_REQUEST, &[]);
                    if request.is_empty() { break; }
                    let reply = match serde_json::from_slice(&request) {
                        Ok(request) => self.board.respond(state, request, busy, measure),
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
    use crate::canvas::{Canvas, Paste};

    fn measure(_: &Text) -> Vector2 {
        rvec2(20., 12.)
    }

    fn label(text: &str) -> Edit {
        Edit::AddText {
            at: [20., 30.],
            text: text.into(),
            size: None,
            color: None,
        }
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

    #[cfg(unix)]
    #[test]
    fn local_socket_round_trip_reads_applies_and_watches_without_a_window() {
        use std::{os::unix::fs::PermissionsExt, thread, time::Duration};

        let mut live = LiveBoard::start().unwrap();
        let endpoint = live.endpoint().to_owned();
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
                live.poll(&mut state, false, &measure);
                thread::sleep(Duration::from_millis(5));
            }
            client.join().unwrap();
        });
        assert_eq!(state.drawing.things().count(), 1);
        drop(live);
        assert!(!endpoint.exists());
    }
}
