//! Large selections translate as a unit. Cache only the outlines, not the
//! selected objects: their stacking can interleave with the rest of the board.
use super::*;
use crate::document::BoundingBox2D;

#[derive(Default)]
pub(super) struct Selection {
    pub(super) keys: Vec<ThingKey>,
    revision: u64,
    zoom: f32,
    scale: f32,
    outlines: Vec<BoundingBox2D>,
    handle: Option<Rectangle>,
    mask: Option<(RenderTexture2D, Rectangle)>,
}

// Cover the entire selection, including offscreen objects that can move into
// view. Fall back to individual outlines for very spread-out selections.
fn mask_size(bounds: Rectangle, zoom: f32) -> Option<(u32, u32)> {
    let width = (bounds.width * zoom).ceil() + 4.;
    let height = (bounds.height * zoom).ceil() + 4.;
    (width <= 8192. && height <= 8192. && width * height <= 8_388_608.)
        .then_some((width as u32, height as u32))
}

impl Selection {
    pub(super) fn prepare(
        &mut self,
        state: &State,
        fonts: &CanvasFonts,
        geometry_changed: bool,
        rl: &mut RaylibHandle,
        thread: &RaylibThread,
    ) {
        let scale = crate::desktop::framebuffer_scale(rl);
        let revision = state.drawing.revision();
        if !geometry_changed
            && self.revision == revision
            && self.keys == state.selected_things
            && self.zoom == state.camera.zoom
            && self.scale == scale
        {
            return;
        }
        self.keys.clone_from(&state.selected_things);
        self.revision = revision;
        self.zoom = state.camera.zoom;
        self.scale = scale;
        self.mask = None;
        let measure = |text: &Text| measure_canvas_text(fonts, text);
        self.outlines = selection_bounds(state, &measure);
        self.handle = selection_handle(state, &measure).map(|(_, handle)| handle);
        if self.outlines.len() < 512 {
            return;
        }
        let Some(bounds) = self.outlines.iter().copied().reduce(BoundingBox2D::union) else {
            return;
        };
        let zoom = self.zoom * scale;
        let Some((w, h)) = mask_size(bounds.rect(), zoom) else {
            return;
        };
        let Ok(mut mask) = rl.load_render_texture(thread, w, h) else {
            return;
        };
        {
            let mut target = rl.begin_texture_mode(thread, &mut mask);
            target.clear_background(Color::BLANK);
            let mut pass = target.begin_mode2D(Camera2D {
                offset: rvec2(2, 2),
                target: bounds.min,
                rotation: 0.,
                zoom,
            });
            for outline in &self.outlines {
                pass.draw_rectangle_lines_ex(outline.rect(), state.units_per_pixel(), Color::WHITE);
            }
        }
        let origin = bounds.min - rvec2(2. / zoom, 2. / zoom);
        self.mask = Some((
            mask,
            rrect(origin.x, origin.y, w as f32 / zoom, h as f32 / zoom),
        ));
    }

    pub(super) fn draw(
        &self,
        pass: &mut impl RaylibDraw,
        state: &State,
        movement: Option<Vector2>,
    ) {
        let offset = movement.unwrap_or_default();
        let color = if movement.is_some() {
            Color::LIME
        } else {
            Color::DARKRED
        };
        if let Some((mask, dest)) = &self.mask {
            let texture = mask.texture();
            let mut rect = *dest;
            rect.x += offset.x;
            rect.y += offset.y;
            pass.draw_texture_pro(
                texture,
                rrect(0, 0, texture.width, -texture.height),
                rect,
                Vector2::zero(),
                0.,
                color,
            );
        } else {
            for outline in &self.outlines {
                let mut rect = outline.rect();
                rect.x += offset.x;
                rect.y += offset.y;
                pass.draw_rectangle_lines_ex(rect, state.units_per_pixel(), color);
            }
        }
        if state.mode == Mode::UsingTool(Tool::Move)
            && movement.is_none()
            && let Some(handle) = self.handle
        {
            pass.draw_rectangle_rec(handle, Color::DARKRED);
        }
    }
}

#[test]
fn selection_mask_includes_padding_and_caps_gpu_allocation() {
    assert_eq!(mask_size(rrect(-100, 40, 25.25, 20), 2.), Some((55, 44)));
    assert_eq!(mask_size(rrect(0, 0, 9000, 1), 1.), None);
    assert_eq!(mask_size(rrect(0, 0, 3000, 3000), 1.), None);
}
