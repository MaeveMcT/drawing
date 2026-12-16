//! Keep project saves and ordinary crash recovery separate. Only the editor
//! captures committed state; the writer never sees mutable canvas state.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use crate::{
    persistence::{self, Log, SaveJob},
    state::{OpenedDrawing, State},
};

pub(crate) enum Launch {
    Project(ProjectBoard, Option<OpenedDrawing>),
    Recovery(OpenedDrawing),
}

pub(crate) struct ProjectBoard {
    root: PathBuf,
    path: PathBuf,
    log: Option<Log>,
    // A persistent lock file is harmless: the OS releases its lock on exit or crash.
    _lock: File,
}

impl Launch {
    pub fn default_board(root: &Path) -> io::Result<Self> {
        Self::project(root, "default")
    }

    pub fn project(root: &Path, name: &str) -> io::Result<Self> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "board name must be 1–64 letters, digits, hyphens or underscores",
            ));
        }
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "project must be a directory",
            ));
        }
        let store = root.join(".draw-app");
        let boards = store.join("boards");
        fs::create_dir_all(&boards)?;
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(store.join(".gitignore"))
        {
            Ok(mut ignore) => ignore.write_all(b"*\n")?,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(boards.join(format!("{name}.lock")))?;
        lock.try_lock().map_err(|err| {
            io::Error::other(format!(
                "could not lock project board {name:?} (is it already open?): {err}"
            ))
        })?;
        let path = boards.join(format!("{name}.draw"));
        let (drawing, log) = match persistence::load_with_log(&path) {
            Ok((drawing, log)) => (Some(drawing), log),
            Err(err) if err.kind() == io::ErrorKind::NotFound => (None, None),
            Err(err) => return Err(err),
        };
        Ok(Self::Project(
            ProjectBoard {
                root,
                path,
                log,
                _lock: lock,
            },
            drawing,
        ))
    }

    pub fn recovery(path: &Path) -> io::Result<Self> {
        Ok(Self::Recovery(persistence::load(path)?))
    }

    pub fn install(self, state: &mut State) -> io::Result<Option<ProjectBoard>> {
        match self {
            Self::Project(mut project, drawing) => {
                if let Some(drawing) = drawing {
                    state.open(drawing, project.path.clone());
                } else {
                    persistence::save(state, &project.path)?;
                    project.log = Some(Log::fresh(&project.path)?);
                    state.drawing.clear_journal_changes();
                    state.output_path = Some(project.path.clone());
                }
                state.project_root = Some(project.root.clone());
                Ok(Some(project))
            }
            Self::Recovery(drawing) => {
                state.open(drawing, PathBuf::new());
                state.output_path = None;
                state.drawing.checkpoint = None;
                Ok(None)
            }
        }
    }
}

fn recovery_root() -> io::Result<PathBuf> {
    if let Some(path) = std::env::var_os("DRAW_APP_RECOVERY_DIR").filter(|s| !s.is_empty()) {
        return Ok(path.into());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let data = if cfg!(target_os = "macos") {
        home.map(|p| p.join("Library/Application Support"))
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| home.map(|p| p.join(".local/state")))
    };
    data.map(|p| p.join("draw-app/recovery")).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no recovery directory; set DRAW_APP_RECOVERY_DIR",
        )
    })
}

pub(crate) fn recoverable() -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(recovery_root()?) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let path = entry?.path().join("recovery.draw");
        if path.is_file() {
            paths.push(path);
        }
    }
    paths.sort();
    Ok(paths)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Stamp(u64, raylib::color::Color, usize);

impl Stamp {
    fn of(state: &State) -> Self {
        let drawing = &state.drawing;
        Self(
            drawing.revision(),
            drawing.background_color.0,
            drawing.locations.len(),
        )
    }
}

const BATCH_WINDOW: Duration = Duration::from_secs(2);

struct Pending {
    stamp: Stamp,
    history_len: usize,
    writer: JoinHandle<io::Result<Log>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Status {
    Manual,
    Saving,
    Saved,
    Failed,
}

pub(crate) struct Autosave {
    project: Option<ProjectBoard>,
    recovery: Option<tempfile::TempDir>,
    persisted: Option<Stamp>,
    log: Option<Log>,
    history_len: usize,
    due_since: Option<Instant>,
    pending: Option<Pending>,
    failed: Option<Instant>,
}

impl Autosave {
    pub fn new(project: Option<ProjectBoard>, state: &State) -> Self {
        let persisted = project.as_ref().map(|_| Stamp::of(state));
        Self {
            log: project.as_ref().and_then(|p| p.log),
            history_len: state.drawing.history.len(),
            due_since: None,
            project,
            recovery: None,
            persisted,
            pending: None,
            failed: None,
        }
    }

    fn needs_write(&self, state: &State) -> bool {
        (self.project.is_some() || state.drawing.unsaved())
            && self.persisted != Some(Stamp::of(state))
    }

    pub fn status(&self, state: &State) -> Status {
        if self.failed.is_some() {
            Status::Failed
        } else if self.project.is_none() {
            Status::Manual
        } else if self.pending.is_some() || self.needs_write(state) {
            Status::Saving
        } else {
            Status::Saved
        }
    }

    pub fn needs_frames(&self, state: &State) -> bool {
        self.pending.is_some() || self.needs_write(state)
    }

    fn start(&mut self, state: &mut State) -> io::Result<()> {
        let path = if let Some(project) = &self.project {
            project.path.clone()
        } else {
            let dir = match &self.recovery {
                Some(dir) => dir,
                None => {
                    let root = recovery_root()?;
                    fs::create_dir_all(&root)?;
                    self.recovery
                        .insert(tempfile::Builder::new().prefix("board-").tempdir_in(root)?)
                }
            };
            dir.path().join("recovery.draw")
        };
        let stamp = Stamp::of(state);
        let history_len = state.drawing.history.len();
        let append = self.log.filter(|log| !log.should_compact()).map(|log| {
            let locations_changed = self.persisted.is_none_or(|prior| prior.2 != stamp.2);
            (log, self.history_len, locations_changed)
        });
        let job = SaveJob::capture(state, append);
        self.pending = Some(Pending {
            stamp,
            history_len,
            writer: thread::Builder::new()
                .name("draw-autosave".into())
                .spawn(move || job.write(&path))?,
        });
        self.due_since = None;
        Ok(())
    }

    fn finish(&mut self, state: &mut State) -> io::Result<()> {
        if let Some(pending) = self.pending.take() {
            let result = pending
                .writer
                .join()
                .map_err(|_| io::Error::other("autosave writer panicked"))
                .and_then(|result| result);
            self.log = None;
            self.log = Some(result?);
            self.history_len = pending.history_len;
            self.persisted = Some(pending.stamp);
            self.failed = None;
            if self.project.is_some() && pending.stamp == Stamp::of(state) {
                state.drawing.mark_saved();
            }
        }
        Ok(())
    }

    fn report(&mut self, result: io::Result<()>) {
        if let Err(error) = result {
            // The failed job took ownership of its patch. Retry from a full checkpoint.
            self.log = None;
            self.failed = Some(Instant::now());
            eprintln!("Draw-app autosave failed: {error}");
        }
    }

    pub fn tick(&mut self, state: &mut State, committed: bool) {
        self.tick_at(state, committed, Instant::now());
    }

    fn tick_at(&mut self, state: &mut State, committed: bool, now: Instant) {
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.writer.is_finished())
        {
            let result = self.finish(state);
            self.report(result);
        }
        if !committed {
            return;
        }
        if self.project.is_none() && !state.drawing.unsaved() && self.pending.is_none() {
            self.clear_recovery();
        }
        if !self.needs_write(state)
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.stamp == Stamp::of(state))
        {
            self.due_since = None;
            return;
        }
        let since = *self.due_since.get_or_insert(now);
        if self.pending.is_none()
            && now.saturating_duration_since(since) >= BATCH_WINDOW
            && self
                .failed
                .is_none_or(|time| now.saturating_duration_since(time) >= BATCH_WINDOW)
        {
            let result = self.start(state);
            self.report(result);
        }
    }

    /// Drain before a manual save or document switch so an older snapshot
    /// cannot replace a newer manual save. Force the latest project edit out.
    pub fn flush_project(&mut self, state: &mut State) -> bool {
        let result = self.finish(state).and_then(|()| {
            if self.project.is_some() && self.needs_write(state) {
                self.start(state)?;
                self.finish(state)?;
            }
            Ok(())
        });
        let ok = result.is_ok() || self.project.is_none();
        if !ok {
            state.drawing.checkpoint = None;
        }
        self.report(result);
        ok
    }

    pub fn manual_saved(&mut self, state: &mut State) {
        if self
            .project
            .as_ref()
            .is_some_and(|p| Some(&p.path) == state.output_path.as_ref())
        {
            self.persisted = Some(Stamp::of(state));
            self.log = state
                .output_path
                .as_deref()
                .and_then(|path| Log::fresh(path).ok());
            self.history_len = state.drawing.history.len();
            self.due_since = None;
            self.failed = None;
            state.drawing.clear_journal_changes();
        } else {
            self.detach(state);
        }
    }

    fn clear_recovery(&mut self) {
        self.recovery = None;
        self.persisted = None;
        self.log = None;
        self.due_since = None;
        self.failed = None;
    }

    pub fn detach(&mut self, state: &mut State) {
        debug_assert!(self.pending.is_none());
        state.project_root = None;
        self.project = None;
        self.clear_recovery();
    }
}

impl Drop for Autosave {
    fn drop(&mut self) {
        if let Some(pending) = self.pending.take() {
            let _ = pending.writer.join();
        }
        // A normal exit or document switch calls detach explicitly. Preserve
        // the last successful checkpoint on unwinding or an unexpected exit.
        if let Some(recovery) = self.recovery.take() {
            let _ = recovery.keep();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{board_metadata::BoardMetadata, drawing::BoardEdit};

    fn edit(state: &mut State, title: &str) {
        state
            .drawing
            .commit_batch(vec![BoardEdit::SetMetadata(Box::new(BoardMetadata {
                title: title.into(),
                ..BoardMetadata::default()
            }))]);
    }

    #[test]
    fn normal_launch_creates_and_reopens_a_default_board_in_the_launch_directory() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let path = root.join(".draw-app/boards/default.draw");
        assert!(!path.exists());

        let mut original = State::default();
        let board = Launch::default_board(&root)
            .unwrap()
            .install(&mut original)
            .unwrap();
        assert_eq!(original.output_path.as_ref(), Some(&path));
        assert!(path.is_file());
        assert!(Launch::default_board(&root).is_err());

        let mut save = Autosave::new(board, &original);
        edit(&mut original, "Project board");
        assert!(save.flush_project(&mut original));
        drop(save);

        let subdirectory = root.join("subdirectory");
        fs::create_dir(&subdirectory).unwrap();
        let mut nested = State::default();
        let _nested_board = Launch::default_board(&subdirectory)
            .unwrap()
            .install(&mut nested)
            .unwrap();
        assert_eq!(nested.project_root.as_ref(), Some(&subdirectory));
        assert!(nested.drawing.metadata.is_empty());

        let mut reopened = State::default();
        let _board = Launch::default_board(&root)
            .unwrap()
            .install(&mut reopened)
            .unwrap();
        assert_eq!(reopened.output_path.as_ref(), Some(&path));
        assert_eq!(reopened.drawing.metadata.title, "Project board");
    }

    #[test]
    fn project_creates_locks_autosaves_latest_and_reopens() {
        let root = tempfile::tempdir().unwrap();
        let mut state = State::default();
        state.drawing.mark_saved();
        let project = Launch::project(root.path(), "TICKET-7")
            .unwrap()
            .install(&mut state)
            .unwrap();
        let path = state.output_path.clone().unwrap();
        assert!(path.ends_with(".draw-app/boards/TICKET-7.draw"));
        assert!(path.exists());
        assert!(Launch::project(root.path(), "TICKET-7").is_err());
        assert!(Launch::project(root.path(), "TICKET-8").is_ok());
        assert!(Launch::project(root.path(), "../escape").is_err());
        let mut save = Autosave::new(project, &state);
        edit(&mut state, "earlier in the batch");
        let now = Instant::now();
        save.tick_at(&mut state, false, now);
        assert!(save.due_since.is_none());
        save.tick_at(&mut state, true, now);
        assert!(save.pending.is_none());
        edit(&mut state, "first");
        save.tick_at(&mut state, true, now + BATCH_WINDOW / 2);
        assert!(save.pending.is_none());
        save.tick_at(&mut state, true, now + BATCH_WINDOW);
        assert!(save.pending.is_some());
        edit(&mut state, "latest");
        save.finish(&mut state).unwrap();
        assert_eq!(
            persistence::load(&path).unwrap().drawing.metadata.title,
            "first"
        );
        assert!(state.drawing.dirty());
        assert!(save.flush_project(&mut state));
        assert_eq!(save.status(&state), Status::Saved);
        assert!(!state.drawing.dirty());
        state.drawing.undo();
        assert!(save.flush_project(&mut state));
        save.detach(&mut state);
        let mut reopened = State::default();
        let _lock = Launch::project(root.path(), "TICKET-7")
            .unwrap()
            .install(&mut reopened)
            .unwrap();
        assert_eq!(reopened.drawing.metadata.title, "first");
        reopened.drawing.redo();
        assert_eq!(reopened.drawing.metadata.title, "latest");
    }

    #[test]
    fn a_small_edit_on_a_large_board_appends_only_a_patch_and_repairs_a_torn_tail() {
        use crate::document::{CanvasImage, Renderable, Thing};
        use raylib::{color::Color, math::Vector2};

        let root = tempfile::tempdir().unwrap();
        let mut state = State::default();
        let project = Launch::default_board(root.path())
            .unwrap()
            .install(&mut state)
            .unwrap();
        let path = state.output_path.clone().unwrap();
        let image = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Image(CanvasImage {
                rect: crate::geometry::rrect(0., 0., 50., 50.),
                png_data: vec![1; 512 * 1024].into(),
            }),
        });
        for n in 0..20_000 {
            let before = state.drawing.background_color.0;
            state.drawing.background_color.0 = if n % 2 == 0 {
                Color::BLACK
            } else {
                Color::WHITE
            };
            state.drawing.commit_background_with_undo(before);
        }
        let fork = state.drawing.history.current();
        let mut save = Autosave::new(project, &state);
        persistence::save(&state, &path).unwrap();
        save.manual_saved(&mut state);
        let checkpoint_len = path.metadata().unwrap().len();
        state
            .drawing
            .move_things_with_undo(&[image], Vector2::new(10., 4.));
        let moved = state.drawing.history.current();
        assert!(save.flush_project(&mut state));
        let patch_len = path.metadata().unwrap().len() - checkpoint_len;
        assert!(
            (1..4096).contains(&patch_len),
            "patch used {patch_len} bytes"
        );

        // Record a different future, then leave the cursor at the common parent.
        state.drawing.undo();
        edit(&mut state, "Alternate future");
        let alternative = state.drawing.history.current();
        state.drawing.undo();
        assert!(save.flush_project(&mut state));
        let committed_len = path.metadata().unwrap().len();
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"drawing\":")
            .unwrap();
        drop(save);

        let mut reopened = State::default();
        let project = Launch::default_board(root.path())
            .unwrap()
            .install(&mut reopened)
            .unwrap();
        assert_eq!(reopened.drawing.history.len(), alternative);
        assert_eq!(reopened.drawing.history.current(), fork);
        assert!(reopened.drawing.history.alternatives(fork).contains(&moved));
        reopened.drawing.redo();
        assert_eq!(reopened.drawing.history.current(), alternative);
        assert_eq!(reopened.drawing.metadata.title, "Alternate future");
        assert!(reopened.drawing.restore_history(moved));
        let Renderable::Image(image) = &reopened.drawing.thing(image).unwrap().kind else {
            panic!("image lost");
        };
        assert_eq!(
            (image.rect.x, image.rect.y, image.png_data.len()),
            (10., 4., 512 * 1024)
        );
        // Start autosave before edits as the real app does, then switch and save again.
        let mut reopened = State::default();
        drop(project);
        let project = Launch::default_board(root.path())
            .unwrap()
            .install(&mut reopened)
            .unwrap();
        let mut save = Autosave::new(project, &reopened);
        assert!(reopened.drawing.restore_history(moved));
        assert!(save.flush_project(&mut reopened));
        assert!((1..4096).contains(&(path.metadata().unwrap().len() - committed_len)));
        let mut loaded = persistence::load(&path).unwrap().drawing;
        assert_eq!(loaded.history.current(), moved);
        loaded.undo();
        loaded.redo();
        assert_eq!(loaded.history.current(), moved);
    }

    #[test]
    fn failed_project_write_remains_dirty_and_can_retry() {
        let root = tempfile::tempdir().unwrap();
        let mut state = State::default();
        let project = Launch::project(root.path(), "default")
            .unwrap()
            .install(&mut state)
            .unwrap();
        let path = state.output_path.clone().unwrap();
        let backup = path.with_extension("bak");
        fs::rename(&path, &backup).unwrap();
        fs::create_dir(&path).unwrap();
        let mut save = Autosave::new(project, &state);
        edit(&mut state, "pending");
        assert!(!save.flush_project(&mut state));
        assert!(state.drawing.dirty());
        assert_eq!(save.status(&state), Status::Failed);
        assert!(persistence::load(&backup)
            .unwrap()
            .drawing
            .metadata
            .is_empty());
        fs::remove_dir(path).unwrap();
        assert!(save.flush_project(&mut state));
        assert_eq!(save.status(&state), Status::Saved);
    }

    #[test]
    fn recovery_does_not_overwrite_manual_save_and_opens_as_untitled() {
        let root = tempfile::tempdir().unwrap();
        let original = root.path().join("manual.draw");
        let mut state = State {
            output_path: Some(original.clone()),
            ..State::default()
        };
        state.drawing.mark_saved();
        persistence::save(&state, &original).unwrap();
        let mut save = Autosave::new(None, &state);
        let recovery_dir = tempfile::tempdir_in(root.path()).unwrap();
        let path = recovery_dir.path().join("recovery.draw");
        save.recovery = Some(recovery_dir);
        edit(&mut state, "recover me");
        let now = Instant::now();
        save.tick_at(&mut state, true, now);
        save.tick_at(&mut state, true, now + BATCH_WINDOW);
        save.finish(&mut state).unwrap();
        assert!(state.drawing.dirty());
        assert!(persistence::load(&original)
            .unwrap()
            .drawing
            .metadata
            .is_empty());
        drop(save); // No intentional discard or save: keep the checkpoint.
        let mut recovered = State::default();
        assert!(Launch::recovery(&path)
            .unwrap()
            .install(&mut recovered)
            .unwrap()
            .is_none());
        assert!(recovered.drawing.dirty());
        assert!(recovered.output_path.is_none());
        assert_eq!(recovered.drawing.metadata.title, "recover me");
    }
}
