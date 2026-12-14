use std::collections::HashMap;

use crate::canvas::{selection_handle, Canvas, TextDraft};
use crate::document::{Renderable, Stroke, Text, Thing, ThingKey};
use crate::drawing::Drawing;
use crate::gui::debug_draw_center_crosshair;
use crate::state::{Brush, Mode, State, Tool};
use log::error;
use raylib::color::Color;
use raylib::drawing::{RaylibDraw, RaylibDrawHandle, RaylibMode2D, RaylibMode2DExt};
use raylib::math::{rrect, rvec2, Rectangle, Vector2};
use raylib::text::{RaylibFont, WeakFont};
use raylib::texture::{Image, Texture2D};
use raylib::{RaylibHandle, RaylibThread};

fn draw_stroke(drawing: &mut RaylibMode2D<RaylibDrawHandle>, stroke: &Stroke, brush_size: f32) {
    draw_stroke_at_offset(drawing, stroke, brush_size, Vector2::zero());
}

fn draw_stroke_at_offset(
    drawing: &mut RaylibMode2D<RaylibDrawHandle>,
    stroke: &Stroke,
    brush_size: f32,
    offset: Vector2,
) {
    if stroke.points.is_empty() {
        return;
    }

    if stroke.straight {
        for pair in stroke.points.windows(2) {
            let a = rvec2(pair[0].x, pair[0].y) + offset;
            let b = rvec2(pair[1].x, pair[1].y) + offset;
            drawing.draw_line_ex(a, b, brush_size, stroke.color);
            drawing.draw_circle_v(a, brush_size / 2., stroke.color);
        }
        return;
    }
    let points: Vec<Vector2> = stroke
        .points
        .iter()
        .map(|p| rvec2(p.x + offset.x, p.y + offset.y))
        .collect();
    drawing.draw_spline_basis(&points, brush_size, stroke.color);
}

use crate::document::Typeface;

pub(crate) struct CanvasFonts<'a> {
    pub pixel: WeakFont,
    pub plex: &'a raylib::text::Font,
}

trait CanvasFace: AsRef<raylib::ffi::Font> {
    fn measure_text(&self, text: &str, size: f32, spacing: f32) -> Vector2;
}
impl<T: RaylibFont> CanvasFace for T {
    fn measure_text(&self, text: &str, size: f32, spacing: f32) -> Vector2 {
        RaylibFont::measure_text(self, text, size, spacing)
    }
}

impl CanvasFonts<'_> {
    fn get(&self, face: Typeface) -> &dyn CanvasFace {
        match face {
            Typeface::Pixel => &self.pixel,
            Typeface::Plex => self.plex,
        }
    }
}

fn spacing(face: Typeface, size: f32) -> f32 {
    match face {
        Typeface::Pixel => (size / 10.0).floor(),
        Typeface::Plex => 0.0,
    }
}

fn draw_thing_at_offset(
    fonts: &CanvasFonts,
    drawing: &mut RaylibMode2D<RaylibDrawHandle>,
    thing: &Thing,
    offset: Vector2,
    image_texture: Option<&Texture2D>,
) {
    match &thing.kind {
        Renderable::Stroke(stroke) => {
            draw_stroke_at_offset(drawing, stroke, stroke.brush_size, offset);
        }
        Renderable::Text(text) => {
            if let Some(pos) = text.position {
                let offset_pos = Vector2 {
                    x: pos.x + offset.x,
                    y: pos.y + offset.y,
                };
                let size = text.size.0.max(10) as f32;
                drawing.draw_text_ex(
                    fonts.get(text.font),
                    &text.content,
                    offset_pos,
                    size,
                    spacing(text.font, size),
                    text.color.0,
                );
            }
        }
        Renderable::Image(image) => {
            if let Some(texture) = image_texture {
                let mut destination = image.rect;
                destination.x += offset.x;
                destination.y += offset.y;
                drawing.draw_texture_pro(
                    texture,
                    rrect(0, 0, texture.width, texture.height),
                    destination,
                    rvec2(0, 0),
                    0.0,
                    Color::WHITE,
                );
            }
        }
    }
}

fn draw_brush_marker(
    drawing: &mut RaylibMode2D<RaylibDrawHandle>,
    drawing_pos: Vector2,
    brush: &Brush,
) {
    drawing.draw_circle_lines(
        drawing_pos.x as i32,
        drawing_pos.y as i32,
        // Draw circle wants radius
        brush.brush_size / 2.0,
        Color::BLACK,
    );
}

fn draw_bounding_boxes(
    drawing: &Drawing,
    drawing_camera: &mut RaylibMode2D<'_, RaylibDrawHandle<'_>>,
    font: &CanvasFonts,
) {
    for (_, thing) in drawing.things() {
        let bounding_box = thing
            .bounding_box(&|text| measure_canvas_text(font, text))
            .unwrap();
        drawing_camera.draw_rectangle_lines_ex(bounding_box.rect(), 1.0, Color::PURPLE);
    }
}

/// Full glyph width for picking and editing, including Raylib DrawText spacing.
pub(crate) fn measure_drawn_text(font: &CanvasFonts, text: &Text) -> Vector2 {
    let size = text.size.0.max(10) as f32;
    font.get(text.font)
        .measure_text(&text.content, size, spacing(text.font, size))
}

pub(crate) fn measure_canvas_text(font: &CanvasFonts, text: &Text) -> Vector2 {
    font.get(text.font)
        .measure_text(&text.content, text.size.0 as f32, 0.0)
}

#[derive(Clone, Copy, PartialEq)]
enum RenderLayer {
    Image,
    Text,
    Stroke,
}

const RENDER_LAYERS: [RenderLayer; 3] =
    [RenderLayer::Image, RenderLayer::Text, RenderLayer::Stroke];

impl Renderable {
    fn render_layer(&self) -> RenderLayer {
        match self {
            Self::Image(_) => RenderLayer::Image,
            Self::Text(_) => RenderLayer::Text,
            Self::Stroke(_) => RenderLayer::Stroke,
        }
    }
}

pub(crate) struct CanvasView {
    pub position: Vector2,
    pub show_brush: bool,
    pub show_text: bool,
    pub debugging: bool,
}

#[derive(Default)]
pub(crate) struct CanvasRenderer {
    textures: HashMap<ThingKey, (usize, Texture2D)>,
}

impl CanvasRenderer {
    pub(crate) fn draw(
        &self,
        drawing: &mut RaylibDrawHandle,
        font: &CanvasFonts,
        state: &State,
        canvas: &Canvas,
        brush: &Brush,
        cursor: CanvasView,
    ) {
        let screen_width = drawing.get_screen_width();
        let screen_height = drawing.get_screen_height();
        let measure_text = |text: &Text| measure_canvas_text(font, text);
        let move_offset = canvas.move_offset();
        let editing = canvas.text().and_then(|draft| draft.target);
        let camera_view_boundary = rrect(
            state.camera.offset.x / state.camera.zoom + state.camera.target.x
                - screen_width as f32 / state.camera.zoom,
            state.camera.offset.y / state.camera.zoom + state.camera.target.y
                - (screen_height as f32 / state.camera.zoom),
            screen_width as f32 / state.camera.zoom,
            screen_height as f32 / state.camera.zoom,
        );

        let mut drawing_camera = drawing.begin_mode2D(state.camera);

        drawing_camera.clear_background(state.drawing.background_color.0);

        // Render from back to front. Each pass preserves insertion order within its layer
        // and avoids allocating or sorting a render list every frame.
        for layer in RENDER_LAYERS {
            for (thing_key, thing) in state.drawing.things() {
                if Some(thing_key) == editing || thing.kind.render_layer() != layer {
                    continue;
                }

                let is_dragging_selected = state.mode == Mode::UsingTool(Tool::Move)
                    && move_offset.is_some()
                    && state.selected_things.contains(&thing_key);
                if !is_dragging_selected && is_thing_in_camera_view(&camera_view_boundary, thing) {
                    draw_thing_at_offset(
                        font,
                        &mut drawing_camera,
                        thing,
                        Vector2::zero(),
                        self.textures.get(&thing_key).map(|(_, texture)| texture),
                    );
                }
            }
        }

        // Debug and selection decoration are overlays and should not be covered by content.
        if cursor.debugging {
            draw_bounding_boxes(&state.drawing, &mut drawing_camera, font);
        }
        if move_offset.is_none() {
            for selected_key in &state.selected_things {
                if let Some(thing) = state.drawing.thing(*selected_key) {
                    if let Some(bounds) = thing.bounding_box(&measure_text) {
                        drawing_camera.draw_rectangle_lines_ex(bounds.rect(), 1.0, Color::DARKRED);
                    }
                }
            }
        }

        if let Some(drag_box) = state.mouse_drag_box {
            drawing_camera.draw_rectangle_lines_ex(drag_box.rect(), 1.0, Color::TEAL);
        }

        // Draw move preview when dragging selected items
        if state.mode == Mode::UsingTool(Tool::Move) {
            if let Some(move_diff) = move_offset {
                // Keep the same back-to-front ordering in the move preview.
                for layer in RENDER_LAYERS {
                    for selected_key in &state.selected_things {
                        if let Some(thing) = state.drawing.thing(*selected_key) {
                            if thing.kind.render_layer() == layer {
                                draw_thing_at_offset(
                                    font,
                                    &mut drawing_camera,
                                    thing,
                                    move_diff,
                                    self.textures.get(selected_key).map(|(_, texture)| texture),
                                );
                            }
                        }
                    }
                }

                // Draw bounding boxes for the preview
                for selected_key in &state.selected_things {
                    if let Some(thing) = state.drawing.thing(*selected_key) {
                        if let Some(mut bbox) = thing.bounding_box(&measure_text) {
                            // Offset the bounding box to show preview position
                            bbox.min.x += move_diff.x;
                            bbox.min.y += move_diff.y;
                            bbox.max.x += move_diff.x;
                            bbox.max.y += move_diff.y;
                            drawing_camera.draw_rectangle_lines_ex(bbox.rect(), 1.0, Color::LIME);
                        }
                    }
                }
            }

            if move_offset.is_none() {
                if let Some((_, handle)) = selection_handle(state, &measure_text) {
                    drawing_camera.draw_rectangle_rec(handle, Color::DARKRED);
                }
            }
        }

        if let Some(stroke) = canvas.stroke() {
            draw_stroke(&mut drawing_camera, stroke, stroke.brush_size);
        }

        // Draw "world space" GUI elements for the current mode
        if state.mode == Mode::UsingTool(Tool::Brush) && cursor.show_brush {
            draw_brush_marker(&mut drawing_camera, cursor.position, brush);
        }

        if state.mode == Mode::UsingTool(Tool::Text) && cursor.show_text {
            let size = state.text_size.0.max(10) as f32;
            drawing_camera.draw_text_ex(
                font.get(state.font),
                "Your text here",
                cursor.position,
                size,
                spacing(state.font, size),
                state.text_color.0,
            );
        }

        if let Some(draft) = canvas.text() {
            draw_text_draft(&mut drawing_camera, font, draft, state);
        }

        if cursor.debugging {
            debug_draw_center_crosshair(&mut drawing_camera, state, screen_width, screen_height);
        }
    }

    pub(crate) fn sync_textures(
        &mut self,
        drawing: &Drawing,
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
    ) {
        self.textures.retain(|key, _| {
            matches!(
                drawing.thing(*key).map(|thing| &thing.kind),
                Some(Renderable::Image(_))
            )
        });

        for (key, thing) in drawing.things() {
            let Renderable::Image(canvas_image) = &thing.kind else {
                continue;
            };
            // SlotMap keys can be reused when a different drawing is loaded. The allocation identity
            // lets us invalidate that key without hashing every embedded image on every frame.
            let data_identity = canvas_image.png_data.as_ptr() as usize;
            if self
                .textures
                .get(&key)
                .is_some_and(|(cached_identity, _)| *cached_identity == data_identity)
            {
                continue;
            }

            let image = match Image::load_image_from_mem(".png", &canvas_image.png_data) {
                Ok(image) => image,
                Err(err) => {
                    error!("Could not decode pasted image: {err}");
                    continue;
                }
            };
            match rl.load_texture_from_image(thread, &image) {
                Ok(texture) => {
                    self.textures.insert(key, (data_identity, texture));
                }
                Err(err) => error!("Could not upload pasted image to the GPU: {err}"),
            }
        }
    }
}

fn draw_text_draft(
    drawing: &mut impl RaylibDraw,
    fonts: &CanvasFonts,
    draft: &TextDraft,
    state: &State,
) {
    let Some(pos) = draft.text.position else {
        return;
    };
    let size = state.text_size.0.max(10) as f32;
    let font = fonts.get(state.font);
    let spacing = spacing(state.font, size);
    let content = &draft.text.content;
    let extent = font.measure_text(content, size, spacing);
    let line_width = (extent.x + spacing).max(size / 2.0);
    let ink = Color::new(0, 67, 206, 255);
    let pad = (4.0 / state.camera.zoom).min(size / 2.0);
    let frame = rrect(
        pos.x - pad,
        pos.y - pad,
        line_width + 2.0 * pad,
        extent.y.max(size) + 2.0 * pad,
    );
    if draft.target.is_some() || draft.select_all {
        let background = if draft.select_all {
            ink
        } else {
            state.drawing.background_color.0
        };
        drawing.draw_rectangle_rec(frame, background);
        drawing.draw_rectangle_lines_ex(frame, 2.0 / state.camera.zoom, ink);
    }
    drawing.draw_text_ex(
        font,
        content,
        pos,
        size,
        spacing,
        if draft.select_all {
            Color::WHITE
        } else {
            state.text_color.0
        },
    );
    if !draft.select_all {
        let before = &content[..draft.cursor];
        let line = before.bytes().filter(|&byte| byte == b'\n').count();
        let prefix = before.rsplit('\n').next().unwrap_or_default();
        let offset_x = if prefix.is_empty() {
            0.0
        } else {
            font.measure_text(prefix, size, spacing).x + spacing
        };
        // Raylib's default line gap is two world pixels.
        let y = pos.y + line as f32 * (size + 2.0);
        let x = pos.x + offset_x;
        drawing.draw_line_ex(
            rvec2(x, y),
            rvec2(x, y + size),
            2.0 / state.camera.zoom,
            ink,
        );
    }
}

fn is_thing_in_camera_view(camera_boundary: &Rectangle, thing: &Thing) -> bool {
    match &thing.kind {
        Renderable::Image(image) => camera_boundary.check_collision_recs(&image.rect),
        Renderable::Text(text) => text.position.is_some_and(|position| {
            let approximate_bounds = rrect(
                position.x,
                position.y,
                (text.size.0 as usize * text.content.len()) as f32,
                text.size.0 as f32,
            );
            camera_boundary.check_collision_recs(&approximate_bounds)
        }),
        Renderable::Stroke(stroke) => is_stroke_in_camera_view(camera_boundary, stroke),
    }
}

fn is_stroke_in_camera_view(camera_boundary: &Rectangle, stroke: &Stroke) -> bool {
    for point in &stroke.points {
        if camera_boundary.check_collision_point_rec(point) {
            return true;
        }
    }
    return false;
}
