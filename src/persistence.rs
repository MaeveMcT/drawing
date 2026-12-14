use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use raylib::{camera::Camera2D, math::Vector2};
use serde::{Deserialize, Serialize};

use crate::{
    document::{TextColor, TextSize},
    state::{Drawing, ForegroundColor, OpenedDrawing, State},
};

/// The existing unversioned format. The live session is never deserialized.
#[derive(Deserialize, Serialize)]
struct DrawingFile<D> {
    #[serde(flatten)]
    drawing: D,
    #[serde(with = "Camera2DDef", default)]
    camera: Camera2D,
    #[serde(default)]
    foreground_color: ForegroundColor,
    #[serde(default)]
    text_size: TextSize,
    #[serde(default)]
    text_color: TextColor,
    output_path: Option<PathBuf>,
    mouse_pos: Vector2,
}

#[derive(Deserialize, Serialize)]
#[serde(remote = "Camera2D")]
struct Camera2DDef {
    offset: Vector2,
    target: Vector2,
    rotation: f32,
    zoom: f32,
}

impl<'a> From<&'a State> for DrawingFile<&'a Drawing> {
    fn from(state: &'a State) -> Self {
        Self {
            drawing: &state.drawing,
            camera: state.camera,
            foreground_color: state.foreground_color,
            text_size: state.text_size,
            text_color: state.text_color,
            output_path: state.output_path.clone(),
            mouse_pos: state.mouse_pos,
        }
    }
}

pub fn save(state: &State, path: &Path) -> Result<(), std::io::Error> {
    let output = serde_json::to_string(&DrawingFile::from(state))?;
    let mut file = File::create(path)?;
    file.write_all(output.as_bytes())?;
    Ok(())
}

pub fn load(path: &Path) -> Result<OpenedDrawing, std::io::Error> {
    Ok(decode(&std::fs::read_to_string(path)?)?)
}

fn decode(contents: &str) -> serde_json::Result<OpenedDrawing> {
    let file: DrawingFile<Drawing> = serde_json::from_str(contents)?;
    Ok(OpenedDrawing {
        drawing: file.drawing,
        camera: file.camera,
        foreground_color: file.foreground_color,
        text_size: file.text_size,
        text_color: file.text_color,
    })
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use raylib::color::Color;

    use crate::{
        document::{Renderable, Stroke, Thing},
        test_snapshot::StateSnapshot,
    };

    use super::{decode, load, save, DrawingFile, State};

    #[test]
    fn save_and_load_round_trip_preserves_drawing_state() {
        let mut state = State::default();
        state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke {
                points: vec![],
                color: Color::RED,
                brush_size: 12.0,
            }),
        });

        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "draw-app-persistence-{}-{unique}.sav",
            std::process::id()
        ));

        save(&state, &path).unwrap();
        let mut loaded = State::default();
        loaded.open(load(&path).unwrap(), path.clone());
        std::fs::remove_file(path).unwrap();

        assert_eq!(StateSnapshot::from(&state), StateSnapshot::from(&loaded));
    }

    #[test]
    fn opening_a_drawing_replaces_document_state_without_replacing_the_session() {
        use crate::state::{Mode, Tool};
        use raylib::math::rvec2;

        let mut current = State::default();
        current.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke::new(Color::BLACK, 2.0)),
        });
        current
            .selected_things
            .extend(current.drawing.things.keys());
        current.mode = Mode::UsingTool(Tool::Move);
        current.mouse_pos = rvec2(17, 23);
        current.camera.offset = rvec2(320, 240);
        current.is_playing_inputs = true;
        current.play_frame_counter = 37;
        current.replay_text_input.push(65);

        let mut other = State::default();
        other.camera.target = rvec2(10, 20);
        other.output_path = Some("stale-path.sav".into());
        other.drawing.locations.push(rvec2(50, 60));
        let file = serde_json::to_string(&DrawingFile::from(&other)).unwrap();
        current.open(decode(&file).unwrap(), "opened.sav".into());

        assert_eq!(current.mode, Mode::default());
        assert!(current.selected_things.is_empty());
        assert!(current.drawing.undo_actions.is_empty());
        assert_eq!(current.drawing.locations, [rvec2(50, 60)]);
        assert_eq!(current.camera.target, rvec2(10, 20));
        assert_eq!(current.camera.offset, rvec2(320, 240));
        assert_eq!(
            current.output_path.as_deref(),
            Some(std::path::Path::new("opened.sav"))
        );
        assert_eq!(current.mouse_pos, rvec2(17, 23));
        assert!(current.is_playing_inputs);
        assert_eq!(current.play_frame_counter, 37);
        assert_eq!(current.replay_text_input, [65]);
    }

    #[test]
    fn undo_move_still_targets_a_stroke_restored_after_loading() {
        use raylib::math::rvec2;

        let mut state = State::default();
        state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke {
                points: vec![crate::document::Point { x: 2.0, y: 3.0 }],
                color: Color::RED,
                brush_size: 12.0,
            }),
        });
        let key = state.drawing.things.keys().next().unwrap();
        state.drawing.move_things_with_undo(&[key], rvec2(5, 10));
        state.drawing.delete_strokes(vec![key]);
        assert!(state.drawing.things.is_empty());

        let mut loaded = State::default();
        let file = serde_json::to_string(&DrawingFile::from(&state)).unwrap();
        loaded.open(decode(&file).unwrap(), "drawing.sav".into());
        loaded.undo();
        loaded.undo();
        let Renderable::Stroke(stroke) = &loaded.drawing.things.values().next().unwrap().kind
        else {
            panic!("expected restored stroke");
        };
        assert_eq!((stroke.points[0].x, stroke.points[0].y), (2.0, 3.0));
        loaded.undo();
        assert!(loaded.drawing.things.is_empty());

        loaded.redo();
        loaded.redo();
        let Renderable::Stroke(stroke) = &loaded.drawing.things.values().next().unwrap().kind
        else {
            panic!("expected restored stroke");
        };
        assert_eq!((stroke.points[0].x, stroke.points[0].y), (7.0, 13.0));
        loaded.redo();
        assert!(loaded.drawing.things.is_empty());
    }

    #[test]
    fn drawings_without_removed_key_metadata_can_still_restore_objects() {
        let mut state = State::default();
        state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(Stroke::new(Color::RED, 12.0)),
        });
        let key = state.drawing.things.keys().next().unwrap();
        state.drawing.delete_strokes(vec![key]);
        let mut legacy = serde_json::to_value(DrawingFile::from(&state)).unwrap();
        legacy.as_object_mut().unwrap().remove("removed_thing_keys");

        let mut loaded = State::default();
        loaded.open(decode(&legacy.to_string()).unwrap(), "legacy.sav".into());
        loaded.undo();
        assert_eq!(loaded.drawing.things.len(), 1);
        loaded.redo();
        assert!(loaded.drawing.things.is_empty());
    }
}
