use std::fmt::Display;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use raylib::{
    color::Color,
    ffi,
    math::{Rectangle, Vector2},
};
use serde::{Deserialize, Serialize};
use slotmap::new_key_type;

use crate::geometry::rvec2;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct TextColor(pub Color);

impl Default for TextColor {
    fn default() -> Self {
        Self(Color::BLACK)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct TextSize(pub u32);
impl Default for TextSize {
    fn default() -> Self {
        Self(50)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Point {
    pub x: f32,
    pub y: f32,
}

impl From<&Point> for ffi::Vector2 {
    fn from(val: &Point) -> Self {
        ffi::Vector2 { x: val.x, y: val.y }
    }
}

impl Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let display_str = format!("{},{}", self.x, self.y);
        f.write_str(&display_str)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Stroke {
    pub points: Vec<Point>,
    pub color: Color,
    pub brush_size: f32,
    #[serde(default)]
    pub straight: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub enum Renderable {
    Stroke(Stroke),
    Text(Text),
    Image(CanvasImage),
    Card(crate::card::Card),
}

/// A pasted image is positioned and selected like every other renderable. The compressed PNG is
/// embedded in the drawing so a save remains a single portable file; only the GPU texture is kept
/// outside serialized state.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct CanvasImage {
    pub rect: Rectangle,
    #[serde(with = "base64_bytes")]
    pub png_data: std::sync::Arc<[u8]>,
}

mod base64_bytes {
    use super::*;
    use serde::de::Error as _;

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&BASE64.encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<std::sync::Arc<[u8]>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        BASE64
            .decode(encoded)
            .map(Into::into)
            .map_err(D::Error::custom)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Thing {
    pub kind: Renderable,
}

#[derive(Debug, Copy, Clone)]
pub struct BoundingBox2D {
    // Looks like Raylib doesn't like negative widths or heights for rectangle
    // drawing https://github.com/raysan5/raylib/issues/671, so we just keep track of the points
    // that we can convert to a rectangle later
    pub min: Vector2,
    pub max: Vector2,
}

impl BoundingBox2D {
    /// Enclose two object bounds, whose corners are already ordered.
    pub fn union(self, other: Self) -> Self {
        Self {
            min: rvec2(self.min.x.min(other.min.x), self.min.y.min(other.min.y)),
            max: rvec2(self.max.x.max(other.max.x), self.max.y.max(other.max.y)),
        }
    }

    fn from_rect(rect: Rectangle) -> Self {
        Self {
            min: rvec2(rect.x, rect.y),
            max: rvec2(rect.x + rect.width, rect.y + rect.height),
        }
    }

    pub fn rect(&self) -> Rectangle {
        let x = self.min.x.min(self.max.x);
        let y = self.min.y.min(self.max.y);
        let width = (self.min.x - self.max.x).abs();
        let height = (self.min.y - self.max.y).abs();

        Rectangle {
            x,
            y,
            width,
            height,
        }
    }
}

impl Thing {
    pub fn translate(&mut self, offset: Vector2) {
        self.map_positions(|_, p| p + offset);
    }

    pub(crate) fn map_positions(&mut self, mut map: impl FnMut(usize, Vector2) -> Vector2) {
        let mut apply = |i, x: &mut f32, y: &mut f32| {
            let p = map(i, Vector2::new(*x, *y));
            (*x, *y) = (p.x, p.y);
        };
        match &mut self.kind {
            Renderable::Stroke(stroke) => {
                for (i, point) in stroke.points.iter_mut().enumerate() {
                    apply(i, &mut point.x, &mut point.y);
                }
            }
            Renderable::Text(text) => {
                if let Some(p) = &mut text.position {
                    apply(0, &mut p.x, &mut p.y);
                }
            }
            Renderable::Image(image) => apply(0, &mut image.rect.x, &mut image.rect.y),
            Renderable::Card(card) => apply(0, &mut card.rect.x, &mut card.rect.y),
        }
    }

    pub(crate) fn editable_color(&self) -> Option<Color> {
        match &self.kind {
            Renderable::Stroke(stroke) => Some(stroke.color),
            Renderable::Text(text) => Some(text.color.0),
            _ => None,
        }
    }

    pub fn bounding_box(&self, measure_text: &impl Fn(&Text) -> Vector2) -> Option<BoundingBox2D> {
        match &self.kind {
            Renderable::Stroke(stroke) => {
                if stroke.points.is_empty() {
                    return None;
                }
                let (min_x, max_x, min_y, max_y) = stroke.points.iter().fold(
                    (
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                    ),
                    |(min_x, max_x, min_y, max_y), point| {
                        (
                            min_x.min(point.x),
                            max_x.max(point.x),
                            min_y.min(point.y),
                            max_y.max(point.y),
                        )
                    },
                );

                let radius = stroke.brush_size * 0.5;
                Some(BoundingBox2D {
                    min: rvec2(min_x - radius, min_y - radius),
                    max: rvec2(max_x + radius, max_y + radius),
                })
            }
            Renderable::Text(text) => {
                if let Some(position) = text.position {
                    let text_dimensions = measure_text(text);

                    return Some(BoundingBox2D {
                        min: position,
                        max: position + text_dimensions,
                    });
                }
                None
            }
            Renderable::Image(image) => Some(BoundingBox2D::from_rect(image.rect)),
            Renderable::Card(card) => Some(BoundingBox2D::from_rect(card.rect)),
        }
    }
}

impl Stroke {
    pub fn hits_path(&self, point: Vector2, tolerance: f32) -> bool {
        let radius = self.brush_size * 0.5 + tolerance;
        if let [p] = self.points.as_slice() {
            return point.distance(rvec2(p.x, p.y)) <= radius;
        }
        self.points.windows(2).any(|pair| {
            let a = rvec2(pair[0].x, pair[0].y);
            let v = rvec2(pair[1].x, pair[1].y) - a;
            let t = ((point - a).dot(v) / v.dot(v).max(f32::MIN_POSITIVE)).clamp(0., 1.);
            point.distance(a + v * t) <= radius
        })
    }

    pub fn new(color: Color, brush_size: f32) -> Self {
        let default_num_of_points = 30;
        Stroke {
            points: Vec::with_capacity(default_num_of_points),
            straight: false,
            color,
            brush_size,
        }
    }
}

new_key_type! { pub(crate) struct ThingKey; }

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub(crate) enum ResizeGeometry {
    Text { position: Vector2, size: TextSize },
    Image { rect: Rectangle },
    Card { rect: Rectangle },
    Stroke { points: Vec<Point>, brush_size: f32 },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub(crate) struct ResizeChange {
    pub key: ThingKey,
    pub before: ResizeGeometry,
    pub after: ResizeGeometry,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct MoveChange {
    pub key: ThingKey,
    // Only positions that cannot be recovered by subtraction need extra storage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undo_corrections: Vec<(usize, Vector2)>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) enum Action {
    Batch(Vec<Action>),
    AddThing(ThingKey),
    RemoveThing(ThingKey),
    AddGroup(Vec<ThingKey>),
    RemoveGroup(Vec<ThingKey>),
    ChangeGroups {
        before: Vec<Vec<ThingKey>>,
        after: Vec<Vec<ThingKey>>,
    },
    Restack(Vec<(ThingKey, i64, i64)>), // key, before, after
    MoveThings(Vec<ThingKey>, Vector2), // Legacy rounded translations.
    TranslateThings(Vec<MoveChange>, Vector2),
    ResizeThings(Vec<ResizeChange>),
    EditText {
        key: ThingKey,
        before: Text,
        after: Text,
    },
    StrokeColor { key: ThingKey, before: Color, after: Color },
    BoardMetadata {
        before: Box<crate::board_metadata::BoardMetadata>,
        after: Box<crate::board_metadata::BoardMetadata>,
    },
    BoardBackground {
        before: Color,
        after: Color,
    },
    AddLocation {
        index: usize,
        location: Location,
    },
    RenameLocation {
        index: usize,
        before: String,
        after: String,
    },
    SetLocationFavourite {
        index: usize,
        before: bool,
        after: bool,
    },
}

impl Action {
    pub(crate) fn history_label(&self) -> &'static str {
        match self {
            Self::Batch(actions) if actions.len() == 1 => actions[0].history_label(),
            Self::Batch(_) => "Batch edit",
            Self::AddThing(_) => "Add object",
            Self::RemoveThing(_) => "Remove object",
            Self::AddGroup(_) => "Add objects",
            Self::RemoveGroup(_) => "Remove objects",
            Self::ChangeGroups { after, .. } if after.is_empty() => "Ungroup objects",
            Self::ChangeGroups { .. } => "Group objects",
            Self::Restack(_) => "Reorder layers",
            Self::MoveThings(..) | Self::TranslateThings(..) => "Move objects",
            Self::ResizeThings(_) => "Resize objects",
            Self::EditText { .. } => "Edit text",
            Self::StrokeColor { .. } => "Change stroke colour",
            Self::BoardMetadata { .. } => "Edit board details",
            Self::BoardBackground { .. } => "Change background",
            Self::AddLocation { .. } => "Save location",
            Self::RenameLocation { .. } => "Rename location",
            Self::SetLocationFavourite { after: true, .. } => "Favourite location",
            Self::SetLocationFavourite { after: false, .. } => "Unfavourite location",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Text {
    pub content: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub markdown: bool,
    pub position: Option<Vector2>,
    #[serde(default)]
    pub size: TextSize,
    #[serde(default)]
    pub color: TextColor,
    #[serde(default = "legacy_pixel_font")]
    pub font: Typeface,
    /// World units per logical font pixel when the label was placed.
    #[serde(default = "unit_scale")]
    pub scale: f32,
}

/// Older drawings stored locations as just {x, y}.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Location {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub favourite: bool,
    pub x: f32,
    pub y: f32,
    #[serde(default = "unit_scale", skip_serializing_if = "is_unit_scale")]
    pub zoom: f32,
}

fn is_unit_scale(value: &f32) -> bool {
    *value == 1.
}

impl Location {
    pub fn new(center: Vector2, zoom: f32) -> Self {
        Self {
            name: String::new(),
            favourite: false,
            x: center.x,
            y: center.y,
            zoom,
        }
    }
}

fn unit_scale() -> f32 {
    1.
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Typeface {
    Pixel,
    #[default]
    Plex,
    PlexSerif,
    PlexMono,
}

pub(crate) fn legacy_pixel_font() -> Typeface {
    Typeface::Pixel
}

#[test]
fn missing_saved_font_still_uses_pixel_but_new_text_uses_plex() {
    assert_eq!(crate::state::State::default().font, Typeface::Plex);
    let loaded: Text = serde_json::from_value(serde_json::json!({"content":"text", "position":null})).unwrap();
    assert_eq!(loaded.font, Typeface::Pixel);
}

impl Typeface {
    pub(crate) const ALL: [Self; 4] = [Self::Pixel, Self::Plex, Self::PlexSerif, Self::PlexMono];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Pixel => "Pixel",
            Self::Plex => "Plex Sans",
            Self::PlexSerif => "Plex Serif",
            Self::PlexMono => "Plex Mono",
        }
    }
}
