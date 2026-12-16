//! Observations only: no polling input, reparsing history or walking objects.
use crate::{
    gui::{surface, FOCUS, SECONDARY, TEXT},
    render::RenderStats,
    state::{Brush, Mode, State, Tool},
};
use raylib::prelude::*;

use crate::geometry::{rrect, rvec2};

#[derive(serde::Serialize)]
pub(crate) struct FrameInfo {
    tool: String,
    center: Vector2,
    zoom: f32,
    pointer: Vector2,
    screen_pointer: Vector2,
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
            screen_pointer: state.mouse_pos,
            selected: state.selected_things.len(),
            undo,
            redo,
            dirty: state.drawing.dirty(),
            render,
        }
    }
}

/// The trace intentionally excludes time and FPS so two runs can be diffed.
/// Write complete lines immediately so a paused debugger can be inspected.
pub(crate) struct ReplayTrace {
    file: std::fs::File,
    consumed: usize,
}
impl ReplayTrace {
    pub fn create(path: &std::path::Path) -> std::io::Result<Self> {
        Ok(Self {
            file: std::fs::File::create_new(path)?,
            consumed: 0,
        })
    }
    pub fn record(
        &mut self,
        frame: usize,
        events: &[raylib::automation::AutomationEvent],
        canvas: &crate::canvas::Canvas,
        info: &FrameInfo,
        stress_seeds: &[u32],
    ) -> std::io::Result<()> {
        use std::io::Write;
        #[derive(serde::Serialize)]
        struct Row<'a> {
            frame: usize,
            event_count: usize,
            events: Vec<String>,
            canvas_down: bool,
            stroke_points: usize,
            draft_bytes: Option<usize>,
            #[serde(skip_serializing_if = "<[u32]>::is_empty")]
            stress_seeds: &'a [u32],
            #[serde(flatten)]
            info: &'a FrameInfo,
        }
        let row = Row {
            frame,
            event_count: events.len(),
            events: events[self.consumed..]
                .iter()
                .map(crate::replay::describe)
                .collect(),
            canvas_down: canvas.pointer_down(),
            stroke_points: canvas.stroke().map_or(0, |s| s.points.len()),
            draft_bytes: canvas.text().map(|draft| draft.text.content.len()),
            stress_seeds,
            info,
        };
        let mut line = serde_json::to_vec(&row)?;
        line.push(b'\n');
        self.file.write_all(&line)?;
        self.consumed = events.len();
        Ok(())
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
        let height = 194.;
        let y = d.get_screen_height() as f32 - height - if replay { 134. } else { 16. };
        // Keep the passive HUD away from the pointer on the canvas.
        let mouse = info.screen_pointer;
        let x = if mouse.x < width + 20. && mouse.y > y - 4. {
            d.get_screen_width() as f32 - width - 16.
        } else {
            16.
        };
        let b = rrect(x, y, width, height);
        surface(d, b);
        let (mean, peak) = self.timings();
        let r = &info.render;
        let stock = r.inventory;
        let lines = [
            format!("{fps} FPS    Work {mean:.2} ms    Peak {peak:.2} ms"),
            format!(
                "View {}/{}    Textures {}    Scene {}",
                r.visible, r.indexed, r.textures, r.scene
            ),
            format!(
                "Strokes {}    Shapes {}    Labels {}    Images {}    Cards {}",
                stock.strokes, stock.shapes, stock.labels, stock.images, stock.cards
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
            format!(
                "Pointer {}    Screen {:.0}, {:.0}",
                coords(info.pointer, info.zoom),
                mouse.x,
                mouse.y
            ),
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
    fn trace_is_readable_while_paused_and_refuses_to_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.jsonl");
        let mut writer = ReplayTrace::create(&path).unwrap();
        let state = State::default();
        let info = FrameInfo::capture(
            &state,
            &Brush {
                brush_type: crate::state::BrushType::Drawing,
                brush_size: 10.,
            },
            Vector2::zero(),
            crate::render::CanvasRenderer::default().stats(),
        );
        writer
            .record(9, &[], &crate::canvas::Canvas::default(), &info, &[0])
            .unwrap();
        assert!(ReplayTrace::create(&path).is_err());
        let row: serde_json::Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(row["frame"], 9);
        assert_eq!(row["stress_seeds"], serde_json::json!([0]));
        assert_eq!(row["events"], serde_json::json!([]));
        assert_eq!(row["render"]["scene"], "direct");
    }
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
