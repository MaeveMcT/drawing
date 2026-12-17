use std::collections::HashMap;

use crate::canvas::{selection_bounds, selection_handle, Canvas, TextDraft};
use crate::document::{Renderable, Text, Thing, ThingKey};
use crate::geometry::Camera2D;
mod ink;
mod markdown;
mod selection;
use ink::{Ink, WideMesh};
use markdown::Markdown;
use crate::drawing::Drawing;
use crate::geometry::{rrect, rvec2};
use crate::gui::{debug_draw_center_crosshair, text::{TextFace, TextFonts}};
use crate::state::{Brush, Mode, State, Tool};
use log::error;
use raylib::color::Color;
use raylib::drawing::RaylibTextureModeExt;
use raylib::drawing::{RaylibDraw, RaylibDrawHandle, RaylibMode2DExt};
use raylib::math::{Rectangle, Vector2};
use raylib::text::{Font, WeakFont};
use raylib::texture::{Image, RaylibRenderTexture2D, RenderTexture2D, Texture2D};
use raylib::{RaylibHandle, RaylibThread};

/// Read the current canvas after drawing it, before overlays and the buffer swap.
pub(crate) fn sample_canvas_pixel(
    drawing: &RaylibDrawHandle,
    thread: &RaylibThread,
    position: Vector2,
) -> Color {
    // SAFETY: An active draw handle guarantees the render context is current.
    // Raylib's screen readback does not flush pending draw calls itself.
    unsafe { raylib::ffi::rlDrawRenderBatchActive() };
    let image = drawing.load_image_from_screen(thread);
    // Mouse coordinates are logical pixels; readback uses framebuffer pixels.
    let pixel = |coord: f32, screen_size: i32, image_size: i32| {
        ((coord * image_size as f32 / screen_size as f32) as i32).clamp(0, image_size - 1)
    };
    image.get_color(
        pixel(position.x, drawing.get_screen_width(), image.width),
        pixel(position.y, drawing.get_screen_height(), image.height),
    )
}

use crate::document::Typeface;

pub(crate) struct CanvasFonts<'a> {
    pub pixel: WeakFont,
    pub plex: &'a raylib::text::Font,
    pub plex_serif: &'a raylib::text::Font,
    pub plex_mono: &'a raylib::text::Font,
    pub plex_bold: &'a Font,
    pub plex_italic: &'a Font,
    pub plex_bold_italic: &'a Font,
    pub emoji: &'a Font,
}

impl CanvasFonts<'_> {
    fn get(&self, face: Typeface) -> &dyn TextFace {
        match face {
            Typeface::Pixel => &self.pixel,
            Typeface::Plex => self.plex,
            Typeface::PlexSerif => self.plex_serif,
            Typeface::PlexMono => self.plex_mono,
        }
    }
}

fn spacing(face: Typeface, size: f32) -> f32 {
    match face {
        Typeface::Pixel => (size / 10.0).floor(),
        _ => 0.0,
    }
}

struct Label<'a> {
    fonts: TextFonts<'a>,
    size: f32,
    spacing: f32,
    line_height: f32,
}

impl<'a> Label<'a> {
    fn new(fonts: &'a CanvasFonts, face: Typeface, size: u32, scale: f32) -> Self {
        let text_fonts = TextFonts { primary: fonts.get(face), emoji: Some(fonts.emoji) };
        Self::with_fonts(text_fonts, face, size, scale)
    }

    fn with_fonts(fonts: TextFonts<'a>, face: Typeface, size: u32, scale: f32) -> Self {
        let size = size.max(10) as f32;
        Self {
            fonts,
            size: size * scale,
            spacing: spacing(face, size) * scale,
            line_height: (size + 2.) * scale,
        }
    }

    // Test legibility in logical pixels, but draw alongside ink in framebuffer pixels.
    fn projected(mut self, logical_zoom: f32, framebuffer_zoom: f32) -> Option<Self> {
        if self.size * logical_zoom < 4. {
            return None;
        }
        self.size *= framebuffer_zoom;
        self.spacing *= framebuffer_zoom;
        self.line_height *= framebuffer_zoom;
        Some(self)
    }

    // Use the same lines for measurement and rendering. Raylib's multiline
    // measurement counts spacing separately from advances, and its newline
    // gap is fixed in world units rather than scaling with the label.
    fn lines<'b>(&self, content: &'b str) -> impl Iterator<Item = (f32, &'b str)> {
        content
            .split('\n')
            .enumerate()
            .map(move |(index, line)| (self.line_y(index), line))
    }

    fn line_y(&self, index: usize) -> f32 {
        index as f32 * self.line_height
    }

    fn line_width(&self, line: &str) -> f32 {
        self.fonts.width(line, self.size, self.spacing)
    }

    fn measure(&self, content: &str) -> Vector2 {
        let mut width: f32 = 0.;
        let mut bottom = self.size;
        for (y, line) in self.lines(content) {
            width = width.max(self.line_width(line));
            bottom = y + self.size;
        }
        rvec2(width, bottom)
    }

    fn draw(&self, drawing: &mut impl RaylibDraw, content: &str, pos: Vector2, color: Color) {
        for (y, line) in self.lines(content) {
            self.fonts.draw(
                drawing,
                line,
                rvec2(pos.x, pos.y + y),
                self.size,
                self.spacing,
                color,
            );
        }
    }
}

#[cfg(test)]
mod text_tests {
    use super::*;
    use std::borrow::Cow;

    struct TestFace;

    impl AsRef<raylib::ffi::Font> for TestFace {
        fn as_ref(&self) -> &raylib::ffi::Font {
            panic!("layout should not need a GPU font")
        }
    }

    impl TextFace for TestFace {
        fn supports(&self, ch: char) -> bool { ch != '🙂' }

        fn display<'a>(&self, text: &'a str) -> Cow<'a, str> {
            if text.contains('🙂') {
                Cow::Owned(text.replace('🙂', "[U+1F642]"))
            } else {
                Cow::Borrowed(text)
            }
        }

        fn advance(&self, text: &str, size: f32, spacing: f32) -> f32 {
            assert!(!text.contains('\n'));
            let advance: f32 = text.chars().map(|ch| if ch == 'W' { 1. } else { 0.25 }).sum();
            let gaps = text.chars().count().saturating_sub(1);
            advance * size + gaps as f32 * spacing
        }
    }

    #[test]
    fn overview_label_cutoff_uses_scaled_font_size_not_dpi_or_line_count() {
        let label = || Label::with_fonts(
            TextFonts { primary: &TestFace, emoji: None }, Typeface::Pixel, 20, 0.5,
        );
        assert!(label().projected(0.39, 0.78).is_none());
        let visible = label().projected(0.4, 0.8).unwrap();
        let delta = visible.measure("WW\nW") - label().measure("WW\nW") * 0.8;
        assert!(delta.x.abs() < 0.001 && delta.y.abs() < 0.001);
    }

    #[test]
    fn canvas_label_measures_each_display_line_at_the_drawn_size_and_spacing() {
        let fonts = TextFonts { primary: &TestFace, emoji: None };
        let label = Label::with_fonts(fonts, Typeface::Pixel, 6, 0.5);
        // The widest line and the line with the most characters differ.
        assert_eq!(label.measure("WWW\niiiiiiii\n"), rvec2(16., 17.));
        assert_eq!(label.measure("🙂"), rvec2(15.25, 5.));
        assert_eq!(label.measure("\n"), rvec2(0., 11.));
    }
}

// Resolve overview detail and selection membership once, in stacking order.
// A move changes only the offset, not which marks are above which objects.
#[derive(Clone, Copy)]
enum Paint {
    Mark(Rectangle, Color),
    Object(ThingKey),
}

#[derive(Clone, Copy)]
struct PaintItem {
    paint: Paint,
    moving: bool,
    rebased: bool,
}

fn draw_thing_at_offset(
    ink: &mut Ink,
    fonts: &CanvasFonts,
    drawing: &mut impl RaylibDraw,
    thing: &Thing,
    offset: Vector2,
    image_texture: Option<&Texture2D>,
) {
    match &thing.kind {
        Renderable::Stroke(stroke) => ink.draw(drawing, stroke, offset),
        Renderable::Text(text) => {
            if let Some(pos) = text.position {
                let label = Label::new(fonts, text.font, text.size.0, text.scale);
                if let Some(label) = label.projected(ink.logical_zoom, ink.camera.zoom) {
                    let pos = ink.project(pos, offset);
                    if text.markdown {
                        Markdown::new(fonts, text.font, text.size.0, text.scale * ink.camera.zoom, &text.content)
                            .draw(drawing, pos, text.color.0);
                    } else {
                        label.draw(drawing, &text.content, pos, text.color.0);
                    }
                }
            }
        }
        Renderable::Card(card) => draw_card(drawing, fonts, card, offset),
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

fn draw_card(
    drawing: &mut impl RaylibDraw,
    fonts: &CanvasFonts,
    card: &crate::card::Card,
    offset: Vector2,
) {
    use crate::gui::{BORDER, FOCUS, SURFACE, TEXT};
    let mut rect = card.rect;
    rect.x += offset.x;
    rect.y += offset.y;
    let media = crate::media::AVAILABLE && card.target.media_kind().is_some();
    let scale = if media {
        crate::media::Controls::new(rect).scale
    } else if card.preview_rect().is_some() {
        rect.width / crate::card::Card::PREVIEW_WIDTH
    } else {
        rect.height / 64.
    };
    if !scale.is_finite() || scale <= 0. {
        return;
    }
    drawing.draw_rectangle_rec(rect, SURFACE);
    drawing.draw_rectangle_lines_ex(rect, scale, BORDER);
    drawing.draw_rectangle_rec(rrect(rect.x, rect.y, 3. * scale, rect.height), FOCUS);
    let label = Label::new(fonts, Typeface::Plex, 14, scale);
    let title_font = Label::new(fonts, Typeface::Plex, 19, scale);
    let padded = rvec2(rect.x + 14. * scale, rect.y + 10. * scale);
    label.draw(drawing, card.target.kind_label(), padded, FOCUS);
    let mut chars = card.target.title().chars().filter(|ch| !ch.is_control());
    let mut title: String = chars.by_ref().take(80).collect();
    let mut max_width = rect.width - 28. * scale;
    if let Some(mut button) = card.fullscreen_button().filter(|_| crate::media::HTML_PREVIEW_AVAILABLE) {
        button.x += offset.x;
        button.y += offset.y;
        drawing.draw_rectangle_lines_ex(button, scale, FOCUS);
        label.draw(drawing, "Fullscreen", rvec2(button.x + 20. * scale, button.y + 12. * scale), FOCUS);
        max_width -= 128. * scale;
    }
    if chars.next().is_some() || title_font.measure(&title).x > max_width {
        let ellipsis = "...";
        let available = max_width - title_font.measure(ellipsis).x;
        while !title.is_empty() && title_font.measure(&title).x > available {
            title.pop();
        }
        title.push_str(ellipsis);
    }
    title_font.draw(drawing, &title, padded + rvec2(0., 22. * scale), TEXT);
    if let Some(mut body) = card.preview_rect() {
        body.x += offset.x;
        body.y += offset.y;
        drawing.draw_rectangle_lines_ex(body, scale, BORDER);
        label.draw(drawing, "Select tool: double-click header to toggle preview",
            rvec2(body.x + 16. * scale, body.y + 16. * scale), TEXT);
    }
    if media {
        draw_transport(
            drawing,
            fonts,
            rect,
            None,
            card.target.media_kind() == Some(crate::card::MediaKind::Video),
        );
    }
}

fn draw_transport(
    d: &mut impl RaylibDraw,
    fonts: &CanvasFonts,
    rect: Rectangle,
    media: Option<&crate::media::MediaView<'_>>,
    video: bool,
) {
    use crate::gui::{BORDER, FOCUS, SURFACE, TEXT};
    let controls = crate::media::Controls::new(rect);
    let s = controls.scale;
    if video && controls.picture.height >= 8. * s {
        d.draw_rectangle_rec(controls.picture, Color::new(28, 30, 35, 255));
        if let Some(texture) = media.and_then(|view| view.texture) {
            let size = rvec2(texture.width, texture.height);
            let ratio = (controls.picture.width / size.x).min(controls.picture.height / size.y);
            let w = size.x * ratio;
            let h = size.y * ratio;
            d.draw_texture_pro(
                texture,
                rrect(0, 0, size.x, size.y),
                rrect(
                    controls.picture.x + (controls.picture.width - w) / 2.,
                    controls.picture.y + (controls.picture.height - h) / 2.,
                    w,
                    h,
                ),
                Vector2::zero(),
                0.,
                Color::WHITE,
            );
        } else {
            let message = media
                .and_then(|view| view.message)
                .unwrap_or("Video preview");
            Label::new(fonts, Typeface::Plex, 14, s).draw(
                d,
                message,
                rvec2(controls.picture.x + 10. * s, controls.picture.y + 9. * s),
                SURFACE,
            );
        }
    }
    d.draw_rectangle_rec(controls.play, FOCUS);
    let label = Label::new(fonts, Typeface::Plex, 12, s);
    label.draw(
        d,
        if media.is_some_and(|view| view.playing) {
            "Pause"
        } else {
            "Play"
        },
        rvec2(controls.play.x + 7. * s, controls.play.y + 5. * s),
        SURFACE,
    );
    d.draw_rectangle_rec(controls.seek, SURFACE);
    let width = controls.seek.width;
    let y = controls.seek.y + 5. * s;
    d.draw_rectangle_rec(rrect(controls.seek.x, y, width, 2. * s), BORDER);
    let mut time = "--:-- / --:--".to_owned();
    if let Some(view) = media {
        if view.duration > 0. {
            let progress = (view.position / view.duration).clamp(0., 1.) as f32;
            d.draw_rectangle_rec(rrect(controls.seek.x, y, width * progress, 2. * s), FOCUS);
            d.draw_circle_v(
                rvec2(controls.seek.x + width * progress, y + s),
                3. * s,
                FOCUS,
            );
            let clock = |time: f64| {
                let t = time.max(0.) as u64;
                format!("{}:{:02}", t / 60, t % 60)
            };
            time = format!(
                "{} / {}",
                clock(view.position.min(view.duration)),
                clock(view.duration)
            );
        } else if let Some(message) = view.message {
            time = message.into();
        }
    }
    label.draw(
        d,
        &time,
        rvec2(controls.seek.x, controls.seek.y + 10. * s),
        TEXT,
    );
}

/// Canvas layout extent for hit-testing, culling and Live Board inspection.
pub(crate) fn measure_canvas_text(font: &CanvasFonts, text: &Text) -> Vector2 {
    if text.markdown {
        Markdown::new(font, text.font, text.size.0, text.scale, &text.content).extent
    } else {
        Label::new(font, text.font, text.size.0, text.scale).measure(&text.content)
    }
}


fn debug_kind(kind: &Renderable) -> &'static str {
    match kind {
        Renderable::Stroke(stroke) if stroke.straight => "Shape",
        Renderable::Stroke(_) => "Stroke",
        Renderable::Text(_) => "Text",
        Renderable::Image(_) => "Image",
        Renderable::Card(card) => card.target.kind_label(),
    }
}

pub(crate) struct CanvasView<'a> {
    pub position: Vector2,
    pub media: Option<crate::media::MediaView<'a>>,
    pub show_brush: bool,
    pub show_text: bool,
    pub show_bounds: bool,
}

#[derive(PartialEq)]
struct SurfaceKey {
    width: i32,
    height: i32,
    zoom: f32,
    rotation: f32,
    background: Color,
    editing: Option<ThingKey>,
}

#[derive(serde::Serialize)]
pub(crate) struct RenderStats {
    pub inventory: crate::spatial::Inventory,
    pub indexed: usize,
    pub visible: usize,
    pub textures: usize,
    pub scene: &'static str,
}

#[derive(Default)]
pub(crate) struct CanvasRenderer {
    reused: bool,
    selection: selection::Selection,
    index: crate::spatial::SpatialIndex,
    view: Option<Rectangle>,
    visible: Vec<ThingKey>,
    paint_order: Vec<ThingKey>,
    items: Vec<PaintItem>,
    moving: slotmap::SecondaryMap<ThingKey, ()>,
    surface: Option<RenderTexture2D>,
    surface_key: Option<SurfaceKey>,
    textures: HashMap<ThingKey, (usize, Texture2D)>,
    wide: HashMap<ThingKey, WideMesh>,
}

/// Keep the hover projection and its render caches separate from the live scene.
#[derive(Default)]
pub(crate) struct HistoryPreview {
    scene: Option<(u64, crate::history::HistoryId, State)>,
    renderer: CanvasRenderer,
    canvas: Canvas,
}

impl HistoryPreview {
    pub fn prepare(
        &mut self,
        source: &State,
        target: crate::history::HistoryId,
        font: &CanvasFonts,
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
    ) -> bool {
        let revision = source.drawing.revision();
        if self
            .scene
            .as_ref()
            .is_none_or(|(prior, _, _)| *prior != revision)
        {
            let Some(drawing) = source.drawing.preview_history(target) else {
                return false;
            };
            self.scene = Some((
                revision,
                target,
                State {
                    drawing,
                    ..State::default()
                },
            ));
            self.renderer = CanvasRenderer::default();
        }
        let (_, from, state) = self.scene.as_mut().unwrap();
        if *from != target {
            if !source
                .drawing
                .update_history_preview(&mut state.drawing, *from, target)
            {
                return false;
            }
            *from = target;
        }
        state.camera = source.camera;
        self.renderer.prepare(state, &self.canvas, font, rl, thread);
        true
    }

    pub fn draw(&self, drawing: &mut RaylibDrawHandle, font: &CanvasFonts, brush: &Brush) {
        let (_, _, state) = self.scene.as_ref().expect("prepared history preview");
        self.renderer.draw(
            drawing,
            font,
            state,
            &self.canvas,
            brush,
            CanvasView {
                position: Vector2::zero(),
                media: None,
                show_brush: false,
                show_text: false,
                show_bounds: false,
            },
        );
    }
}

#[derive(Debug, PartialEq)]
enum StrokeDetail {
    Skip,
    Mark,
    Full,
}

#[test]
fn overview_keeps_long_lines_and_restores_detail_on_zoom() {
    use StrokeDetail::*;
    let trace = rrect(0, 0, 64, 40);
    assert_eq!(stroke_detail(trace, 3., 0.045), Mark);
    assert_eq!(stroke_detail(trace, 3., 0.01), Skip);
    assert_eq!(stroke_detail(trace, 3., 1.), Full);
    assert_eq!(stroke_detail(rrect(0, 0, 1200, 3), 3., 0.045), Mark);
    assert_eq!(stroke_detail(rrect(0, 0, 1200, 900), 3., 0.045), Full);
}

#[test]
fn prepared_marks_keep_mixed_stacking_and_refresh_after_zoom() {
    use crate::document::{Point, Stroke};
    let mut state = State::default();
    let mut renderer = CanvasRenderer::default();
    for color in [Color::RED, Color::GREEN, Color::BLUE] {
        let mut stroke = Stroke::new(color, 3.);
        stroke.points.extend([Point { x: 0., y: 0. }, Point { x: 64., y: 40. }]);
        let key = state.drawing.add_thing_with_undo(Thing { kind: Renderable::Stroke(stroke) });
        renderer.index.update(key, state.drawing.thing(key), &|_| unreachable!());
        renderer.paint_order.push(key);
    }
    renderer.moving.insert(renderer.paint_order[0], ());
    renderer.moving.insert(renderer.paint_order[2], ());
    state.camera.zoom = 0.05;
    renderer.prepare_items(&state, None);
    let marks: Vec<_> = renderer.items.iter().map(|item| {
        let Paint::Mark(_, color) = item.paint else { panic!("expected an overview mark") };
        (color.r, color.g, color.b, item.moving)
    }).collect();
    assert_eq!(marks, [Color::RED, Color::GREEN, Color::BLUE].map(|c| {
        (c.r, c.g, c.b, c != Color::GREEN)
    }));
    state.camera.zoom = 1.;
    renderer.prepare_items(&state, None);
    assert_eq!(renderer.items.len(), 3);
    for (item, key) in renderer.items.iter().zip(&renderer.paint_order) {
        assert!(matches!(item.paint, Paint::Object(id) if id == *key));
    }
}

// Logical pixels keep the same overview on standard and HiDPI displays.
fn stroke_detail(bounds: Rectangle, brush: f32, zoom: f32) -> StrokeDetail {
    let major = bounds.width.max(bounds.height) * zoom;
    let minor = bounds.width.min(bounds.height) * zoom;
    if major < 1. {
        StrokeDetail::Skip
    } else if brush * zoom < 0.75 && (major <= 9. || minor <= 2.) {
        StrokeDetail::Mark
    } else {
        StrokeDetail::Full
    }
}

impl CanvasRenderer {
    pub(crate) fn prepared_index(&self) -> Option<&crate::spatial::SpatialIndex> {
        self.view.map(|_| &self.index)
    }

    pub fn stats(&self) -> RenderStats {
        RenderStats {
            inventory: self.index.inventory(),
            indexed: self.index.len(),
            visible: self.visible.len(),
            textures: self.textures.len(),
            scene: match (&self.surface, self.reused) {
                (None, _) => "direct",
                (Some(_), true) => "reused",
                (Some(_), false) => "rebuilt",
            },
        }
    }

    fn prepare_wide_ink(
        &mut self,
        state: &State,
        camera: Camera2D,
        view: Rectangle,
        frame: Rectangle,
    ) {
        // Ordinary strokes are cheaper as one strip. Moving previews change
        // offset even when prepare reuses the same camera and visible keys.
        if camera.rotation != 0. || frame.width <= 0. || frame.height <= 0. {
            self.wide.clear();
            return;
        }
        self.wide.retain(|id, mesh| {
            self.visible.binary_search(id).is_ok()
                && !self.moving.contains_key(*id)
                && mesh.reusable(camera, frame)
        });
        let mut ink = Ink::new(camera, view, state.camera.zoom);
        for i in (0..self.paint_order.len()).rev() {
            let id = self.paint_order[i];
            if self.moving.contains_key(id) {
                continue;
            }
            let Some(Thing { kind: Renderable::Stroke(stroke) }) = state.drawing.thing(id) else {
                continue;
            };
            if stroke.brush_size * camera.zoom < 128. {
                continue;
            }
            let mesh = self.wide.entry(id)
                .or_insert_with(|| WideMesh::build(&mut ink, stroke, frame));
            if mesh.opaque() {
                self.paint_order.drain(..i);
                break;
            }
        }
    }

    fn prepare_items(&mut self, state: &State, editing: Option<ThingKey>) {
        self.items.clear();
        for &key in &self.paint_order {
            let Some(thing) = state.drawing.thing(key) else { continue };
            let mut paint = Paint::Object(key);
            if let (Renderable::Stroke(stroke), Some(bounds)) = (&thing.kind, self.index.get(key)) {
                match stroke_detail(bounds, stroke.brush_size, state.camera.zoom) {
                    StrokeDetail::Skip => continue,
                    StrokeDetail::Mark => {
                        // Approximate coverage of a thin path, not a solid box.
                        let span = bounds.width.min(bounds.height);
                        let coverage = (2. * stroke.brush_size / span).min(1.);
                        let mut color = stroke.color;
                        color.a = (color.a as f32 * coverage) as u8;
                        paint = Paint::Mark(bounds, color);
                    }
                    StrokeDetail::Full => {}
                }
            }
            self.items.push(PaintItem {
                paint,
                moving: self.moving.contains_key(key),
                rebased: matches!(thing.kind, Renderable::Stroke(_) | Renderable::Text(_))
                    && editing != Some(key),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_objects(
        &self,
        drawing: &mut impl RaylibDraw,
        fonts: &CanvasFonts,
        state: &State,
        draft: Option<&TextDraft>,
        move_offset: Option<Vector2>,
        camera: Camera2D,
        ink: &mut Ink,
    ) {
        let mut objects = self.items.iter().copied().peekable();
        // Labels share ink's framebuffer coordinates so interleaving them doesn't
        // flush Raylib's batch. Drafts, images and cards still use world space.
        while let Some(&PaintItem { rebased, .. }) = objects.peek() {
            let mut pass = drawing.begin_mode2D(if rebased { ink.rebased_camera() } else { camera });
            while let Some(item) = objects.next_if(|next| next.rebased == rebased) {
                let offset = move_offset.filter(|_| item.moving).unwrap_or_default();
                let key = match item.paint {
                    Paint::Mark(bounds, color) => {
                        let pos = ink.project(rvec2(bounds.x, bounds.y), offset);
                        let size = rvec2(bounds.width, bounds.height) * ink.camera.zoom;
                        pass.draw_rectangle_rec(rrect(pos.x, pos.y, size.x, size.y), color);
                        continue;
                    }
                    Paint::Object(key) => key,
                };
                let Some(thing) = state.drawing.thing(key) else { continue };
                if let Some(draft) = draft.filter(|draft| draft.target == Some(key)) {
                    draw_text_draft(&mut pass, fonts, draft, state);
                    continue;
                }
                if let (Renderable::Stroke(stroke), Some(mesh)) = (&thing.kind, self.wide.get(&key)) {
                    mesh.draw(&mut pass, camera, stroke.color);
                    continue;
                }
                draw_thing_at_offset(ink, fonts, &mut pass, thing, offset,
                    self.textures.get(&key).map(|(_, texture)| texture));
            }
        }
    }

    pub(crate) fn draw(
        &self,
        drawing: &mut RaylibDrawHandle,
        font: &CanvasFonts,
        state: &State,
        canvas: &Canvas,
        brush: &Brush,
        cursor: CanvasView<'_>,
    ) {
        let screen_width = drawing.get_screen_width();
        let screen_height = drawing.get_screen_height();
        let move_offset = canvas.move_offset();
        drawing.clear_background(state.drawing.background_color.0);
        if let Some(surface) = &self.surface {
            let texture = surface.texture();
            drawing.draw_texture_pro(
                texture,
                rrect(0, 0, texture.width, -texture.height),
                rrect(0, 0, screen_width, screen_height),
                Vector2::zero(),
                0.,
                Color::WHITE,
            );
        }
        // Raylib 6.0 resets the window's HiDPI transform in BeginMode2D.
        // Scale only the drawing camera; input and world geometry stay logical.
        let scale = crate::desktop::framebuffer_scale(drawing);
        let mut camera = state.camera;
        camera.offset *= scale;
        camera.zoom *= scale;
        let mut ink = Ink::new(camera, self.view.expect("prepared viewport"), state.camera.zoom);
        if self.surface.is_none() {
            self.draw_objects(
                drawing,
                font,
                state,
                canvas.text(),
                move_offset,
                camera,
                &mut ink,
            );
        }

        // Debug and selection decoration are overlays and should not be covered by content.
        let pixel = state.units_per_pixel();
        if let Some(drag_box) = state.mouse_drag_box {
            drawing.begin_mode2D(camera).draw_rectangle_lines_ex(drag_box.rect(), pixel, Color::TEAL);
        }

        let mut drawing_camera = drawing.begin_mode2D(camera);
        if let Some(media) = &cursor.media {
            if let Some(Thing {
                kind: Renderable::Card(card),
            }) = state.drawing.thing(media.key)
            {
                let mut rect = card.rect;
                if let Some(offset) =
                    move_offset.filter(|_| state.selected_things.contains(&media.key))
                {
                    rect.x += offset.x;
                    rect.y += offset.y;
                }
                draw_transport(
                    &mut drawing_camera,
                    font,
                    rect,
                    Some(media),
                    card.target.media_kind() == Some(crate::card::MediaKind::Video),
                );
            }
        }

        if cursor.show_bounds {
            self.draw_debug_bounds(&mut drawing_camera, font, state, move_offset);
        }
        self.selection.draw(&mut drawing_camera, state, move_offset);

        if let Some(stroke) = canvas.stroke() {
            drop(drawing_camera);
            ink.draw(&mut drawing.begin_mode2D(ink.rebased_camera()), stroke, Vector2::zero());
            drawing_camera = drawing.begin_mode2D(camera);
        }

        // Draw "world space" GUI elements for the current mode
        if state.mode == Mode::UsingTool(Tool::Brush) && cursor.show_brush {
            drawing_camera.draw_circle_lines_v(
                cursor.position,
                brush.brush_size * pixel / 2.,
                Color::BLACK,
            );
        }

        if state.mode == Mode::UsingTool(Tool::Text) && cursor.show_text {
            Label::new(font, state.font, state.text_size.0, pixel).draw(
                &mut drawing_camera,
                "Your text here",
                cursor.position,
                state.text_color.0,
            );
        }

        if let Some(draft) = canvas.text().filter(|draft| draft.target.is_none()) {
            draw_text_draft(&mut drawing_camera, font, draft, state);
        }

        if cursor.show_bounds {
            debug_draw_center_crosshair(&mut drawing_camera, state, screen_width, screen_height);
        }
    }

    fn draw_debug_bounds(
        &self,
        d: &mut impl RaylibDraw,
        fonts: &CanvasFonts,
        state: &State,
        move_offset: Option<Vector2>,
    ) {
        let pixel = state.units_per_pixel();
        let label = Label::new(fonts, Typeface::Plex, 12, pixel);
        // Use the cached culling rectangles. Apply the same offset as the
        // move preview, without remeasuring any objects or changing the index.
        let stationary = self
            .visible
            .iter()
            .copied()
            .filter(|key| !self.moving.contains_key(*key))
            .map(|key| (key, Vector2::zero()));
        let moving = move_offset.into_iter().flat_map(|offset| {
            state
                .selected_things
                .iter()
                .copied()
                .filter(|key| self.moving.contains_key(*key))
                .map(move |key| (key, offset))
        });
        for (key, offset) in stationary.chain(moving) {
            let (Some(thing), Some(mut rect)) = (state.drawing.thing(key), self.index.get(key))
            else {
                continue;
            };
            rect.x += offset.x;
            rect.y += offset.y;
            d.draw_rectangle_lines_ex(rect, pixel, Color::PURPLE);
            let kind = debug_kind(&thing.kind);
            let badge = rrect(
                rect.x,
                rect.y - 18. * pixel,
                label.measure(kind).x + 8. * pixel,
                18. * pixel,
            );
            d.draw_rectangle_rec(badge, Color::DARKPURPLE);
            label.draw(
                d,
                kind,
                rvec2(badge.x + 4. * pixel, badge.y + 2. * pixel),
                Color::WHITE,
            );
        }
    }

    pub(crate) fn prepare(
        &mut self,
        state: &mut State,
        canvas: &Canvas,
        fonts: &CanvasFonts,
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
    ) {
        let width = rl.get_screen_width() as f32;
        let height = rl.get_screen_height() as f32;
        let corners = [
            rvec2(0, 0),
            rvec2(width, 0),
            rvec2(width, height),
            rvec2(0, height),
        ]
        .map(|p| rl.get_screen_to_world2D(p, state.camera));
        let xs = corners.map(|p| p.x);
        let ys = corners.map(|p| p.y);
        let min = |a: [f32; 4]| a.into_iter().fold(f32::INFINITY, f32::min);
        let max = |a: [f32; 4]| a.into_iter().fold(f32::NEG_INFINITY, f32::max);
        let view = rrect(min(xs), min(ys), max(xs) - min(xs), max(ys) - min(ys));
        let changes = state.drawing.take_changed();
        let layers_changed = state.drawing.take_layers_changed();
        let selection_changed = !self.moving.is_empty() && self.selection.keys != state.selected_things;
        self.selection.prepare(state, fonts, !changes.is_empty(), rl, thread);
        let moving = state.mode == Mode::UsingTool(Tool::Move)
            && canvas.move_offset().is_some()
            && !state.selected_things.is_empty();
        let key = SurfaceKey {
            width: rl.get_render_width(),
            height: rl.get_render_height(),
            zoom: state.camera.zoom,
            rotation: state.camera.rotation,
            background: state.drawing.background_color.0,
            editing: canvas.text().and_then(|draft| draft.target),
        };
        if self.view == Some(view)
            && changes.is_empty()
            && !layers_changed
            && moving != self.moving.is_empty()
            && !selection_changed
            && self.surface_key.as_ref() == Some(&key)
        {
            self.reused = true;
            return;
        }
        self.reused = false;
        let measure = |text: &Text| measure_canvas_text(fonts, text);
        if self.view.is_none() {
            for (key, thing) in state.drawing.things() {
                self.index.update(key, Some(thing), &measure);
            }
        } else {
            for key in changes {
                self.wide.remove(&key);
                self.index.update(key, state.drawing.thing(key), &measure);
            }
        }
        self.view = Some(view);
        self.index.query(view, &mut self.visible);
        self.moving.clear();
        if moving {
            self.moving.extend(state.selected_things.iter().map(|&key| (key, ())));
        }
        self.paint_order.clear();
        self.paint_order.extend(&self.visible);
        self.paint_order.extend(self.moving.keys());
        self.paint_order.extend(key.editing);
        self.paint_order.sort_unstable_by_key(|&key| (state.drawing.stacking_rank(key), key));
        self.paint_order.dedup();
        let mut camera = state.camera;
        let scale = crate::desktop::framebuffer_scale(rl);
        camera.offset *= scale;
        camera.zoom *= scale;
        let frame = rrect(-camera.offset.x, -camera.offset.y, key.width, key.height);
        self.prepare_wide_ink(state, camera, view, frame);
        self.prepare_items(state, key.editing);
        self.sync_textures(&state.drawing, rl, thread);
        // Draw moving objects and existing text drafts directly to keep them in
        // the same stack as stationary objects. Chrome stays out of the cache.
        let mut surface = self
            .surface
            .take()
            .filter(|s| s.texture().width == key.width && s.texture().height == key.height);
        // A single long pen gesture can cost more to redraw than hundreds
        // of short strokes. Count samples only on scene changes, not idle frames.
        let dense = self.visible.len() >= 128
            || self.visible.iter().filter_map(|&id| match &state.drawing.thing(id)?.kind {
                Renderable::Stroke(stroke) => Some(stroke.points.len()),
                _ => None,
            }).sum::<usize>() >= 8192;
        if dense
            && !moving
            && key.editing.is_none()
            && key.background.a == 255
            && key.width > 0
            && key.height > 0
            && width > 0.
            && (key.width as i64 * key.height as i64) <= 16_777_216
        {
            if surface.is_none() {
                surface = rl
                    .load_render_texture(thread, key.width as u32, key.height as u32)
                    .ok();
            }
            if let Some(target) = surface.as_mut() {
                let mut pass = rl.begin_texture_mode(thread, target);
                pass.clear_background(key.background);
                let mut ink = Ink::new(camera, view, state.camera.zoom);
                self.draw_objects(&mut pass, fonts, state, None, None, camera, &mut ink);
            }
            self.surface = surface;
        }
        self.surface_key = Some(key);
    }

    fn sync_textures(&mut self, drawing: &Drawing, rl: &mut RaylibHandle, thread: &RaylibThread) {
        self.textures.retain(|key, _| {
            drawing.thing(*key).is_some()
                && (self.visible.binary_search(key).is_ok() || self.moving.contains_key(*key))
        });
        for key in self.visible.iter().copied().chain(self.moving.keys()) {
            let Some(thing) = drawing.thing(key) else {
                continue;
            };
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

pub(crate) fn draft_caret_at(fonts: &CanvasFonts, draft: &TextDraft, state: &State, at: Vector2, inside_only: bool) -> Option<usize> {
    let at = at - draft.text.position?;
    let label = Label::new(fonts, state.font, state.text_size.0, draft.text.scale);
    let source = &draft.text.content;
    let rich = draft.text.markdown.then(|| Markdown::new(fonts, state.font, state.text_size.0, draft.text.scale, source));
    let bounds = rich.as_ref().map_or_else(|| label.measure(source), |layout| layout.extent);
    let pad = 4. / state.camera.zoom;
    if inside_only && (at.x < -pad || at.y < -pad || at.x > bounds.x.max(label.size / 2.) + pad || at.y > bounds.y + pad) {
        return None;
    }
    if let Some(layout) = rich { return Some(layout.source_at(at)); }
    let row = (at.y / label.line_height).floor().max(0.) as usize;
    let mut line_start = 0;
    for (i, line) in source.split('\n').enumerate() {
        if i == row || line_start + line.len() == source.len() {
            let mut left = 0.;
            for (offset, ch) in line.char_indices() {
                let right = label.line_width(&line[..offset + ch.len_utf8()]);
                if at.x < (left + right) / 2. { return Some(line_start + offset); }
                left = right;
            }
            return Some(line_start + line.len());
        }
        line_start += line.len() + 1;
    }
    Some(source.len())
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
    let label = Label::new(fonts, state.font, state.text_size.0, draft.text.scale);
    let size = label.size;
    let spacing = label.spacing;
    let content = &draft.text.content;
    let markdown = draft.text.markdown.then(|| Markdown::new(fonts, state.font, state.text_size.0, draft.text.scale, content));
    let extent = markdown.as_ref().map_or_else(|| label.measure(content), |layout| layout.extent);
    let selection = draft.selection();
    let select_all = selection.as_ref().is_some_and(|range| range.start == 0 && range.end == content.len());
    let line_width = (extent.x + spacing).max(size / 2.0);
    let ink = Color::new(0, 67, 206, 255);
    let pad = (4.0 / state.camera.zoom).min(size / 2.0);
    let frame = rrect(
        pos.x - pad,
        pos.y - pad,
        line_width + 2.0 * pad,
        extent.y.max(size) + 2.0 * pad,
    );
    if draft.target.is_some() || select_all {
        let background = if select_all {
            ink
        } else {
            state.drawing.background_color.0
        };
        drawing.draw_rectangle_rec(frame, background);
        drawing.draw_rectangle_lines_ex(frame, 2.0 / state.camera.zoom, ink);
    }
    let selection_ink = Color::new(120, 165, 255, 110);
    let color = if select_all { Color::WHITE } else { state.text_color.0 };
    if let Some(markdown) = markdown {
        if let Some(range) = selection.filter(|_| !select_all) {
            markdown.highlight(drawing, pos, range, selection_ink);
        }
        markdown.draw(drawing, pos, color);
        if !select_all {
            let (caret, height) = markdown.caret(draft.cursor);
            drawing.draw_line_ex(pos + caret, pos + caret + rvec2(0., height), 2. / state.camera.zoom, ink);
        }
        return;
    }
    if let Some(range) = selection.filter(|_| !select_all) {
        let mut start = 0;
        for (y, line) in label.lines(content) {
            let begin = range.start.max(start);
            let end = range.end.min(start + line.len());
            if begin < end {
                let left = label.line_width(&line[..begin - start]);
                let right = label.line_width(&line[..end - start]);
                drawing.draw_rectangle_rec(rrect(pos.x + left, pos.y + y, right - left, size), selection_ink);
            }
            start += line.len() + 1;
        }
    }
    label.draw(drawing, content, pos, color);
    if !select_all {
        let before = &content[..draft.cursor];
        let line = before.bytes().filter(|&byte| byte == b'\n').count();
        let prefix = before.rsplit('\n').next().unwrap_or_default();
        let width = label.line_width(prefix);
        let offset_x = if width == 0. { 0. } else { width + spacing };
        let y = pos.y + label.line_y(line);
        let x = pos.x + offset_x;
        drawing.draw_line_ex(
            rvec2(x, y),
            rvec2(x, y + size),
            2.0 / state.camera.zoom,
            ink,
        );
    }
}
