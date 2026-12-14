use raylib::{
    color::Color,
    consts::{GuiControl, GuiControlProperty, GuiDefaultProperty},
    drawing::{RaylibDraw, RaylibDrawHandle, RaylibMode2D},
    math::{rrect, rvec2, Rectangle, Vector2},
    rgui::RaylibDrawGui,
    text::{Font, RaylibFont},
    texture::Texture2D,
    RaylibHandle,
};

use crate::{document::Renderable, state::State};

pub(crate) const SURFACE: Color = Color::WHITE;
pub(crate) const TEXT: Color = Color::new(22, 22, 22, 255);
pub(crate) const SECONDARY: Color = Color::new(82, 82, 82, 255);
pub(crate) const BORDER: Color = Color::new(198, 198, 198, 255);
pub(crate) const FOCUS: Color = Color::new(15, 98, 254, 255);

pub(crate) fn style_widgets(rl: &mut RaylibHandle, font: &Font) {
    use GuiControlProperty::*;

    rl.gui_set_font(font);
    for (property, color) in [
        (BORDER_COLOR_NORMAL, BORDER),
        (BASE_COLOR_NORMAL, SURFACE),
        (TEXT_COLOR_NORMAL, TEXT),
        (BORDER_COLOR_FOCUSED, FOCUS),
        (BASE_COLOR_FOCUSED, Color::new(237, 245, 255, 255)),
        (TEXT_COLOR_FOCUSED, TEXT),
        (BORDER_COLOR_PRESSED, FOCUS),
        (BASE_COLOR_PRESSED, FOCUS),
        (TEXT_COLOR_PRESSED, SURFACE),
    ] {
        rl.gui_set_style(GuiControl::DEFAULT, property, color.color_to_int());
    }
    rl.gui_set_style(GuiControl::DEFAULT, BORDER_WIDTH, 1);
    rl.gui_set_style(GuiControl::DEFAULT, GuiDefaultProperty::TEXT_SIZE, 14);
}

pub(crate) fn surface(drawing: &mut impl RaylibDraw, bounds: Rectangle) {
    let shadow = rrect(bounds.x + 2.0, bounds.y + 3.0, bounds.width, bounds.height);
    drawing.draw_rectangle_rec(shadow, Color::new(0, 0, 0, 24));
    drawing.draw_rectangle_rec(bounds, SURFACE);
    drawing.draw_rectangle_lines_ex(bounds, 1.0, BORDER);
}

pub(crate) fn draw_color_picker(
    drawing: &mut RaylibDrawHandle,
    font: &impl RaylibFont,
    picker: GuiColorPickerInfo,
    label: &str,
    color: Color,
) -> Color {
    let frame = picker.frame();
    surface(drawing, frame);
    let grip_ink = if picker.grab.is_some() {
        FOCUS
    } else {
        SECONDARY
    };
    for offset in [-5.0, 0.0, 5.0] {
        drawing.draw_circle(
            (frame.x + frame.width / 2.0 + offset) as i32,
            (frame.y + 6.0) as i32,
            1.2,
            grip_ink,
        );
    }
    drawing.draw_text_ex(
        font,
        label,
        rvec2(frame.x + 12.0, frame.y + 11.0),
        14.0,
        0.0,
        TEXT,
    );
    drawing.draw_rectangle_rec(
        rrect(frame.x + frame.width - 26.0, frame.y + 10.0, 14, 14),
        color,
    );
    drawing.draw_rectangle_lines_ex(
        rrect(frame.x + frame.width - 26.0, frame.y + 10.0, 14, 14),
        1.0,
        BORDER,
    );
    drawing.gui_color_picker(picker.bounds, "", color)
}

pub fn debug_draw_info(
    drawing: &mut RaylibDrawHandle,
    font: &impl RaylibFont,
    state: &State,
    drawing_pos: Vector2,
    current_fps: u32,
) {
    let number_of_strokes = state
        .drawing
        .things()
        .filter(|(_, thing)| matches!(thing.kind, Renderable::Stroke(_)))
        .count();
    let bounds = rrect(16, drawing.get_screen_height() - 88, 240, 72);
    surface(drawing, bounds);
    let lines = [
        format!("{current_fps} FPS / {number_of_strokes} strokes"),
        format!(
            "Camera: {:.0}, {:.0}",
            state.camera.target.x, state.camera.target.y
        ),
        format!("Pointer: {:.0}, {:.0}", drawing_pos.x, drawing_pos.y),
    ];
    for (index, line) in lines.iter().enumerate() {
        drawing.draw_text_ex(
            font,
            line,
            rvec2(bounds.x + 12.0, bounds.y + 9.0 + index as f32 * 18.0),
            14.0,
            0.0,
            TEXT,
        );
    }
}

pub fn debug_draw_center_crosshair(
    drawing: &mut RaylibMode2D<'_, RaylibDrawHandle<'_>>,
    state: &State,
    screen_width: i32,
    screen_height: i32,
) {
    let camera_target = state.camera.target;
    let half_width = screen_width as f32 / state.camera.zoom;
    let half_height = screen_height as f32 / state.camera.zoom;
    drawing.draw_line_ex(
        rvec2(camera_target.x, camera_target.y - half_height),
        rvec2(camera_target.x, camera_target.y + half_height),
        1.0 / state.camera.zoom,
        FOCUS,
    );
    drawing.draw_line_ex(
        rvec2(camera_target.x - half_width, camera_target.y),
        rvec2(camera_target.x + half_width, camera_target.y),
        1.0 / state.camera.zoom,
        FOCUS,
    );
}

pub fn draw_color_dropper_preview(
    drawing: &mut RaylibDrawHandle,
    position: Vector2,
    screen_height: i32,
    color: Color,
) {
    let x = if position.x >= 44.0 {
        position.x - 44.0
    } else {
        position.x + 16.0
    };
    let y = position.y.clamp(8.0, (screen_height - 40) as f32);
    let bounds = rrect(x, y, 32, 32);
    surface(drawing, bounds);
    drawing.draw_rectangle_rec(rrect(x + 4.0, y + 4.0, 24, 24), color);
}

pub fn draw_color_dropper_icon(
    drawing: &mut RaylibDrawHandle,
    position: Vector2,
    scaled_width: i32,
    scaled_height: i32,
    color_dropper_icon: &Texture2D,
    texture_rect: Rectangle,
) {
    drawing.draw_texture_pro(
        color_dropper_icon,
        texture_rect,
        rrect(
            position.x,
            position.y - scaled_height as f32,
            scaled_width,
            scaled_height,
        ),
        rvec2(0, 0),
        0.0,
        Color::WHITE,
    );
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(crate) struct GuiColorPickerInfo {
    pub bounds: Rectangle,
    grab: Option<Vector2>,
}

impl GuiColorPickerInfo {
    pub(crate) fn new(position: Vector2, width: i32, height: i32) -> Self {
        let mut picker = Self {
            bounds: rrect(position.x - 50.0, position.y - 50.0, 100.0, 100.0),
            grab: None,
        };
        picker.fit(width, height);
        picker
    }

    /// Returns whether the header owns this press or release, so the Raygui
    /// palette doesn't change color as the pointer crosses it while dragging.
    pub(crate) fn drag_header(&mut self, mouse: Vector2, pressed: bool, down: bool) -> bool {
        let frame = self.frame();
        if pressed && rrect(frame.x, frame.y, frame.width, 32.0).check_collision_point_rec(mouse) {
            self.grab = Some(mouse - rvec2(self.bounds.x, self.bounds.y));
        }
        let Some(offset) = self.grab else {
            return false;
        };
        self.bounds.x = mouse.x - offset.x;
        self.bounds.y = mouse.y - offset.y;
        if !down {
            self.grab = None;
        }
        true
    }

    pub(crate) fn fit(&mut self, width: i32, height: i32) {
        let frame = self.frame();
        self.bounds.x += frame
            .x
            .clamp(8.0, (width as f32 - frame.width - 8.0).max(8.0))
            - frame.x;
        self.bounds.y += frame
            .y
            .clamp(8.0, (height as f32 - frame.height - 8.0).max(8.0))
            - frame.y;
    }

    pub(crate) fn frame(&self) -> Rectangle {
        rrect(self.bounds.x - 12.0, self.bounds.y - 36.0, 156.0, 148.0)
    }
}
