//! Checkpoint handoff between development workers. The runner owns the directory
//! and only replaces the worker after it acknowledges a successful checkpoint.
use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::{
    document::ThingKey,
    drawing::SaveCheckpoint,
    live_board::{BoardIdentity, LiveBoard},
    persistence,
    state::{Brush, BrushType, Mode, OpenedDrawing, State},
};

pub(crate) const RELOAD_EXIT: i32 = 75;

#[derive(Deserialize, Serialize)]
struct Session {
    board: BoardIdentity,
    output_path: Option<PathBuf>,
    checkpoint: SaveCheckpoint,
    selection: Vec<ThingKey>,
    mode: Mode,
    brush_type: BrushType,
    brush_size: f32,
}

pub(crate) struct DevReload {
    directory: PathBuf,
    initial: Option<(OpenedDrawing, Option<Session>, Option<PathBuf>)>,
    #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
    host: Option<crate::reload_abi::Host>,
}

impl DevReload {
    pub fn start(
        directory: PathBuf,
        open: Option<PathBuf>,
        resume: bool,
    ) -> io::Result<(Self, LiveBoard)> {
        let (reload, identity) = Self::prepare(directory, open, resume)?;
        let board = LiveBoard::restart_in(&reload.directory, identity)?;
        Ok((reload, board))
    }

    pub(crate) fn prepare(
        directory: PathBuf,
        open: Option<PathBuf>,
        resume: bool,
    ) -> io::Result<(Self, BoardIdentity)> {
        let (initial, identity) = if resume {
            let (drawing, mut session): (_, Session) =
                persistence::load_reload(&directory.join("session.json"))?;
            let identity = std::mem::take(&mut session.board);
            (Some((drawing, Some(session), None)), identity)
        } else {
            let initial = open
                .map(|path| Ok::<_, io::Error>((persistence::load(&path)?, None, Some(path))))
                .transpose()?;
            (initial, BoardIdentity::default())
        };
        Ok((Self {
            directory, initial,
            #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
            host: None,
        }, identity))
    }

    #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
    #[allow(dead_code)] // Used by the editor dylib, not the resident binary.
    pub(crate) fn connect_host(&mut self, host: crate::reload_abi::Host) {
        self.host = Some(host);
    }

    #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
    pub(crate) fn host(&self) -> Option<crate::reload_abi::Host> {
        self.host
    }

    pub(crate) fn board_endpoint(&self) -> PathBuf {
        self.directory.join("board.sock")
    }

    fn reload_requested(&self) -> io::Result<bool> {
        #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
        if let Some(host) = self.host {
            return Ok(!host.request(crate::reload_abi::RELOAD_READY, &[]).is_empty());
        }
        match fs::remove_file(self.directory.join("reload")) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn restore(&mut self, state: &mut State, brush: &mut Brush) {
        if let Some((drawing, session, path)) = self.initial.take() {
            state.open(drawing, path.unwrap_or_default());
            if let Some(session) = session {
                state.output_path = session.output_path;
                state.drawing.checkpoint = session.checkpoint;
                state.select(session.selection);
                state.mode = session.mode;
                brush.brush_type = session.brush_type;
                brush.brush_size = session.brush_size;
            }
        }
    }

    pub fn checkpoint_if_requested(
        &self,
        state: &State,
        brush: &Brush,
        board: &mut LiveBoard,
    ) -> io::Result<bool> {
        if !self.reload_requested()? {
            return Ok(false);
        }
        let session = Session {
            board: board.next_identity(state),
            output_path: state.output_path.clone(),
            checkpoint: state.drawing.checkpoint,
            selection: state.selected_things.clone(),
            mode: state.mode,
            brush_type: brush.brush_type,
            brush_size: brush.brush_size,
        };
        persistence::save_reload(state, session, &self.directory.join("session.json"))?;
        Ok(true)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::document::{Point, Renderable, Stroke, Thing};
    use raylib::prelude::{Color, Vector2};

    #[test]
    fn checkpoint_restores_the_board_without_replacing_its_save_file() {
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let path = directory.path().to_owned();
        let original = path.join("original.draw");
        let (reload, mut board) = DevReload::start(path.clone(), None, false).unwrap();
        let endpoint = board.endpoint().to_owned();
        let mut state = State::default();
        let mut brush = Brush {
            brush_type: BrushType::Arrow,
            brush_size: 8.,
        };
        state.output_path = Some(original.clone());
        state.camera.target = Vector2::new(23., 42.);
        state.camera.zoom = 1.5;
        state.drawing.mark_saved();
        persistence::save(&state, &original).unwrap();
        let original_contents = fs::read(&original).unwrap();
        let key = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke {
                points: vec![Point { x: 0., y: 0. }, Point { x: 10., y: 10. }],
                color: Color::BLACK,
                brush_size: 8.,
                straight: true,
            }),
        });
        state.select(vec![key]);

        assert!(!reload
            .checkpoint_if_requested(&state, &brush, &mut board)
            .unwrap());
        fs::write(path.join("reload"), []).unwrap();
        assert!(reload
            .checkpoint_if_requested(&state, &brush, &mut board)
            .unwrap());
        drop(board);
        fs::remove_file(&endpoint).unwrap(); // Supervisor releases the old socket name.
        let (mut reload, board) = DevReload::start(path, None, true).unwrap();
        assert_eq!(board.endpoint(), endpoint);

        let mut restored = State::default();
        brush.brush_type = BrushType::Drawing;
        brush.brush_size = 10.;
        reload.restore(&mut restored, &mut brush);
        assert_eq!(restored.output_path.as_ref(), Some(&original));
        assert_eq!(fs::read(&original).unwrap(), original_contents);
        assert_eq!(restored.camera.target, state.camera.target);
        assert_eq!(restored.camera.zoom, state.camera.zoom);
        assert_eq!(restored.mode, state.mode);
        assert_eq!(restored.selected_things, vec![key]);
        assert_eq!(brush.brush_type, BrushType::Arrow);
        assert_eq!(brush.brush_size, 8.);
        assert!(restored.drawing.thing(key).is_some());
        assert!(restored.drawing.dirty());
        restored.drawing.undo();
        assert!(!restored.drawing.dirty());
        restored.drawing.redo();
        assert!(restored.drawing.thing(key).is_some());
    }
}
