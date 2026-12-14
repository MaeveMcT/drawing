//! Observations only: no polling input, reparsing history or walking objects.
use crate::{
    gui::{surface, FOCUS, SECONDARY, TEXT},
    render::RenderStats,
    state::{Brush, Mode, State, Tool},
};
use raylib::prelude::*;

#[derive(serde::Serialize)]
pub(crate) struct FrameInfo {
    tool: String,
    center: Vector2,
    zoom: f32,
    pointer: Vector2,
    selected: usize,
    undo: usize,
    redo: usize,
    dirty: bool,
    render: RenderStats,
}

impl FrameInfo {
    pub fn capture(state: &State, brush: &Brush, pointer: Vector2, render: RenderStats) -> Self {
        let (undo, redo) = state.drawing.history_depths();
        let tool = match state.mode {
            Mode::UsingTool(Tool::Brush) => brush.brush_type.label().to_string(),
            Mode::UsingTool(tool) => format!("{tool:?}"),
            Mode::TypingText => "Typing".into(),
            Mode::PickingBackgroundColor => "Background".into(),
        };
        Self {
            tool,
            center: state.camera.target,
            zoom: state.camera.zoom,
            pointer,
            selected: state.selected_things.len(),
            undo,
            redo,
            dirty: state.drawing.dirty(),
            render,
        }
    }
}

const SAMPLES: usize = 90;
const BUDGET_MS: f32 = 1000. / 60.;

pub(crate) struct Monitor {
    samples: [f32; SAMPLES],
    count: usize,
}
impl Default for Monitor {
    fn default() -> Self {
        Self {
            samples: [0.; SAMPLES],
            count: 0,
        }
    }
}
impl Monitor {
    pub fn sample(&mut self, ms: f32) {
        self.samples.rotate_left(1);
        self.samples[SAMPLES - 1] = ms;
        self.count = (self.count + 1).min(SAMPLES);
    }
    fn timings(&self) -> (f32, f32) {
        let samples = &self.samples[SAMPLES - self.count..];
        (
            samples.iter().sum::<f32>() / self.count.max(1) as f32,
            samples.iter().copied().fold(0., f32::max),
        )
    }
    pub fn draw(
        &self,
        d: &mut RaylibDrawHandle,
        font: &Font,
        info: &FrameInfo,
        fps: u32,
        replay: bool,
    ) {
        let width = 330.;
        let height = 174.;
        let y = d.get_screen_height() as f32 - height - if replay { 134. } else { 16. };
        // Keep the passive HUD away from the pointer on the canvas.
        let mouse = d.get_mouse_position();
        let x = if mouse.x < width + 20. && mouse.y > y - 4. {
            d.get_screen_width() as f32 - width - 16.
        } else {
            16.
        };
        let b = rrect(x, y, width, height);
        surface(d, b);
        let (mean, peak) = self.timings();
        let r = &info.render;
        let lines = [
            format!("{fps} FPS    Work {mean:.2} ms    Peak {peak:.2} ms"),
            format!(
                "View {}/{}    Textures {}    Scene {}",
                r.visible, r.indexed, r.textures, r.scene
            ),
            format!(
                "{}   Selected {}   Undo {}   Redo {}",
                info.tool, info.selected, info.undo, info.redo
            ),
            format!(
                "{}    Center {}",
                crate::navigation::label(info.zoom),
                coords(info.center, info.zoom)
            ),
            format!("Pointer {}", coords(info.pointer, info.zoom)),
        ];
        for (i, line) in lines.iter().enumerate() {
            let size = 14. * ((width - 24.) / font.measure_text(line, 14., 0.).x).min(1.);
            d.draw_text_ex(
                font,
                line,
                rvec2(x + 12., y + 10. + i as f32 * 20.),
                size,
                0.,
                if i == 0 { TEXT } else { SECONDARY },
            );
        }
        let bottom = y + height - 12.;
        let step = (width - 24.) / SAMPLES as f32;
        // Fixed 33 ms scale; the line marks the 60 Hz frame budget.
        d.draw_rectangle_rec(
            rrect(x + 12., bottom - 24., width - 24., 1.),
            crate::gui::BORDER,
        );
        for (i, &ms) in self.samples.iter().enumerate() {
            let h = (24. * ms / BUDGET_MS).clamp(1., 48.);
            if ms > 0. {
                d.draw_rectangle_rec(
                    rrect(x + 12. + step * i as f32, bottom - h, step - 1., h),
                    if ms > BUDGET_MS { Color::RED } else { FOCUS },
                );
            }
        }
    }
}

fn coords(p: Vector2, zoom: f32) -> String {
    let digits = (zoom.log10().ceil() as i32 + 1).clamp(0, 5) as usize;
    format!("{:.*}, {:.*}", digits, p.x, digits, p.y)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_window_excludes_unfilled_slots_and_retires_spikes() {
        let mut m = Monitor::default();
        m.sample(90.);
        assert_eq!(m.timings(), (90., 90.));
        for _ in 0..SAMPLES {
            m.sample(2.);
        }
        assert_eq!(m.timings(), (2., 2.));
    }
    #[test]
    fn deep_zoom_exposes_subpixel_world_positions() {
        assert_eq!(coords(rvec2(0.00024, 0.), 4096.), "0.00024, 0.00000");
    }
}
