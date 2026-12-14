use std::time::Duration;

use raylib::prelude::{rrect, rvec2, Color, Rectangle, Vector2};

use crate::document::{
    BoundingBox2D, CanvasImage, Point, Renderable, ResizeChange, Stroke, Text, Thing,
};
use crate::state::{Brush, BrushType, Mode, State, Tool};

#[derive(Default)]
pub(crate) struct Canvas {
    pointer_down: bool,
    stroke: Option<Stroke>,
    text: Option<Text>,
    moving: Option<(Vector2, Vector2)>,
    resize: Option<Resize>,
    since_backspace: Duration,
}

pub(crate) struct CanvasPointer {
    pub position: Vector2,
    pub down: bool,
    pub tool_color_open_or_closed: bool,
    pub sampled_color: Color,
}

pub(crate) enum Paste {
    Text(String),
    Image {
        width: u32,
        height: u32,
        png_data: Vec<u8>,
    },
}

struct Resize {
    anchor: Vector2,
    diagonal: Vector2,
    changes: Vec<ResizeChange>,
}

impl Canvas {
    pub(crate) fn update_pointer(
        &mut self,
        state: &mut State,
        brush: &Brush,
        pointer: CanvasPointer,
        elapsed: Duration,
        measure_text: impl Fn(&Text) -> Vector2,
    ) {
        self.since_backspace += elapsed;
        let released = std::mem::replace(&mut self.pointer_down, pointer.down) && !pointer.down;
        let Mode::UsingTool(tool) = state.mode else {
            return;
        };
        let position = pointer.position;
        match tool {
            Tool::Brush => {
                if pointer.down && !pointer.tool_color_open_or_closed {
                    if brush.brush_type == BrushType::Deleting {
                        let strokes = state
                            .drawing
                            .strokes_within_point(position, brush.brush_size);
                        state.drawing.delete_strokes(strokes);
                    } else {
                        let stroke = self.stroke.get_or_insert_with(|| {
                            Stroke::new(state.foreground_color.0, brush.brush_size)
                        });
                        stroke.points.push(Point {
                            x: position.x,
                            y: position.y,
                        });
                    }
                }
                if released {
                    if let Some(stroke) = self.stroke.take() {
                        state.drawing.add_thing_with_undo(Thing {
                            kind: Renderable::Stroke(stroke),
                        });
                    }
                }
            }
            Tool::Text if pointer.down && !pointer.tool_color_open_or_closed => {
                self.text
                    .get_or_insert_with(|| text_at(state, position, String::new()));
                state.mode = Mode::TypingText;
            }
            Tool::ColorPicker if pointer.down => {
                state.foreground_color.0 = pointer.sampled_color;
                state.mode = Mode::default();
            }
            Tool::Selection => Self::update_selection(state, position, pointer.down, &measure_text),
            Tool::Move => {
                if pointer.down {
                    self.update_transform(state, position, &measure_text);
                }
                if released {
                    self.commit_transform(state, position);
                }
            }
            _ => {}
        }
    }

    fn update_selection(
        state: &mut State,
        position: Vector2,
        down: bool,
        measure_text: &impl Fn(&Text) -> Vector2,
    ) {
        if down {
            state.mouse_drag_box = Some(BoundingBox2D {
                min: state.mouse_drag_box.map_or(position, |bounds| bounds.min),
                max: position,
            });
        } else if let Some(bounds) = state.mouse_drag_box.take() {
            let selection = bounds.rect();
            state.selected_things = state
                .drawing
                .things()
                .filter(|(_, thing)| {
                    thing
                        .bounding_box(measure_text)
                        .is_some_and(|bounds| bounds.rect().check_collision_recs(&selection))
                })
                .map(|(key, _)| key)
                .collect();
            if !state.selected_things.is_empty() {
                state.mode = Mode::UsingTool(Tool::Move);
            }
        }
    }

    fn update_transform(
        &mut self,
        state: &mut State,
        position: Vector2,
        measure_text: &impl Fn(&Text) -> Vector2,
    ) {
        if let Some(resize) = &mut self.resize {
            resize.preview(state, position);
        } else if let Some((_, current)) = &mut self.moving {
            *current = position;
        } else if let Some((anchor, _)) = selection_handle(state, measure_text)
            .filter(|(_, handle)| handle.check_collision_point_rec(position))
        {
            self.resize = Some(Resize {
                anchor,
                diagonal: position - anchor,
                changes: state.drawing.capture_resize_changes(&state.selected_things),
            });
        } else {
            self.moving = Some((position, position));
        }
    }

    fn commit_transform(&mut self, state: &mut State, position: Vector2) {
        let move_offset = self.move_offset();
        if let Some(mut resize) = self.resize.take() {
            resize.preview(state, position);
            state.drawing.commit_resize_with_undo(resize.changes);
        } else if let Some(offset) = move_offset {
            if offset != Vector2::zero() {
                let selected = std::mem::take(&mut state.selected_things);
                state.drawing.move_things_with_undo(&selected, offset);
            }
        }
        self.moving = None;
        state.selected_things.clear();
        state.mode = Mode::default();
    }

    pub(crate) fn edit_text(
        &mut self,
        state: &mut State,
        backspace: bool,
        commit: bool,
        character: Option<char>,
    ) {
        if backspace && self.since_backspace >= Duration::from_millis(100) {
            if let Some(text) = &mut self.text {
                text.content.pop();
            }
            self.since_backspace = Duration::ZERO;
        }
        if commit {
            if let Some(mut text) = self.text.take().filter(|text| !text.content.is_empty()) {
                text.color = state.text_color;
                text.size = state.text_size;
                state.drawing.add_thing_with_undo(Thing {
                    kind: Renderable::Text(text),
                });
            }
            state.mode = Mode::default();
        } else if let (Some(text), Some(character)) = (&mut self.text, character) {
            text.content.push(character);
        }
    }

    pub(crate) fn paste(&mut self, state: &mut State, position: Vector2, paste: Paste) {
        let kind = match paste {
            Paste::Text(content) => {
                if let Some(text) = self
                    .text
                    .as_mut()
                    .filter(|_| state.mode == Mode::TypingText)
                {
                    text.content.push_str(&content);
                    return;
                }
                if content.is_empty() {
                    return;
                }
                Renderable::Text(text_at(state, position, content))
            }
            Paste::Image {
                width,
                height,
                png_data,
            } => Renderable::Image(CanvasImage {
                rect: rrect(position.x, position.y, width as i32, height as i32),
                png_data,
            }),
        };
        state.drawing.add_thing_with_undo(Thing { kind });
    }

    pub(crate) fn pointer_down(&self) -> bool {
        self.pointer_down
    }

    pub(crate) fn stroke(&self) -> Option<&Stroke> {
        self.stroke.as_ref()
    }

    pub(crate) fn text(&self) -> Option<&Text> {
        self.text.as_ref()
    }

    pub(crate) fn move_offset(&self) -> Option<Vector2> {
        self.moving.map(|(start, current)| current - start)
    }
}

fn text_at(state: &State, position: Vector2, content: String) -> Text {
    Text {
        content,
        position: Some(position),
        size: state.text_size,
        color: state.text_color,
    }
}

pub(crate) fn selection_handle(
    state: &State,
    measure_text: &impl Fn(&Text) -> Vector2,
) -> Option<(Vector2, Rectangle)> {
    let bounds = state
        .selected_things
        .iter()
        .filter_map(|key| state.drawing.thing(*key))
        .filter(|thing| matches!(thing.kind, Renderable::Text(_) | Renderable::Image(_)))
        .filter_map(|thing| thing.bounding_box(measure_text))
        .reduce(|combined, bounds| BoundingBox2D {
            min: rvec2(
                combined.min.x.min(bounds.min.x),
                combined.min.y.min(bounds.min.y),
            ),
            max: rvec2(
                combined.max.x.max(bounds.max.x),
                combined.max.y.max(bounds.max.y),
            ),
        })?;
    let size = 14.0 / state.camera.zoom;
    let handle = rrect(
        bounds.max.x - size / 2.0,
        bounds.max.y - size / 2.0,
        size,
        size,
    );
    Some((bounds.min, handle))
}

impl Resize {
    fn preview(&mut self, state: &mut State, position: Vector2) {
        let current = position - self.anchor;
        let denominator = self.diagonal.x.powi(2) + self.diagonal.y.powi(2);
        let scale = if denominator <= f32::EPSILON {
            1.0
        } else {
            ((current.x * self.diagonal.x + current.y * self.diagonal.y) / denominator).max(0.05)
        };
        state
            .drawing
            .preview_resize(&mut self.changes, self.anchor, scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{TextColor, TextSize};

    fn measure_text(text: &Text) -> Vector2 {
        rvec2(text.size.0 as f32, text.size.0 as f32)
    }

    fn pointer(canvas: &mut Canvas, state: &mut State, position: Vector2, down: bool) {
        canvas.update_pointer(
            state,
            &Brush {
                brush_type: BrushType::Drawing,
                brush_size: 10.0,
            },
            CanvasPointer {
                position,
                down,
                tool_color_open_or_closed: false,
                sampled_color: Color::BLACK,
            },
            Duration::from_millis(100),
            measure_text,
        );
    }

    #[test]
    fn stroke_is_a_preview_until_release_then_undo_removes_it() {
        let mut canvas = Canvas::default();
        let mut state = State::default();
        state.foreground_color.0 = Color::RED;
        pointer(&mut canvas, &mut state, rvec2(10, 20), true);
        state.foreground_color.0 = Color::BLUE;
        pointer(&mut canvas, &mut state, rvec2(20, 30), true);
        assert!(state.drawing.things().next().is_none());
        assert_eq!(canvas.stroke().unwrap().points.len(), 2);

        pointer(&mut canvas, &mut state, rvec2(30, 40), false);
        assert!(canvas.stroke().is_none());
        let Renderable::Stroke(stroke) = &state.drawing.things().next().unwrap().1.kind else {
            panic!("expected stroke");
        };
        assert_eq!(stroke.color, Color::RED);
        assert_eq!(
            stroke.points,
            [Point { x: 10.0, y: 20.0 }, Point { x: 20.0, y: 30.0 }]
        );
        state.drawing.undo();
        assert!(state.drawing.things().next().is_none());
    }

    #[test]
    fn a_tool_switch_waits_for_the_active_stroke_to_commit() {
        use crate::commands::{CommandQueue, PressCommand};

        let mut canvas = Canvas::default();
        let mut state = State::default();
        let mut commands = CommandQueue::default();
        let mut brush = Brush {
            brush_type: BrushType::Drawing,
            brush_size: 10.0,
        };
        pointer(&mut canvas, &mut state, rvec2(10, 20), true);
        assert!(commands
            .ready([PressCommand::UseTextTool], canvas.pointer_down(), false)
            .is_empty());
        assert!(canvas.stroke().is_some());

        pointer(&mut canvas, &mut state, rvec2(20, 30), false);
        for command in commands.ready([], canvas.pointer_down(), false) {
            assert!(command.apply(&mut state, &mut brush).is_none());
        }
        assert!(canvas.stroke().is_none());
        assert_eq!(state.mode, Mode::UsingTool(Tool::Text));
        assert_eq!(state.drawing.things().count(), 1);
        assert!(commands.ready([], false, false).is_empty());
        state.drawing.undo();
        assert!(state.drawing.things().next().is_none());
    }

    #[test]
    fn typed_and_pasted_text_commit_together_with_current_style() {
        let mut canvas = Canvas::default();
        let mut state = State {
            mode: Mode::UsingTool(Tool::Text),
            ..State::default()
        };
        pointer(&mut canvas, &mut state, rvec2(20, 30), true);
        assert_eq!(state.mode, Mode::TypingText);
        canvas.edit_text(&mut state, false, false, Some('é'));
        canvas.paste(&mut state, rvec2(100, 200), Paste::Text("π!".into()));
        canvas.edit_text(&mut state, true, false, None);
        assert_eq!(canvas.text().unwrap().content, "éπ");
        assert!(state.drawing.things().next().is_none());

        state.text_size = TextSize(24);
        state.text_color = TextColor(Color::BLUE);
        canvas.edit_text(&mut state, false, true, None);
        assert_eq!(state.mode, Mode::default());
        assert!(canvas.text().is_none());
        assert_eq!(only_text(&state).content, "éπ");
        assert_eq!(only_text(&state).position, Some(rvec2(20, 30)));
        assert_eq!(only_text(&state).size, TextSize(24));
        assert_eq!(only_text(&state).color, TextColor(Color::BLUE));
        state.drawing.undo();
        assert!(state.drawing.things().next().is_none());
    }

    #[test]
    fn selection_moves_with_a_preview_and_one_undoable_edit() {
        let (mut canvas, mut state) = select_text();
        pointer(&mut canvas, &mut state, rvec2(30, 40), true);
        pointer(&mut canvas, &mut state, rvec2(40, 60), true);
        assert_eq!(canvas.move_offset(), Some(rvec2(10, 20)));
        assert_eq!(only_text(&state).position, Some(rvec2(20, 30)));

        pointer(&mut canvas, &mut state, rvec2(40, 60), false);
        assert_eq!(only_text(&state).position, Some(rvec2(30, 50)));
        assert!(canvas.move_offset().is_none());
        assert!(state.selected_things.is_empty());
        state.drawing.undo();
        assert_eq!(only_text(&state).position, Some(rvec2(20, 30)));
    }

    #[test]
    fn resize_uses_original_geometry_and_commits_on_release() {
        let (mut canvas, mut state) = select_text();
        let (_, handle) = selection_handle(&state, &measure_text).unwrap();
        assert_eq!(handle.width, 7.0);
        pointer(&mut canvas, &mut state, rvec2(45, 50), true);
        pointer(&mut canvas, &mut state, rvec2(70, 70), true);
        assert_eq!(only_text(&state).size, TextSize(40));
        assert_eq!(state.drawing.history_counts().0, 1);

        pointer(&mut canvas, &mut state, rvec2(95, 90), false);
        assert_eq!(only_text(&state).size, TextSize(60));
        state.drawing.undo();
        assert_eq!(only_text(&state).size, TextSize(20));
        state.drawing.redo();
        assert_eq!(only_text(&state).size, TextSize(60));
    }

    fn select_text() -> (Canvas, State) {
        let mut canvas = Canvas::default();
        let mut state = State {
            mode: Mode::UsingTool(Tool::Selection),
            text_size: TextSize(20),
            ..State::default()
        };
        state.camera.zoom = 2.0;
        canvas.paste(&mut state, rvec2(20, 30), Paste::Text("text".into()));
        pointer(&mut canvas, &mut state, rvec2(50, 60), true);
        pointer(&mut canvas, &mut state, rvec2(10, 20), true);
        pointer(&mut canvas, &mut state, rvec2(10, 20), false);
        assert_eq!(state.mode, Mode::UsingTool(Tool::Move));
        (canvas, state)
    }

    fn only_text(state: &State) -> &Text {
        assert_eq!(state.drawing.things().count(), 1);
        let Renderable::Text(text) = &state.drawing.things().next().unwrap().1.kind else {
            panic!("expected text");
        };
        text
    }
}
