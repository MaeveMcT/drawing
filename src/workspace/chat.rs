use super::Composer;
use crate::{
    geometry::{rrect, rvec2},
    gui,
};
use raylib::prelude::*;
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
    rc::Rc,
};

const HISTORY_LIMIT: usize = 24;
const LINE: f32 = 20.;
const TEXT_SIZE: f32 = 15.;
pub(super) const INPUT_SIZE: f32 = 17.;
const MARGIN: f32 = 16.;

#[derive(Default)]
pub(super) struct Chat {
    pub composer: Composer,
    pub visible: bool,
    pub focused: bool,
    pub pointer: Option<Vector2>,
    origin: Option<Vector2>,
    left_down: bool,
    gesture: Option<Gesture>,
    turns: VecDeque<Turn>,
    transcript: String,
    rows: Vec<Row>,
    selection: Option<(usize, usize)>,
    pub transcript_focused: bool,
    wrapped_width: Option<f32>,
    scroll: Option<usize>, // None follows the latest reply.
    pub error: Option<String>,
}

struct Turn {
    prompt: String,
    reply: Option<String>,
}

struct Row {
    text: String,
    heading: bool,
    stops: Vec<(usize, f32)>, // Original UTF-8 offsets and rendered x positions.
}

impl Row {
    fn hit(&self, x: f32) -> usize {
        for pair in self.stops.windows(2) {
            if x < (pair[0].1 + pair[1].1) * 0.5 {
                return pair[0].0;
            }
        }
        self.stops.last().unwrap().0
    }

    fn highlight(&self, selection: &Range<usize>) -> Option<(f32, f32)> {
        let start = self.stops.first()?.0;
        let end = self.stops.last()?.0;
        if selection.start >= end || selection.end <= start {
            return None;
        }
        let x = |offset| self.stops.iter().find(|&&(i, _)| i >= offset).unwrap().1;
        Some((x(selection.start.max(start)), x(selection.end.min(end))))
    }
}

#[derive(Clone, Copy)]
enum Gesture {
    Drag(Vector2),
    Close,
    Send,
    Select,
    Compose,
    Body,
}

#[derive(Default)]
pub(crate) struct PointerFrame {
    pub over_panel: bool,
    pub owns_left: bool,
    pub send: bool,
    pub(super) composer_drag: Option<ComposerDrag>,
}

pub(super) struct ComposerDrag {
    pub input: Rectangle,
    pub x: f32,
    pub extend: bool,
}

struct Layout {
    bounds: Rectangle,
    header: Rectangle,
    close: Rectangle,
    context: Rectangle,
    transcript: Rectangle,
    input: Rectangle,
    send: Rectangle,
}

impl Layout {
    fn new(screen: Vector2, origin: Option<Vector2>) -> Self {
        let w = (screen.x * 0.55)
            .clamp(320., 560.)
            .min(screen.x - 2. * MARGIN);
        let h = (screen.y * 0.75 + 50.)
            .clamp(310., 510.)
            .min(screen.y - 2. * MARGIN);
        let origin = origin.unwrap_or(rvec2(screen.x - w - MARGIN, screen.y - h - MARGIN));
        let x = origin.x.clamp(MARGIN, (screen.x - w - MARGIN).max(MARGIN));
        let y = origin.y.clamp(MARGIN, (screen.y - h - MARGIN).max(MARGIN));
        Self {
            bounds: rrect(x, y, w, h),
            header: rrect(x, y, w - 44., 44.),
            close: rrect(x + w - 44., y, 44., 44.),
            context: rrect(x + 16., y + 48., w - 32., 51.),
            transcript: rrect(x + 16., y + 106., w - 32., h - 208.),
            input: rrect(x + 16., y + h - 86., w - 116., 42.),
            send: rrect(x + w - 92., y + h - 86., 76., 42.),
        }
    }

    fn lines(&self) -> usize {
        (self.transcript.height / LINE) as usize
    }
}

impl Chat {
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
        self.focused = self.visible;
        self.transcript_focused = false;
    }

    pub fn hide(&mut self) {
        self.visible = false;
        self.focused = false;
    }

    pub fn focus_area(&self, screen: Vector2) -> Option<Rectangle> {
        if !self.visible {
            return None;
        }
        let panel = Layout::new(screen, self.origin).bounds;
        [
            rrect(0., 0., panel.x, screen.y),
            rrect(panel.x + panel.width, 0., screen.x - panel.x - panel.width, screen.y),
            rrect(0., 0., screen.x, panel.y),
            rrect(0., panel.y + panel.height, screen.x, screen.y - panel.y - panel.height),
        ]
        .into_iter()
        .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))
    }

    pub fn suspend_pointer(&mut self, left_down: bool) {
        self.left_down = left_down;
        self.gesture = None;
    }

    pub fn pointer_frame(
        &mut self,
        screen: Vector2,
        at: Vector2,
        board_at: Option<Vector2>,
        left_down: bool,
        wheel: f32,
    ) -> PointerFrame {
        let pressed = left_down && !self.left_down;
        self.left_down = left_down;
        let layout = Layout::new(screen, self.origin);
        let over = self.visible && layout.bounds.check_collision_point_rec(at);
        if !over
            && self.gesture.is_none()
            && let Some(board_at) = board_at
        {
            self.pointer = Some(board_at);
        }
        if pressed && self.visible {
            self.focused = over;
            if over {
                self.transcript_focused = layout.transcript.check_collision_point_rec(at);
                if !self.transcript_focused {
                    self.selection = None;
                }
                self.gesture = Some(if self.transcript_focused {
                    self.selection = self.hit_text(&layout, at).map(|at| (at, at));
                    Gesture::Select
                } else if layout.close.check_collision_point_rec(at) {
                    Gesture::Close
                } else if layout.send.check_collision_point_rec(at) {
                    Gesture::Send
                } else if layout.input.check_collision_point_rec(at) {
                    Gesture::Compose
                } else if layout.header.check_collision_point_rec(at) {
                    Gesture::Drag(at - rvec2(layout.bounds.x, layout.bounds.y))
                } else {
                    Gesture::Body
                });
            }
        }
        if over && wheel != 0. {
            self.scroll_by(-((wheel * 3.).round() as isize), layout.lines());
        }
        let owned = self.gesture.is_some();
        let composer_drag =
            matches!(self.gesture, Some(Gesture::Compose)).then_some(ComposerDrag {
                input: layout.input,
                x: at.x,
                extend: !pressed,
            });
        if matches!(self.gesture, Some(Gesture::Select))
            && let Some(end) = self.hit_text(&layout, at)
        {
            if let Some((_, caret)) = &mut self.selection {
                *caret = end;
            }
        }
        let mut send = false;
        if left_down {
            if let Some(Gesture::Drag(grab)) = self.gesture {
                let next = Layout::new(screen, Some(at - grab)).bounds;
                self.origin = Some(rvec2(next.x, next.y));
            }
        } else if self.visible {
            match self.gesture.take() {
                Some(Gesture::Close) if layout.close.check_collision_point_rec(at) => self.hide(),
                Some(Gesture::Send) if layout.send.check_collision_point_rec(at) => send = true,
                _ => {}
            }
        } else {
            self.gesture = None;
        }
        PointerFrame {
            over_panel: over || owned,
            owns_left: owned,
            send,
            composer_drag,
        }
    }

    fn first_visible(&self, lines: usize) -> usize {
        let end = self.rows.len().saturating_sub(lines);
        self.scroll.unwrap_or(end).min(end)
    }

    fn hit_text(&self, layout: &Layout, at: Vector2) -> Option<usize> {
        let y = ((at.y - layout.transcript.y) / LINE).max(0.) as usize;
        let y = self.first_visible(layout.lines()) + y.min(layout.lines().saturating_sub(1));
        self.rows
            .get(y.min(self.rows.len().saturating_sub(1)))
            .map(|row| row.hit(at.x - layout.transcript.x))
    }

    pub fn select_all(&mut self) {
        self.selection = Some((0, self.transcript.len()));
    }

    fn selected_range(&self) -> Option<Range<usize>> {
        self.selection
            .filter(|(a, b)| a != b)
            .map(|(a, b)| a.min(b)..a.max(b))
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.transcript.get(self.selected_range()?)
    }

    pub fn page(&mut self, screen: Vector2, down: bool) {
        let lines = Layout::new(screen, self.origin).lines();
        let step = lines.saturating_sub(1).max(1) as isize;
        self.scroll_by(if down { step } else { -step }, lines);
    }

    fn scroll_by(&mut self, delta: isize, lines: usize) {
        let end = self.rows.len().saturating_sub(lines);
        let start = self
            .scroll
            .unwrap_or(end)
            .saturating_add_signed(delta)
            .min(end);
        self.scroll = (start < end).then_some(start);
    }

    pub fn sent(&mut self, prompt: &str) {
        if self.turns.len() == HISTORY_LIMIT {
            self.turns.pop_front();
            self.selection = None;
        }
        self.turns.push_back(Turn {
            prompt: prompt.into(),
            reply: None,
        });
        self.wrapped_width = None;
        self.scroll = None;
        self.error = None;
    }

    pub fn received(&mut self, reply: String) {
        if let Some(turn) = self.turns.back_mut() {
            turn.reply = Some(reply);
            self.wrapped_width = None;
        }
    }

    #[cfg(all(test, unix))]
    pub fn last_reply(&self) -> &str {
        self.turns.back().unwrap().reply.as_deref().unwrap()
    }

    fn reflow(&mut self, font: &Font, width: f32) {
        if self.wrapped_width == Some(width) {
            return;
        }
        self.transcript.clear();
        self.rows.clear();
        let mut cache = HashMap::new();
        let mut glyph = |ch: char| {
            cache
                .entry(ch)
                .or_insert_with(|| {
                    let mut buf = [0; 4];
                    let display = gui::font_text(font, ch.encode_utf8(&mut buf));
                    let width = font.measure_text(&display, TEXT_SIZE, 0.).x;
                    (Rc::<str>::from(display.as_ref()), width)
                })
                .clone()
        };
        for turn in &self.turns {
            add_message(
                &mut self.transcript,
                &mut self.rows,
                width,
                "You",
                &turn.prompt,
                &mut glyph,
            );
            if let Some(reply) = &turn.reply {
                add_message(
                    &mut self.transcript,
                    &mut self.rows,
                    width,
                    "Pi",
                    reply,
                    &mut glyph,
                );
            }
        }
        self.wrapped_width = Some(width);
    }

    pub fn draw(
        &mut self,
        d: &mut RaylibDrawHandle,
        font: &Font,
        running: bool,
        context_lines: &[String; 3],
    ) {
        let layout = Layout::new(
            rvec2(d.get_screen_width(), d.get_screen_height()),
            self.origin,
        );
        let Layout {
            bounds,
            close,
            context,
            transcript,
            input,
            send,
            ..
        } = layout;
        gui::surface(d, bounds);
        if self.focused {
            d.draw_rectangle_lines_ex(bounds, 2., gui::FOCUS);
        }
        let mouse = d.get_mouse_position();
        if close.check_collision_point_rec(mouse) {
            d.draw_rectangle_rec(close, Color::new(244, 244, 244, 255));
        }
        let text = |d: &mut RaylibDrawHandle, value, x, y, size, ink| {
            d.draw_text_ex(font, value, rvec2(x, y), size, 0., ink);
        };
        text(d, "Ask Pi", bounds.x + 16., bounds.y + 13., 18., gui::TEXT);
        if running {
            draw_working(d, font, rvec2(close.x - 110., bounds.y + 22.));
        }
        text(d, "×", close.x + 16., close.y + 7., 24., gui::SECONDARY);
        d.draw_line(
            bounds.x as i32,
            (bounds.y + 44.) as i32,
            (bounds.x + bounds.width) as i32,
            (bounds.y + 44.) as i32,
            gui::BORDER,
        );

        {
            let mut clip = d.begin_scissor_mode(
                context.x as i32,
                context.y as i32,
                context.width as i32,
                context.height as i32,
            );
            for (index, line) in context_lines.iter().enumerate() {
                let value = gui::font_text(font, line);
                let width = font.measure_text(&value, 13., 0.).x.max(1.);
                let size = 13. * (context.width / width).clamp(0.77, 1.);
                clip.draw_text_ex(
                    font,
                    &value,
                    rvec2(context.x, context.y + index as f32 * 17.),
                    size,
                    0.,
                    gui::SECONDARY,
                );
            }
        }

        self.reflow(font, transcript.width - 10.);
        let n = layout.lines();
        let end = self.rows.len().saturating_sub(n);
        let start = self.first_visible(n);
        let selection = self.selected_range();
        if self.rows.is_empty() {
            text(
                d,
                "Ask Pi to help with this board.",
                transcript.x,
                transcript.y,
                TEXT_SIZE,
                gui::SECONDARY,
            );
        }
        for (i, row) in self.rows.iter().skip(start).take(n).enumerate() {
            let y = transcript.y + LINE * i as f32;
            if let Some((start, end)) = selection.as_ref().and_then(|s| row.highlight(s)) {
                d.draw_rectangle_rec(
                    rrect(transcript.x + start, y - 1., end - start, LINE),
                    Color::new(208, 226, 255, 255),
                );
            }
            text(
                d,
                &row.text,
                transcript.x,
                y,
                TEXT_SIZE,
                if row.heading { gui::FOCUS } else { gui::TEXT },
            );
        }
        if end > 0 {
            let x = transcript.x + transcript.width - 3.;
            let height = (transcript.height * n as f32 / self.rows.len() as f32).max(4.);
            let y = transcript.y + (transcript.height - height) * start as f32 / end as f32;
            d.draw_rectangle_rec(rrect(x, y, 3., height), gui::BORDER);
        }

        d.draw_rectangle_lines_ex(
            input,
            1.,
            if self.focused {
                gui::FOCUS
            } else {
                gui::BORDER
            },
        );
        self.composer.draw(
            d,
            font,
            input,
            INPUT_SIZE,
            self.focused && !self.transcript_focused,
            "Message Pi…",
        );
        let enabled = !running && !self.composer.input.trim().is_empty();
        let send_fill = if !enabled {
            Color::new(224, 224, 224, 255)
        } else if send.check_collision_point_rec(mouse) {
            Color::new(0, 67, 206, 255)
        } else {
            gui::FOCUS
        };
        d.draw_rectangle_rec(send, send_fill);
        text(
            d,
            if running { "Busy" } else { "Send" },
            send.x + 20.,
            send.y + 12.,
            16.,
            if enabled {
                gui::SURFACE
            } else {
                gui::SECONDARY
            },
        );
        let hint = self.error.as_deref().unwrap_or(if running {
            "Pi is working. You can keep editing the board."
        } else if self.transcript_focused {
            "Drag to select reply text · Cmd/Ctrl+C to copy"
        } else {
            "Board edits only · Enter to send · Esc to hide"
        });
        let hint_size = 14.
            * ((bounds.width - 32.) / font.measure_text(hint, 14., 0.).x.max(1.)).clamp(0.8, 1.);
        let mut clip = d.begin_scissor_mode(
            (bounds.x + 16.) as i32,
            (input.y + 48.) as i32,
            (bounds.width - 32.) as i32,
            30,
        );
        clip.draw_text_ex(
            font,
            hint,
            rvec2(bounds.x + 16., input.y + 52.),
            hint_size,
            0.,
            gui::SECONDARY,
        );
    }
}

pub(super) fn draw_working(d: &mut RaylibDrawHandle, font: &Font, center: Vector2) {
    let angle = ((d.get_time() * 260.) % 360.) as f32;
    d.draw_ring(center, 4., 6., angle, angle + 245., 16, gui::FOCUS);
    d.draw_text_ex(
        font,
        "Pi working…",
        center + rvec2(13., -8.),
        15.,
        0.,
        gui::FOCUS,
    );
}

fn add_message(
    transcript: &mut String,
    rows: &mut Vec<Row>,
    max_width: f32,
    author: &str,
    message: &str,
    glyph: &mut impl FnMut(char) -> (Rc<str>, f32),
) {
    let gap = !rows.is_empty();
    let mut append = |line: &str, heading| {
        if !transcript.is_empty() {
            transcript.push('\n');
        }
        let start = transcript.len();
        transcript.push_str(line);
        // Keep source offsets independent of display substitutions and soft wraps.
        let glyphs: Vec<_> = line
            .char_indices()
            .map(|(i, ch)| {
                let (text, width) = glyph(ch);
                (start + i + ch.len_utf8(), text, width, ch.is_whitespace())
            })
            .collect();
        let mut begin = 0;
        loop {
            let mut end = begin;
            let mut width = 0.;
            let mut break_at = None;
            while let Some((_, _, advance, space)) = glyphs.get(end) {
                if end > begin && width + advance > max_width {
                    end = break_at.unwrap_or(end);
                    break;
                }
                width += advance;
                end += 1;
                if *space {
                    break_at = Some(end);
                }
            }
            let offset = if begin == 0 {
                start
            } else {
                glyphs[begin - 1].0
            };
            let mut row = Row {
                text: String::new(),
                heading,
                stops: vec![(offset, 0.)],
            };
            let mut x = 0.;
            for (offset, text, width, _) in &glyphs[begin..end] {
                row.text.push_str(text);
                x += width;
                row.stops.push((*offset, x));
            }
            rows.push(row);
            if end == glyphs.len() {
                break;
            }
            begin = end;
        }
    };
    if gap {
        append("", false);
    }
    append(author, true);
    for line in message.split('\n') {
        append(line, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_keeps_its_draft_and_owns_drag_from_press_to_release() {
        let mut chat = Chat::default();
        let screen = rvec2(1000, 800);
        let layout = Layout::new(screen, None);
        let header = rvec2(layout.header.x + 50., layout.header.y + 20.);
        let board = rvec2(100, 100);
        chat.toggle();
        chat.composer.input = "follow-up".into();
        assert!(
            chat.pointer_frame(screen, header, None, true, 0.)
                .over_panel
        );
        let dragged = rvec2(350, 200);
        assert!(
            chat.pointer_frame(screen, dragged, None, true, 0.)
                .owns_left
        );
        assert_eq!(chat.origin, Some(rvec2(300, 180)));
        assert!(chat.pointer_frame(screen, board, None, false, 0.).owns_left);
        assert!(
            !chat
                .pointer_frame(screen, board, Some(board), true, 0.)
                .over_panel
        );
        assert!(chat.visible && !chat.focused);
        assert_eq!(chat.pointer, Some(board));
        chat.toggle();
        chat.toggle();
        assert!(chat.focused);
        assert_eq!(chat.composer.input, "follow-up");
    }

    #[test]
    fn send_button_requires_a_complete_click() {
        let mut chat = Chat::default();
        let screen = rvec2(480, 360);
        let layout = Layout::new(screen, None);
        let send = rvec2(layout.send.x + 20., layout.send.y + 10.);
        assert!(layout.bounds.x > 100. && layout.lines() >= 5);
        chat.toggle();
        assert!(!chat.pointer_frame(screen, send, None, true, 0.).send);
        assert!(
            !chat
                .pointer_frame(screen, rvec2(0, 0), None, false, 0.)
                .send
        );
        assert!(!chat.pointer_frame(screen, send, None, true, 0.).send);
        assert!(chat.pointer_frame(screen, send, None, false, 0.).send);
    }

    #[test]
    fn prompt_selection_owns_the_drag_even_past_the_panel() {
        let mut chat = Chat::default();
        let screen = rvec2(480, 360);
        let input = Layout::new(screen, None).input;
        let press = rvec2(input.x + 10., input.y + 10.);
        chat.toggle();
        let start = chat.pointer_frame(screen, press, None, true, 0.);
        assert!(!start.composer_drag.unwrap().extend);
        let end = chat.pointer_frame(screen, rvec2(20, 20), None, false, 0.);
        assert!(end.owns_left && end.composer_drag.unwrap().extend);
    }

    #[test]
    fn pointer_selection_copies_original_utf8_across_a_soft_wrap() {
        let mut chat = Chat::default();
        let screen = rvec2(480, 360);
        let layout = Layout::new(screen, None);
        chat.toggle();
        add_message(
            &mut chat.transcript,
            &mut chat.rows,
            32.,
            "Pi",
            "é 🙂\nnext",
            &mut |ch| {
                if ch == '🙂' {
                    ("[U+1F642]".into(), 32.)
                } else {
                    (ch.to_string().into(), 12.)
                }
            },
        );
        let origin = rvec2(layout.transcript.x, layout.transcript.y);
        let first = origin + rvec2(0., LINE + 5.);
        let last = origin + rvec2(32., LINE * 2. + 5.);
        chat.pointer_frame(screen, first, None, true, 0.);
        chat.pointer_frame(screen, last, None, false, 0.);
        assert_eq!(chat.selected_text(), Some("é 🙂"));
        assert!(chat.transcript_focused);
    }

    #[test]
    fn a_reply_received_while_hidden_is_kept_with_earlier_turns() {
        let mut chat = Chat::default();
        chat.toggle();
        chat.sent("first prompt");
        chat.received("first reply".into());
        chat.sent("second prompt");
        chat.hide();
        chat.received("second reply".into());
        chat.toggle();
        let turns: Vec<_> = chat
            .turns
            .iter()
            .map(|t| (t.prompt.as_str(), t.reply.as_deref()))
            .collect();
        assert_eq!(
            turns,
            [
                ("first prompt", Some("first reply")),
                ("second prompt", Some("second reply"))
            ]
        );
        assert!(chat.visible && chat.focused && chat.scroll.is_none());
    }
}
