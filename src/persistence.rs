use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Seek, SeekFrom, Write},
    path::Path,
};

use crate::geometry::Camera2D;
use raylib::math::Vector2;
use serde::{Deserialize, Serialize};
use slotmap::{SecondaryMap, SlotMap};

use crate::{
    document::{Action, TextColor, TextSize, Thing, ThingKey},
    drawing::{BackgroundColor, Drawing, DrawingDelta},
    state::{ForegroundColor, OpenedDrawing, State},
};

// Version 2 added cards, 3 added edit batches, and 4 adds undoable board metadata.
// Version 5 added undoable background and locations, and 6 stores branches and optional journal records.
// Version 7 adds per-object stacking ranks and undoable layer edits.
// Version 8 adds favourite locations and their history actions.
// Version 9 adds Markdown text and undoable stroke colour.
const VERSION: u32 = 9;
const JOURNAL_VERSION: u32 = 6;
const CHECKPOINT_AFTER: usize = 1024;

#[derive(Deserialize, Serialize)]
struct DrawingFile<D> {
    version: u32,
    drawing: D,
    view: SavedView,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct SavedView {
    #[serde(default = "crate::document::legacy_pixel_font")]
    font: crate::document::Typeface,
    target: Vector2,
    rotation: f32,
    zoom: f32,
    foreground_color: ForegroundColor,
    text_size: TextSize,
    text_color: TextColor,
}

impl SavedView {
    fn open(self, drawing: Drawing) -> OpenedDrawing {
        OpenedDrawing {
            drawing,
            font: self.font,
            camera: Camera2D {
                target: self.target,
                zoom: self.zoom,
                rotation: self.rotation,
                ..Camera2D::default()
            },
            foreground_color: self.foreground_color,
            text_size: self.text_size,
            text_color: self.text_color,
        }
    }
}

#[derive(Deserialize)]
struct LegacyFile {
    things: SlotMap<ThingKey, Thing>,
    things_graveyard: SlotMap<ThingKey, Thing>,
    undo_actions: Vec<Action>,
    redo_actions: Vec<Action>,
    #[serde(default)]
    removed_thing_keys: SecondaryMap<ThingKey, ThingKey>,
    #[serde(default)]
    background_color: BackgroundColor,
    #[serde(default)]
    locations: Vec<crate::document::Location>,
    #[serde(with = "LegacyCamera", default)]
    camera: Camera2D,
    #[serde(default)]
    foreground_color: ForegroundColor,
    #[serde(default)]
    text_size: TextSize,
    #[serde(default)]
    text_color: TextColor,
}

#[derive(Deserialize)]
#[serde(remote = "Camera2D")]
struct LegacyCamera {
    offset: Vector2,
    target: Vector2,
    rotation: f32,
    zoom: f32,
}

impl LegacyFile {
    fn migrate(self) -> OpenedDrawing {
        let mut drawing = Drawing::default();
        drawing.background_color = self.background_color;
        drawing.locations = self.locations;
        let mut live_keys: HashMap<_, _> = self
            .things
            .into_iter()
            .map(|(old, thing)| (old, drawing.import_legacy_thing(thing, true)))
            .collect();
        let grave_keys: HashMap<_, _> = self
            .things_graveyard
            .into_iter()
            .map(|(old, thing)| (old, drawing.import_legacy_thing(thing, false)))
            .collect();
        for (&removed, &current) in &grave_keys {
            if let Some(&previous_live) = self.removed_thing_keys.get(removed) {
                live_keys.entry(previous_live).or_insert(current);
            }
        }

        // Add/Remove actions used opposite slot maps depending on the stack.
        // Move/Resize always used live keys. Old files lacking key metadata can
        // restore erased objects, but cannot map edits to an unknown old key.
        let migrate_action = |action, redo| match action {
            Action::AddThing(key) => (if redo { &grave_keys } else { &live_keys })
                .get(&key)
                .copied()
                .map(Action::AddThing),
            Action::RemoveThing(key) => (if redo { &live_keys } else { &grave_keys })
                .get(&key)
                .copied()
                .map(Action::RemoveThing),
            Action::MoveThings(mut keys, delta) => {
                keys.retain_mut(|key| remap(key, &live_keys));
                (!keys.is_empty()).then_some(Action::MoveThings(keys, delta))
            }
            // These actions were introduced after the legacy format.
            Action::EditText { .. }
            | Action::StrokeColor { .. }
            | Action::TranslateThings(..)
            | Action::BoardMetadata { .. }
            | Action::BoardBackground { .. }
            | Action::AddLocation { .. }
            | Action::RenameLocation { .. }
            | Action::SetLocationFavourite { .. }
            | Action::Batch(_)
            | Action::AddGroup(_)
            | Action::RemoveGroup(_)
            | Action::ChangeGroups { .. }
            | Action::Restack(_) => None,
            Action::ResizeThings(mut changes) => {
                changes.retain_mut(|change| remap(&mut change.key, &live_keys));
                (!changes.is_empty()).then_some(Action::ResizeThings(changes))
            }
        };
        drawing.import_history(
            self.undo_actions
                .into_iter()
                .filter_map(|action| migrate_action(action, false))
                .collect(),
            self.redo_actions
                .into_iter()
                .filter_map(|action| migrate_action(action, true))
                .collect(),
        );
        OpenedDrawing {
            drawing,
            camera: self.camera,
            font: crate::document::legacy_pixel_font(),
            foreground_color: self.foreground_color,
            text_size: self.text_size,
            text_color: self.text_color,
        }
    }
}

fn remap(key: &mut ThingKey, keys: &HashMap<ThingKey, ThingKey>) -> bool {
    if let Some(&mapped) = keys.get(key) {
        *key = mapped;
        true
    } else {
        false
    }
}

fn capture(state: &State) -> DrawingFile<&Drawing> {
    DrawingFile {
        version: VERSION,
        drawing: &state.drawing,
        view: SavedView {
            font: state.font,
            target: state.camera.target,
            rotation: state.camera.rotation,
            zoom: state.camera.zoom,
            foreground_color: state.foreground_color,
            text_size: state.text_size,
            text_color: state.text_color,
        },
    }
}

pub fn save(state: &State, path: &Path) -> io::Result<()> {
    write_drawing(path, &capture(state))
}

fn write_drawing(path: &Path, file: &DrawingFile<impl Serialize>) -> io::Result<()> {
    atomic_write(path, |out| {
        serde_json::to_writer(&mut *out, file)?;
        out.write_all(b"\n")
    })
}

/// The trusted prefix of a journal. A final line without a newline was never committed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Log {
    end: u64,
    records: usize,
}

impl Log {
    pub fn fresh(path: &Path) -> io::Result<Self> {
        Ok(Self {
            end: path.metadata()?.len(),
            records: 0,
        })
    }

    pub fn should_compact(self) -> bool {
        self.records >= CHECKPOINT_AFTER
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct SaveDelta {
    drawing: DrawingDelta,
    view: SavedView,
}

pub(crate) enum SaveJob {
    Checkpoint {
        drawing: Box<Drawing>,
        view: SavedView,
    },
    Append(Log, Box<SaveDelta>),
}

impl SaveJob {
    pub(crate) fn capture(state: &mut State, append: Option<(Log, usize, bool)>) -> Self {
        let view = capture(state).view;
        match append {
            Some((log, start, locations_changed)) => Self::Append(
                log,
                Box::new(SaveDelta {
                    drawing: state.drawing.capture_delta(start, locations_changed),
                    view,
                }),
            ),
            None => {
                state.drawing.clear_journal_changes();
                Self::Checkpoint {
                    drawing: Box::new(state.drawing.checkpoint_copy()),
                    view,
                }
            }
        }
    }

    pub(crate) fn write(self, path: &Path) -> io::Result<Log> {
        match self {
            Self::Checkpoint { drawing, view } => {
                write_drawing(
                    path,
                    &DrawingFile {
                        version: VERSION,
                        drawing,
                        view,
                    },
                )?;
                Log::fresh(path)
            }
            Self::Append(log, delta) => {
                let mut file = OpenOptions::new().write(true).open(path)?;
                let len = file.metadata()?.len();
                if len < log.end {
                    return Err(invalid_data("autosave journal was shortened"));
                }
                if len > log.end {
                    file.set_len(log.end)?;
                }
                file.seek(SeekFrom::Start(log.end))?;
                let mut out = BufWriter::new(&mut file);
                serde_json::to_writer(&mut out, &delta)?;
                out.write_all(b"\n")?;
                out.flush()?;
                drop(out);
                file.sync_all()?;
                Ok(Log {
                    end: file.stream_position()?,
                    records: log.records + 1,
                })
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct ReloadFile<D, S> {
    board: DrawingFile<D>,
    session: S,
}

pub(crate) fn save_reload<S: Serialize>(state: &State, session: S, path: &Path) -> io::Result<()> {
    let file = ReloadFile {
        board: capture(state),
        session,
    };
    atomic_write(path, |out| Ok(serde_json::to_writer(out, &file)?))
}

pub(crate) fn load_reload<S: serde::de::DeserializeOwned>(
    path: &Path,
) -> io::Result<(OpenedDrawing, S)> {
    let mut file: ReloadFile<Drawing, S> =
        serde_json::from_reader(BufReader::new(File::open(path)?))?;
    if file.board.version != VERSION || !file.board.drawing.prepare_history() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "incompatible dev reload drawing format",
        ));
    }
    Ok((file.board.view.open(file.board.drawing), file.session))
}

pub(crate) fn atomic_write(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let directory = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    let mut writer = io::BufWriter::new(temporary.as_file_mut());
    write(&mut writer)?;
    writer.flush()?;
    drop(writer);
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|err| err.error)?;
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Ok(())
}

pub fn load(path: &Path) -> io::Result<OpenedDrawing> {
    Ok(load_with_log(path)?.0)
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(crate) fn load_with_log(path: &Path) -> io::Result<(OpenedDrawing, Option<Log>)> {
    let mut input = BufReader::new(File::open(path)?);
    // Our compact versioned files start with this field; deserialize their large
    // snapshots straight into Rust types. Still accept older and re-formatted JSON.
    if !input.fill_buf()?.starts_with(b"{\"version\":") {
        return Ok((decode(serde_json::from_reader(input)?)?, None));
    }
    let mut file = DrawingFile::<Drawing>::deserialize(
        &mut serde_json::Deserializer::from_reader(&mut input),
    )?;
    validate_file(&mut file)?;
    if file.version < JOURNAL_VERSION {
        serde_json::Deserializer::from_reader(&mut input).end()?;
        return Ok((file.view.open(file.drawing), None));
    }
    let mut line = Vec::new();
    input.read_until(b'\n', &mut line)?;
    if !line.iter().all(u8::is_ascii_whitespace) {
        return Err(invalid_data("unexpected data after drawing checkpoint"));
    }
    let mut log = line
        .ends_with(b"\n")
        .then(|| input.stream_position())
        .transpose()?
        .map(|end| Log { end, records: 0 });
    if let Some(log) = &mut log {
        loop {
            line.clear();
            input.read_until(b'\n', &mut line)?;
            if !line.ends_with(b"\n") {
                break;
            }
            let delta: SaveDelta = serde_json::from_slice(&line)?;
            if !file.drawing.apply_delta(delta.drawing) {
                return Err(invalid_data("invalid drawing journal record"));
            }
            file.view = delta.view;
            log.end += line.len() as u64;
            log.records += 1;
        }
    }
    if log.is_some_and(|log| log.records != 0) {
        if !file.drawing.history.valid() {
            return Err(invalid_data("invalid drawing history"));
        }
        file.drawing.history.rebuild_forks();
    }
    // Replay old journals, but checkpoint in the current format before appending.
    Ok((file.view.open(file.drawing), log.filter(|_| file.version == VERSION)))
}

fn validate_file(file: &mut DrawingFile<Drawing>) -> io::Result<()> {
    if !(1..=VERSION).contains(&file.version) {
        return Err(invalid_data(format!(
            "unsupported drawing format version {}",
            file.version
        )));
    }
    if !file.drawing.prepare_history() {
        return Err(invalid_data("invalid drawing history"));
    }
    Ok(())
}

fn decode(value: serde_json::Value) -> io::Result<OpenedDrawing> {
    if let Some(version) = value.get("version") {
        let version_number = version.as_u64();
        if !version_number.is_some_and(|version| (1..=u64::from(VERSION)).contains(&version)) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported drawing format version {version}"),
            ));
        }
        let mut file: DrawingFile<Drawing> = serde_json::from_value(value)?;
        validate_file(&mut file)?;
        Ok(file.view.open(file.drawing))
    } else {
        let file: LegacyFile = serde_json::from_value(value)?;
        Ok(file.migrate())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        document::{Point, Renderable, Stroke},
        state::{Mode, Tool},
        test_snapshot::StateSnapshot,
    };
    use crate::geometry::{rrect, rvec2};
    use raylib::color::Color;
    use serde_json::json;

    fn stroke(pos: Vector2) -> Thing {
        Thing {
            kind: Renderable::Stroke(Stroke {
                points: vec![Point { x: pos.x, y: pos.y }],
                color: Color::RED,
                brush_size: 12.0,
                straight: false,
            }),
        }
    }

    fn point(drawing: &Drawing, key: ThingKey) -> Vector2 {
        let Renderable::Stroke(stroke) = &drawing.thing(key).unwrap().kind else {
            panic!("expected stroke");
        };
        rvec2(stroke.points[0].x, stroke.points[0].y)
    }

    #[test]
    fn unscaled_objects_and_bookmarks_keep_their_old_geometry() {
        let location: crate::document::Location =
            serde_json::from_value(json!({"x":12,"y":34})).unwrap();
        assert_eq!(location.zoom, 1.);
        let label: crate::document::Text =
            serde_json::from_value(json!({"content":"before zoom", "position":{"x":8,"y":16}}))
                .unwrap();
        assert_eq!(label.scale, 1.);
        assert!(!label.markdown);
    }

    #[test]
    fn markdown_and_stroke_colour_survive_journal_reopen_and_undo() {
        use crate::drawing::BoardEdit;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("style.draw");
        let mut state = State::default();
        let ink = state.drawing.add_thing_with_undo(stroke(rvec2(1, 2)));
        let text = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Text(serde_json::from_value(json!({"content":"Title", "position":{"x":8,"y":16}})).unwrap()),
        });
        let start = state.drawing.history.len();
        let log = SaveJob::capture(&mut state, None).write(&path).unwrap();
        state.drawing.commit_batch(vec![BoardEdit::SetText(text, "# Title".into(), Some(true)), BoardEdit::SetColor(ink, Color::BLUE)]);
        SaveJob::capture(&mut state, Some((log, start, false))).write(&path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;
        let assert_styles = |drawing: &Drawing, markdown, color| {
            assert!(matches!(&drawing.thing(text).unwrap().kind, Renderable::Text(t) if t.markdown == markdown));
            assert_eq!(drawing.thing(ink).unwrap().editable_color(), Some(color));
        };
        assert_styles(&drawing, true, Color::BLUE);
        drawing.undo();
        assert_styles(&drawing, false, Color::RED);
        drawing.redo();
        assert_styles(&drawing, true, Color::BLUE);
    }

    #[test]
    fn text_face_and_default_face_round_trip_independently() {
        use crate::document::{Text, Typeface};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fonts.draw");
        let mut state = State {
            font: Typeface::PlexMono,
            ..State::default()
        };
        let key = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Text(Text {
                content: "Serif label".into(),
                markdown: false,
                position: Some(rvec2(10, 20)),
                size: TextSize(48),
                color: TextColor::default(),
                font: Typeface::PlexSerif,
                scale: 1.,
            }),
        });
        save(&state, &path).unwrap();
        let opened = load(&path).unwrap();
        assert_eq!(opened.font, Typeface::PlexMono);
        assert_eq!(opened.drawing.thing(key), state.drawing.thing(key));
    }

    #[test]
    fn version_five_imports_both_stacks_and_a_new_checkpoint_keeps_the_fork() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board.draw");
        let mut state = State::default();
        let a = state.drawing.add_thing_with_undo(stroke(rvec2(1., 0.)));
        let b = state.drawing.add_thing_with_undo(stroke(rvec2(2., 0.)));
        let c = state.drawing.add_thing_with_undo(stroke(rvec2(3., 0.)));
        state.drawing.undo();
        state.drawing.undo();
        let mut file = serde_json::to_value(capture(&state)).unwrap();
        file["version"] = json!(5);
        let drawing = file["drawing"].as_object_mut().unwrap();
        drawing.remove("history");
        drawing.insert("undo_actions".into(), json!([Action::AddThing(a)]));
        drawing.insert(
            "redo_actions".into(),
            json!([Action::AddThing(c), Action::AddThing(b)]),
        );
        std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).unwrap();
        state.open(load(&path).unwrap(), path.clone());
        assert_eq!(state.drawing.history_depths(), (1, 2));
        let d = state.drawing.add_thing_with_undo(stroke(rvec2(4., 0.)));
        let alt = state.drawing.history.current();
        let log = SaveJob::capture(&mut state, None).write(&path).unwrap();
        assert_eq!(log.records, 0);
        let mut drawing = load(&path).unwrap().drawing;
        assert_eq!(drawing.history.current(), alt);
        assert_eq!(
            drawing.things().map(|(key, _)| key).collect::<Vec<_>>(),
            [a, d]
        );
        assert!(drawing.restore_history(2));
        assert_eq!(
            drawing.things().map(|(key, _)| key).collect::<Vec<_>>(),
            [a, b]
        );
        drawing.redo();
        assert_eq!(
            drawing.things().map(|(key, _)| key).collect::<Vec<_>>(),
            [a, b, c]
        );
    }

    #[test]
    fn group_add_and_remove_remain_atomic_after_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("group.draw");
        let mut state = State::default();
        let keys = state
            .drawing
            .add_objects_with_undo(vec![stroke(rvec2(1, 2)), stroke(rvec2(3, 4))], Vec::new());
        state.drawing.remove_group_with_undo(keys.clone());
        save(&state, &path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;
        assert_eq!(drawing.history_counts(), (2, 0, 2));
        drawing.undo();
        assert_eq!(drawing.things().map(|(k, _)| k).collect::<Vec<_>>(), keys);
        drawing.undo();
        assert_eq!(drawing.things().count(), 0);
        drawing.redo();
        assert_eq!(drawing.things().count(), 2);
        drawing.redo();
        assert_eq!(drawing.things().count(), 0);
    }

    #[test]
    fn versioned_file_round_trips_history_and_keeps_the_original_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("document.draw");
        let mut state = State::default();
        let key = state.drawing.add_thing_with_undo(stroke(rvec2(2, 3)));
        state.drawing.move_things_with_undo(&[key], rvec2(5, 10));
        state.drawing.delete_strokes(vec![key]);
        save(&state, &path).unwrap();
        let mut loaded = State::default();
        loaded.open(load(&path).unwrap(), path.clone());
        assert_eq!(StateSnapshot::from(&state), StateSnapshot::from(&loaded));

        let drawing = &mut loaded.drawing;
        drawing.undo();
        assert_eq!(point(drawing, key), rvec2(7, 13));
        drawing.undo();
        assert_eq!(point(drawing, key), rvec2(2, 3));
        drawing.undo();
        assert!(drawing.thing(key).is_none());
        save(&loaded, &path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;
        drawing.redo();
        drawing.redo();
        assert_eq!(point(&drawing, key), rvec2(7, 13));
        drawing.redo();
        assert!(drawing.thing(key).is_none());
    }

    #[test]
    fn live_board_batches_keep_their_single_undo_step_after_save_and_open() {
        use crate::drawing::BoardEdit;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live.draw");
        let mut state = State::default();
        let human = state.drawing.add_thing_with_undo(stroke(rvec2(1, 2)));
        let agent = state.drawing.commit_batch(vec![
            BoardEdit::Move(vec![human], rvec2(5, 7)),
            BoardEdit::Add(stroke(rvec2(3, 4))),
        ]).created[0];
        save(&state, &path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;
        assert_eq!(drawing.history_depths(), (2, 0));
        assert_eq!(point(&drawing, human), rvec2(6, 9));
        drawing.undo();
        assert_eq!(point(&drawing, human), rvec2(1, 2));
        assert!(drawing.thing(agent).is_none());
        drawing.redo();
        assert_eq!(point(&drawing, human), rvec2(6, 9));
        assert_eq!(point(&drawing, agent), rvec2(3, 4));
    }

    #[test]
    fn linked_card_and_its_resize_history_survive_reopening() {
        use crate::card::{Card, CardTarget};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cards.draw");
        let target = CardTarget::File(dir.path().join("audio.wav"));
        let rect = rrect(10, 20, 260, 64);
        let mut state = State::default();
        let key = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Card(Card {
                rect,
                target: target.clone(),
            }),
        });
        let mut changes = state.drawing.capture_resize_changes(&[key]);
        state
            .drawing
            .preview_resize(&mut changes, rvec2(10, 20), 2.0);
        state.drawing.commit_resize_with_undo(changes);
        save(&state, &path).unwrap();

        let mut drawing = load(&path).unwrap().drawing;
        assert_eq!(drawing.thing(key), state.drawing.thing(key));
        drawing.undo();
        assert_eq!(
            drawing.thing(key).unwrap().kind,
            Renderable::Card(Card { rect, target })
        );
        drawing.redo();
        assert_eq!(drawing.thing(key), state.drawing.thing(key));
    }

    #[test]
    fn background_and_location_edits_keep_their_undo_history_after_open() {
        use crate::drawing::BoardEdit;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("appearance.draw");
        let mut state = State::default();
        let mut location = crate::document::Location::new(rvec2(10., 20.), 2.);
        location.name = "Detail".into();
        let color = raylib::color::Color::BLACK;
        state.drawing.commit_batch(vec![BoardEdit::AddLocation(location), BoardEdit::SetBackground(color)]);
        save(&state, &path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;
        assert_eq!(drawing.background_color.0, color);
        assert_eq!(drawing.locations[0].name, "Detail");
        drawing.undo();
        assert!(drawing.locations.is_empty());
        assert_eq!(drawing.background_color.0, raylib::color::Color::WHITE);
    }

    #[test]
    fn favourites_survive_checkpoints_journals_and_undo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("favourites.draw");
        let mut state = State::default();
        state.drawing.add_location_with_undo(crate::document::Location::new(rvec2(10, 20), 1.));
        let start = state.drawing.history.len();
        let log = SaveJob::capture(&mut state, None).write(&path).unwrap();
        assert!(!load(&path).unwrap().drawing.locations[0].favourite);
        state.drawing.toggle_location_favourite(0);
        SaveJob::capture(&mut state, Some((log, start, false))).write(&path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;
        assert!(drawing.locations[0].favourite);
        drawing.undo();
        assert!(!drawing.locations[0].favourite);
        drawing.redo();
        assert!(drawing.locations[0].favourite);
        save(&state, &path).unwrap();
        assert!(load(&path).unwrap().drawing.locations[0].favourite);
    }

    #[test]
    fn version_one_drawings_still_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.draw");
        let mut state = State::default();
        let key = state.drawing.add_thing_with_undo(stroke(rvec2(2, 3)));
        save(&state, &path).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_reader(File::open(path).unwrap()).unwrap();
        value["version"] = serde_json::json!(1);
        assert_eq!(point(&decode(value).unwrap().drawing, key), rvec2(2, 3));
    }

    #[test]
    fn layer_edits_survive_checkpoints_journals_and_history_previews() {
        use crate::drawing::LayerPlacement;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layers.draw");
        let mut state = State::default();
        let keys = [1, 2, 3, 4].map(|i| state.drawing.add_thing_with_undo(stroke(rvec2(i, 0))));
        let [a, b, c, d] = keys;
        state.drawing.group_with_undo(&[a, c]);
        let before = state.drawing.history.current();
        let start = state.drawing.history.len();
        let log = SaveJob::capture(&mut state, None).write(&path).unwrap();
        state.drawing.restack_with_undo(&[a], LayerPlacement::Forward);
        let order = |drawing: &Drawing| {
            let mut keys: Vec<_> = drawing.things().map(|(key, _)| key).collect();
            keys.sort_unstable_by_key(|&key| drawing.stacking_rank(key));
            keys
        };
        assert_eq!(order(&state.drawing), [b, d, a, c]);
        SaveJob::capture(&mut state, Some((log, start, false))).write(&path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;
        assert_eq!(order(&drawing), [b, d, a, c]);
        assert_eq!(order(&drawing.preview_history(before).unwrap()), keys);
        drawing.undo();
        assert_eq!(order(&drawing), keys);
        drawing.redo();
        assert_eq!(order(&drawing), [b, d, a, c]);
        save(&state, &path).unwrap();
        assert_eq!(order(&load(&path).unwrap().drawing), [b, d, a, c]);
    }

    #[test]
    fn pre_layering_journal_keeps_original_paint_order() {
        use crate::document::CanvasImage;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old-journal.draw");
        let mut state = State::default();
        let ink = state.drawing.import_legacy_thing(stroke(rvec2(10, 20)), true);
        let log = SaveJob::capture(&mut state, None).write(&path).unwrap();
        // Emulate the object serialization used by v6, including a journal addition.
        let checkpoint = std::fs::read_to_string(&path).unwrap()
            .replacen(&format!("{{\"version\":{VERSION}"), "{\"version\":6", 1);
        std::fs::write(&path, checkpoint).unwrap();
        let image = state.drawing.import_legacy_thing(Thing {
            kind: Renderable::Image(CanvasImage { rect: rrect(0, 0, 30, 30), png_data: Default::default() }),
        }, true);
        SaveJob::capture(&mut state, Some((log, 0, false))).write(&path).unwrap();
        let (opened, log) = load_with_log(&path).unwrap();
        assert!(log.is_none()); // Must checkpoint before the next append.
        assert!(opened.drawing.stacking_rank(image) < opened.drawing.stacking_rank(ink));
    }

    #[test]
    fn grouping_and_ungrouping_survive_save_with_undo_and_redo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("groups.draw");
        let mut state = State::default();
        let keys = state
            .drawing
            .add_objects_with_undo(vec![stroke(rvec2(1, 2)), stroke(rvec2(3, 4))], Vec::new());
        state.drawing.group_with_undo(&keys);
        state.drawing.ungroup_with_undo(&keys);
        state.drawing.undo();
        save(&state, &path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;

        let select_first = |drawing: &Drawing| drawing.expand_selection(vec![keys[0]]);
        assert_eq!(select_first(&drawing), keys);
        drawing.redo();
        assert_eq!(select_first(&drawing), [keys[0]]);
        drawing.undo();
        assert_eq!(select_first(&drawing), keys);
        drawing.undo();
        assert_eq!(select_first(&drawing), [keys[0]]);
        drawing.redo();
        assert_eq!(select_first(&drawing), keys);
    }

    #[test]
    fn resized_stroke_keeps_its_original_and_resized_geometry_after_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("resize.draw");
        let mut state = State::default();
        let original = stroke(rvec2(2, 3));
        let key = state.drawing.add_thing_with_undo(original.clone());
        let mut changes = state.drawing.capture_resize_changes(&[key]);
        state.drawing.preview_resize(&mut changes, rvec2(1, 1), 2.);
        state.drawing.commit_resize_with_undo(changes);
        save(&state, &path).unwrap();
        let mut drawing = load(&path).unwrap().drawing;
        let resized = drawing.thing(key).unwrap().clone();
        assert_eq!(point(&drawing, key), rvec2(3, 5));
        let Renderable::Stroke(ink) = &resized.kind else {
            panic!("expected stroke");
        };
        assert_eq!(ink.brush_size, 24.);
        drawing.undo();
        assert_eq!(drawing.thing(key), Some(&original));
        drawing.redo();
        assert_eq!(drawing.thing(key), Some(&resized));
    }

    #[test]
    fn opening_a_drawing_preserves_live_input_and_replay_but_clears_selection() {
        let mut current = State::default();
        let key = current.drawing.add_thing_with_undo(stroke(rvec2(0, 0)));
        current.selected_things.push(key);
        current.mode = Mode::UsingTool(Tool::Move);
        current.mouse_pos = rvec2(17, 23);
        current.camera.offset = rvec2(320, 240);
        current.is_playing_inputs = true;
        current.play_frame_counter = 37;
        current.replay_text_input.push(65);

        let mut other = State {
            font: crate::document::Typeface::Plex,
            ..State::default()
        };
        other.camera.target = rvec2(10, 20);
        let bookmark = crate::document::Location::new(rvec2(50, 60), 256.);
        other.drawing.locations.push(bookmark.clone());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("opened.sav");
        save(&other, &path).unwrap();
        current.open(load(&path).unwrap(), path.clone());

        assert_eq!(current.mode, Mode::default());
        assert_eq!(current.font, crate::document::Typeface::Plex);
        assert!(!current.drawing.dirty());
        assert!(current.selected_things.is_empty());
        assert_eq!(current.drawing.history_counts(), (0, 0, 0));
        assert_eq!(current.drawing.locations, [bookmark]);
        assert_eq!(current.camera.target, rvec2(10, 20));
        assert_eq!(current.camera.offset, rvec2(320, 240));
        assert_eq!(current.output_path.as_deref(), Some(path.as_path()));
        assert_eq!(current.mouse_pos, rvec2(17, 23));
        assert!(current.is_playing_inputs);
        assert_eq!(current.play_frame_counter, 37);
        assert_eq!(current.replay_text_input, [65]);
    }

    #[test]
    fn legacy_migration_distinguishes_live_and_graveyard_keys() {
        let mut live = SlotMap::with_key();
        let live_key = live.insert(stroke(rvec2(30, 40)));
        let previous_key = live.insert(stroke(rvec2(7, 13)));
        let mut grave = SlotMap::with_key();
        let removed_key = grave.insert(live.remove(previous_key).unwrap());
        assert_eq!(live_key, removed_key); // These identical legacy keys refer to different objects.
        let mut previous = SecondaryMap::new();
        previous.insert(removed_key, previous_key);
        let file = json!({
            "things": live, "things_graveyard": grave,
            "removed_thing_keys": previous,
            "undo_actions": [Action::AddThing(live_key), Action::AddThing(previous_key), Action::MoveThings(vec![previous_key], rvec2(5, 10)), Action::RemoveThing(removed_key)],
            "redo_actions": [],
        });
        let mut drawing = decode(file).unwrap().drawing;
        let first = drawing.things().next().unwrap().0;
        drawing.undo();
        let restored = drawing.things().find(|&(key, _)| key != first).unwrap().0;
        drawing.undo();
        assert_eq!(point(&drawing, first), rvec2(30, 40));
        assert_eq!(point(&drawing, restored), rvec2(2, 3));
        drawing.undo();
        assert!(drawing.thing(restored).is_none());
        for _ in 0..3 {
            drawing.redo();
        }
        assert_eq!(drawing.history_counts(), (4, 0, 1));
        assert_eq!(point(&drawing, first), rvec2(30, 40));
    }

    #[test]
    fn legacy_file_without_key_metadata_still_restores_erased_objects() {
        let live = SlotMap::<ThingKey, Thing>::with_key();
        let mut grave = SlotMap::with_key();
        let key = grave.insert(stroke(rvec2(2, 3)));
        let file = json!({"things": live, "things_graveyard": grave,
            "undo_actions": [Action::RemoveThing(key)], "redo_actions": []});
        let mut drawing = decode(file).unwrap().drawing;
        drawing.undo();
        assert_eq!(drawing.things().count(), 1);
        drawing.redo();
        assert_eq!(drawing.things().count(), 0);
    }

    #[test]
    fn unknown_versions_are_not_read_as_legacy_files() {
        let result = decode(json!({"version": 80}));
        assert!(
            matches!(result, Err(err) if err.to_string().contains("unsupported drawing format version 80"))
        );
    }

    #[test]
    fn interrupted_write_leaves_the_original_file_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("drawing.sav");
        std::fs::write(&path, b"old drawing").unwrap();
        let result = atomic_write(&path, |out| {
            out.write_all(b"partial write")?;
            Err(io::Error::other("interrupted"))
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old drawing");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
