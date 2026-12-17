use std::{fs::File, io::Write, path::Path};

use raylib::{
    color::Color,
    math::{Rectangle, Vector2},
};
use serde::Serialize;

use crate::{
    document::{CanvasImage, Point, Renderable, Stroke, Text, TextColor, TextSize},
    state::State,
};

/// The observable drawing state used by replay tests.
///
/// This is deliberately separate from the persistence format. Internal details such as slot-map
/// keys, undo action variants, file paths, and transient input state must not invalidate a replay
/// test when they change.
#[derive(Debug, Serialize, PartialEq)]
pub struct StateSnapshot<'a> {
    things: Vec<SnapshotThing<'a>>,
    undo_depth: usize,
    redo_depth: usize,
    graveyard_size: usize,
    camera: SnapshotCamera,
    background_color: Color,
    foreground_color: Color,
    text_size: TextSize,
    text_color: TextColor,
    locations: &'a [crate::document::Location],
}

#[derive(Debug, Serialize, PartialEq)]
enum SnapshotThing<'a> {
    Stroke(SnapshotStroke<'a>),
    Text(SnapshotText<'a>),
    Image(SnapshotImage<'a>),
    Card(SnapshotCard<'a>),
}

#[derive(Debug, Serialize, PartialEq)]
struct SnapshotStroke<'a> {
    points: &'a [Point],
    color: Color,
    brush_size: f32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    straight: bool,
}

impl<'a> From<&'a Stroke> for SnapshotStroke<'a> {
    fn from(stroke: &'a Stroke) -> Self {
        Self {
            points: &stroke.points,
            color: stroke.color,
            brush_size: stroke.brush_size,
            straight: stroke.straight,
        }
    }
}

#[derive(Debug, Serialize, PartialEq)]
struct SnapshotText<'a> {
    content: &'a str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    markdown: bool,
    position: Option<Vector2>,
    size: TextSize,
    color: TextColor,
    #[serde(skip_serializing_if = "Option::is_none")]
    font: Option<crate::document::Typeface>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scale: Option<f32>,
}

impl<'a> From<&'a Text> for SnapshotText<'a> {
    fn from(text: &'a Text) -> Self {
        Self {
            content: &text.content,
            markdown: text.markdown,
            position: text.position,
            size: text.size,
            color: text.color,
            font: (text.font != crate::document::Typeface::Pixel).then_some(text.font),
            scale: (text.scale != 1.).then_some(text.scale),
        }
    }
}

#[derive(Debug, Serialize, PartialEq)]
struct SnapshotImage<'a> {
    rect: Rectangle,
    png_data: &'a [u8],
}

impl<'a> From<&'a CanvasImage> for SnapshotImage<'a> {
    fn from(image: &'a CanvasImage) -> Self {
        Self {
            rect: image.rect,
            png_data: &image.png_data,
        }
    }
}

#[derive(Debug, Serialize, PartialEq)]
struct SnapshotCard<'a> {
    rect: Rectangle,
    kind: &'static str,
    title: &'a str,
}

#[derive(Debug, Serialize, PartialEq)]
struct SnapshotCamera {
    offset: Vector2,
    target: Vector2,
    rotation: f32,
    zoom: f32,
}

impl<'a> From<&'a State> for StateSnapshot<'a> {
    fn from(state: &'a State) -> Self {
        let things = state
            .drawing
            .things()
            .map(|(_, thing)| match &thing.kind {
                Renderable::Stroke(stroke) => SnapshotThing::Stroke(stroke.into()),
                Renderable::Text(text) => SnapshotThing::Text(text.into()),
                Renderable::Image(image) => SnapshotThing::Image(image.into()),
                Renderable::Card(card) => SnapshotThing::Card(SnapshotCard {
                    rect: card.rect,
                    kind: card.target.kind_label(),
                    title: card.target.title(),
                }),
            })
            .collect();

        let (undo_depth, redo_depth, graveyard_size) = state.drawing.history_counts();
        Self {
            things,
            undo_depth,
            redo_depth,
            graveyard_size,
            camera: SnapshotCamera {
                offset: state.camera.offset,
                target: state.camera.target,
                rotation: state.camera.rotation,
                zoom: state.camera.zoom,
            },
            background_color: state.drawing.background_color.0,
            foreground_color: state.foreground_color.0,
            text_size: state.text_size,
            text_color: state.text_color,
            locations: &state.drawing.locations,
        }
    }
}

pub fn save(state: &State, path: &Path) -> Result<(), std::io::Error> {
    let output = serde_json::to_string_pretty(&StateSnapshot::from(state))?;
    let mut file = File::create(path)?;
    file.write_all(output.as_bytes())?;
    file.write_all(b"\n")
}
