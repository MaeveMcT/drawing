use raylib::{
    color::Color,
    consts::{GuiColorPickerProperty, GuiControl, GuiControlProperty, GuiDefaultProperty},
    drawing::{RaylibDraw, RaylibDrawHandle, RaylibMode2D},
    math::{rrect, rvec2, Rectangle, Vector2},
    rgui::RaylibDrawGui,
    text::{Font, RaylibFont},
    texture::Texture2D,
    RaylibHandle,
};

use crate::state::State;

pub(crate) const SURFACE: Color = Color::WHITE;
pub(crate) const TEXT: Color = Color::new(22, 22, 22, 255);
pub(crate) const SECONDARY: Color = Color::new(82, 82, 82, 255);
pub(crate) const BORDER: Color = Color::new(141, 141, 141, 255);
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
    use GuiColorPickerProperty::*;
    let s = picker.scale;
    for (property, value) in [
        (COLOR_SELECTOR_SIZE, 8.0),
        (HUEBAR_WIDTH, 16.0),
        (HUEBAR_PADDING, 8.0),
        (HUEBAR_SELECTOR_HEIGHT, 8.0),
        (HUEBAR_SELECTOR_OVERFLOW, 2.0),
    ] {
        drawing.gui_set_style(
            GuiControl::COLORPICKER,
            property,
            (value * s).round() as i32,
        );
    }
    let frame = picker.frame();
    surface(drawing, frame);
    let grip_ink = if picker.grab.is_some() {
        FOCUS
    } else {
        SECONDARY
    };
    for offset in [-5.0, 0.0, 5.0] {
        drawing.draw_circle(
            (frame.x + frame.width / 2.0 + offset * s) as i32,
            (frame.y + 6.0 * s) as i32,
            1.2 * s,
            grip_ink,
        );
    }
    drawing.draw_text_ex(
        font,
        label,
        rvec2(frame.x + 12.0 * s, frame.y + 11.0 * s),
        16.0 * s,
        0.0,
        TEXT,
    );
    let swatch = rrect(
        frame.x + frame.width - 29.0 * s,
        frame.y + 10.0 * s,
        17.0 * s,
        17.0 * s,
    );
    drawing.draw_rectangle_rec(swatch, color);
    drawing.draw_rectangle_lines_ex(swatch, 1.0, BORDER);
    let color = drawing.gui_color_picker(picker.bounds, "", color);
    drawing.draw_text_ex(
        font,
        &format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b),
        rvec2(frame.x + 12.0 * s, frame.y + 143.0 * s),
        14.0 * s,
        0.0,
        TEXT,
    );
    color
}

#[derive(Default)]
pub(crate) struct Notice(Option<(&'static str, std::time::Instant)>);
impl Notice {
    pub fn show(&mut self, message: &'static str) {
        self.0 = Some((message, std::time::Instant::now()));
    }
    pub fn active(&self) -> bool {
        self.0
            .is_some_and(|(_, started)| started.elapsed() < std::time::Duration::from_secs(2))
    }
    pub fn draw(&self, d: &mut RaylibDrawHandle, font: &Font) {
        if let Some((message, _)) = self.0.filter(|_| self.active()) {
            let width = font.measure_text(message, 15., 0.).x + 32.;
            let x = (d.get_screen_width() as f32 - width) * 0.5;
            let y = d.get_screen_height() as f32 - 64.;
            d.draw_rectangle_rec(rrect(x, y, width, 36.), TEXT);
            d.draw_text_ex(font, message, rvec2(x + 16., y + 10.), 15., 0., SURFACE);
        }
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
    scale: f32,
}

impl GuiColorPickerInfo {
    pub(crate) fn new(position: Vector2, width: i32, height: i32) -> Self {
        let mut picker = Self {
            bounds: rrect(position.x - 50.0, position.y - 50.0, 100.0, 100.0),
            grab: None,
            scale: 1.0,
        };
        picker.fit(width, height, 1.0);
        picker
    }

    /// Returns whether the header owns this press or release, so the Raygui
    /// palette doesn't change color as the pointer crosses it while dragging.
    pub(crate) fn drag_header(&mut self, mouse: Vector2, pressed: bool, down: bool) -> bool {
        let frame = self.frame();
        if pressed
            && rrect(frame.x, frame.y, frame.width, 32.0 * self.scale)
                .check_collision_point_rec(mouse)
        {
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

    pub(crate) fn fit(&mut self, width: i32, height: i32, scale: f32) {
        let frame = self.frame();
        if self.scale != scale && self.grab.is_none() {
            self.bounds = rrect(
                frame.x + 12.0 * scale,
                frame.y + 36.0 * scale,
                100.0 * scale,
                100.0 * scale,
            );
            self.scale = scale;
        }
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
        let s = self.scale;
        rrect(
            self.bounds.x - 12.0 * s,
            self.bounds.y - 36.0 * s,
            156.0 * s,
            168.0 * s,
        )
    }
}
