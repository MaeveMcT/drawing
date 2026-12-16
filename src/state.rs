use std::path::PathBuf;

use crate::geometry::Camera2D;
use raylib::{color::Color, math::Vector2};
use serde::{Deserialize, Serialize};

use crate::{
    card::CardTarget,
    document::{BoundingBox2D, Renderable, TextColor, TextSize, ThingKey},
    drawing::Drawing,
};

pub(crate) struct Brush {
    pub brush_type: BrushType,
    pub brush_size: f32,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy, Deserialize, Serialize)]
pub(crate) enum BrushType {
    Drawing,
    Deleting,
    Line,
    Arrow,
    Box,
    Oval,
}

impl BrushType {
    pub fn next(self) -> Self {
        match self {
            Self::Drawing | Self::Deleting => Self::Line,
            Self::Line => Self::Arrow,
            Self::Arrow => Self::Box,
            Self::Box => Self::Oval,
            Self::Oval => Self::Drawing,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Drawing => "Freehand",
            Self::Deleting => "Erase",
            Self::Line => "Line",
            Self::Arrow => "Arrow",
            Self::Box => "Box",
            Self::Oval => "Oval",
        }
    }
}

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy, Deserialize, Serialize)]
pub(crate) enum Tool {
    Brush,
    Text,
    ColorPicker,
    Selection,
    Move,
}

#[derive(Debug, PartialEq, Clone, Copy, Deserialize, Serialize)]
pub(crate) enum Mode {
    UsingTool(Tool),
    PickingBackgroundColor,
    TypingText,
}

impl Default for Mode {
    fn default() -> Self {
        Self::UsingTool(Tool::Brush)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct ForegroundColor(pub Color);

impl Default for ForegroundColor {
    fn default() -> Self {
        Self(Color::BLACK)
    }
}

#[derive(Default)]
pub struct State {
    pub drawing: Drawing,
    pub output_path: Option<PathBuf>,
    pub(crate) project_root: Option<PathBuf>,
    pub camera: Camera2D,
    pub foreground_color: ForegroundColor,
    pub mode: Mode,
    pub mouse_pos: Vector2,
    pub font: crate::document::Typeface,
    pub text_size: TextSize,
    pub text_color: TextColor,
    pub is_recording_inputs: bool,
    pub is_playing_inputs: bool,
    pub current_play_frame: usize,
    pub play_frame_counter: usize,
    pub selected_things: Vec<ThingKey>,
    pub mouse_drag_box: Option<BoundingBox2D>,
    /// Unicode code points queued by app-specific replay text events.
    pub replay_text_input: Vec<u32>,
}

pub struct OpenedDrawing {
    pub drawing: Drawing,
    pub font: crate::document::Typeface,
    pub camera: Camera2D,
    pub foreground_color: ForegroundColor,
    pub text_size: TextSize,
    pub text_color: TextColor,
}

impl State {
    pub(crate) fn current_location(&self) -> Option<usize> {
        let camera = self.camera;
        self.drawing.locations.iter().rposition(|location| {
            location.zoom == camera.zoom
                && (location.x - camera.target.x).abs() * location.zoom < 1.
                && (location.y - camera.target.y).abs() * location.zoom < 1.
        })
    }

    pub(crate) fn select(&mut self, keys: Vec<ThingKey>) {
        let keys = self.drawing.expand_selection(keys);
        if let [key] = keys.as_slice() {
            if let Some(Renderable::Text(text)) = self.drawing.thing(*key).map(|thing| &thing.kind) {
                self.font = text.font;
                self.text_size = text.size;
                self.text_color = text.color;
            }
        }
        self.mode = Mode::UsingTool(if keys.is_empty() {
            Tool::Selection
        } else {
            Tool::Move
        });
        self.selected_things = keys;
        self.mouse_drag_box = None;
    }

    pub(crate) fn selected_card_target(&self) -> Option<&CardTarget> {
        let &[key] = self.selected_things.as_slice() else {
            return None;
        };
        self.card_target(key)
    }

    pub(crate) fn card_target(&self, key: ThingKey) -> Option<&CardTarget> {
        match &self.drawing.thing(key)?.kind {
            Renderable::Card(card) => Some(&card.target),
            _ => None,
        }
    }

    pub(crate) fn delete_selection(&mut self) {
        if !self.selected_things.is_empty() {
            self.drawing
                .remove_group_with_undo(std::mem::take(&mut self.selected_things));
            self.select(Vec::new());
        }
    }

    /// Convert creation-time pixel sizes to world units. Existing objects keep
    /// their geometry as the camera changes.
    pub fn units_per_pixel(&self) -> f32 {
        if self.camera.zoom > 0. {
            self.camera.zoom.recip()
        } else {
            1.
        }
    }

    /// Install the loaded drawing and its view/style defaults. Input and replay
    /// belong to the running session; selection and previews do not survive Open.
    pub(crate) fn open(&mut self, loaded: OpenedDrawing, path: PathBuf) {
        self.drawing = loaded.drawing;
        self.drawing.mark_saved();
        self.font = loaded.font;
        self.camera.target = loaded.camera.target;
        self.camera.rotation = loaded.camera.rotation;
        self.camera.zoom = loaded.camera.zoom;
        self.foreground_color = loaded.foreground_color;
        self.text_size = loaded.text_size;
        self.text_color = loaded.text_color;
        self.output_path = Some(path);
        self.mode = Mode::default();
        self.selected_things.clear();
        self.mouse_drag_box = None;
    }

    pub fn using_text_tool_or_typing(&self) -> bool {
        self.mode == Mode::UsingTool(Tool::Text) || self.mode == Mode::TypingText
    }
}
