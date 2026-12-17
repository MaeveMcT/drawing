use super::Composer;
use crate::live_board::{EditTarget, PromptReply};
use std::time::{Duration, Instant};
use crate::{
    geometry::{rrect, rvec2},
    gui::{self, text::TextFonts},
};
use raylib::prelude::*;
use std::{
    collections::{HashMap, VecDeque},
    ops::Range,
};

const HISTORY_LIMIT: usize = 24;
const LINE: f32 = 20.;
const TEXT_SIZE: f32 = 15.;
pub(super) const INPUT_SIZE: f32 = 17.;
const MARGIN: f32 = 16.;
const MESSAGE_PADDING: f32 = 10.;
const USER_FILL: Color = Color::new(237, 245, 255, 255);
const PI_FILL: Color = Color::new(244, 244, 244, 255);
const USER_INK: Color = Color::new(0, 67, 206, 255);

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
    last_click: Option<(usize, Vector2, Instant)>,
    focus_request: Option<usize>,
    transcript: String,
    rows: Vec<Row>,
    selection: Option<(usize, usize)>,
    pub transcript_focused: bool,
    wrapped_width: Option<f32>,
    scroll: Option<usize>, // None follows the latest reply.
    reply_ready: bool,
    reveal_reply: bool,
    pub error: Option<String>,
    progress: Option<&'static str>,
}

struct Turn {
    prompt: String,
    reply: Option<PromptReply>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Speaker {
    User,
    Pi,
    Progress,
}

impl Speaker {
    fn label(self) -> &'static str {
        match self {
            Self::User => "You",
            Self::Pi => "Pi",
            Self::Progress => "Pi · In progress",
        }
    }
}

struct Row {
    text: String,
    speaker: Option<Speaker>,
    heading: bool,
    target: Option<usize>,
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
    RevealReply,
    Send,
    Select(Option<(usize, Vector2)>),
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
    reply_badge: Rectangle,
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
            reply_badge: rrect(x + w - 160., y + 7., 112., 30.),
            context: rrect(x + 16., y + 48., w - 32., 51.),
            transcript: rrect(x + 16., y + 106., w - 32., h - 208.),
            input: rrect(x + 16., y + h - 86., w - 116., 42.),
            send: rrect(x + w - 92., y + h - 86., 76., 42.),
        }
    }

    fn lines(&self) -> usize {
        (self.transcript.height / LINE) as usize
    }

    fn message_width(&self) -> f32 {
        (self.transcript.width - 8.) * 0.84
    }

    fn message_x(&self, speaker: Option<Speaker>) -> f32 {
        if speaker == Some(Speaker::User) {
            self.transcript.x + self.transcript.width - 8. - self.message_width()
        } else {
            self.transcript.x
        }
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
        self.last_click = None;
    }

    pub fn has_focus_request(&self) -> bool {
        self.focus_request.is_some()
    }

    pub fn take_focus_request(&mut self) -> Option<&EditTarget> {
        self.turns.get(self.focus_request.take()?)?.reply.as_ref()?.target.as_ref()
    }

    fn hit_target(&self, layout: &Layout, at: Vector2) -> Option<usize> {
        let x = layout.message_x(Some(Speaker::Pi));
        let y = at.y - layout.transcript.y;
        if at.x < x || at.x >= x + layout.message_width() || y < 0. || y >= layout.lines() as f32 * LINE {
            return None;
        }
        self.rows.get(self.first_visible(layout.lines()) + (y / LINE) as usize)?.target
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
        if wheel != 0. || (pressed && self.hit_target(&layout, at).is_none()) {
            self.last_click = None;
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
                    Gesture::Select(self.hit_target(&layout, at).map(|index| (index, at)))
                } else if layout.close.check_collision_point_rec(at) {
                    Gesture::Close
                } else if self.reply_ready && layout.reply_badge.check_collision_point_rec(at) {
                    Gesture::RevealReply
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
        if let Some(Gesture::Select(Some((_, start)))) = self.gesture
            && ((at - start).length_sqr() > 25. || wheel != 0.)
        {
            self.gesture = Some(Gesture::Select(None));
            self.last_click = None;
        }
        if matches!(self.gesture, Some(Gesture::Select(_)))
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
                Some(Gesture::Select(Some((index, _))))
                    if self.hit_target(&layout, at) == Some(index) && self.selected_range().is_none() =>
                {
                    let now = Instant::now();
                    if self.last_click.take().is_some_and(|(previous, pos, time)| {
                        previous == index && (at - pos).length_sqr() <= 25.
                            && now.duration_since(time) <= Duration::from_millis(350)
                    }) {
                        self.focus_request = Some(index);
                    } else {
                        self.last_click = Some((index, at, now));
                    }
                }
                Some(Gesture::Close) if layout.close.check_collision_point_rec(at) => self.hide(),
                Some(Gesture::RevealReply) if layout.reply_badge.check_collision_point_rec(at) => {
                    self.reply_ready = false;
                    self.reveal_reply = true;
                }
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
            .map(|row| row.hit(at.x - layout.message_x(row.speaker) - MESSAGE_PADDING))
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
        self.last_click = None;
        self.focus_request = None;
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
        self.reply_ready = false;
        self.reveal_reply = false;
        self.error = None;
    }

    pub fn set_progress(&mut self, text: &'static str) {
        if self.progress != Some(text) {
            self.clear_progress_selection();
            self.progress = Some(text);
            self.wrapped_width = None;
        }
    }

    fn clear_progress_selection(&mut self) {
        if let Some((a, b)) = self.selection
            && self.rows.iter().find(|row| row.speaker == Some(Speaker::Progress))
                .and_then(|row| row.stops.first()).is_some_and(|&(start, _)| a.max(b) > start)
        {
            self.selection = None;
        }
    }

    pub fn received(&mut self, reply: PromptReply) {
        self.clear_progress_selection();
        self.progress = None;
        if let Some(turn) = self.turns.back_mut() {
            turn.reply = Some(reply);
            self.wrapped_width = None;
            self.reply_ready = true;
        }
    }

    #[cfg(all(test, unix))]
    pub fn last_reply(&self) -> &str {
        &self.turns.back().unwrap().reply.as_ref().unwrap().message
    }

    fn reveal_latest_reply(&mut self, lines: usize) {
        if std::mem::take(&mut self.reveal_reply) {
            self.scroll = self
                .rows
                .iter()
                .rposition(|row| row.heading && row.speaker == Some(Speaker::Pi))
                .map(|start| start.min(self.rows.len().saturating_sub(lines)));
        }
    }

    fn reflow(&mut self, fonts: TextFonts<'_>, width: f32) {
        if self.wrapped_width == Some(width) {
            return;
        }
        let mut cache = HashMap::new();
        let mut glyph = |ch: char| {
            *cache.entry(ch).or_insert_with(|| {
                fonts.width(ch.encode_utf8(&mut [0; 4]), TEXT_SIZE, 0.)
            })
        };
        self.wrap(width, &mut glyph);
    }

    fn wrap(&mut self, width: f32, mut glyph: impl FnMut(char) -> f32) {
        self.transcript.clear();
        self.rows.clear();
        for (index, turn) in self.turns.iter().enumerate() {
            add_message(
                &mut self.transcript,
                &mut self.rows,
                width,
                Speaker::User,
                &turn.prompt,
                &mut glyph,
            );
            if let Some(reply) = &turn.reply {
                let start = self.rows.len();
                add_message(
                    &mut self.transcript,
                    &mut self.rows,
                    width,
                    Speaker::Pi,
                    &reply.message,
                    &mut glyph,
                );
                if reply.target.is_some() {
                    for row in &mut self.rows[start..] {
                        if row.speaker == Some(Speaker::Pi) {
                            row.target = Some(index);
                        }
                    }
                }
            }
        }
        if let Some(progress) = self.progress {
            add_message(&mut self.transcript, &mut self.rows, width,
                Speaker::Progress, progress, &mut glyph);
        }
        self.wrapped_width = Some(width);
    }

    pub fn draw(
        &mut self,
        d: &mut RaylibDrawHandle,
        font: &Font,
        emoji: &Font,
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
            reply_badge,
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
        let fonts = TextFonts { primary: font, emoji: Some(emoji) };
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
        } else if self.reply_ready {
            let fill = if reply_badge.check_collision_point_rec(mouse) {
                Color::new(208, 226, 255, 255)
            } else {
                USER_FILL
            };
            d.draw_rectangle_rec(reply_badge, fill);
            d.draw_circle_v(rvec2(reply_badge.x + 12., reply_badge.y + 15.), 3., USER_INK);
            text(d, "New reply", reply_badge.x + 22., reply_badge.y + 7., 15., USER_INK);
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
                let width = fonts.width(line, 13., 0.).max(1.);
                let size = 13. * (context.width / width).clamp(0.77, 1.);
                fonts.draw(
                    &mut clip,
                    line,
                    rvec2(context.x, context.y + index as f32 * 17.),
                    size,
                    0.,
                    gui::SECONDARY,
                );
            }
        }

        self.reflow(fonts, (layout.message_width() - 2. * MESSAGE_PADDING).max(1.));
        let n = layout.lines();
        self.reveal_latest_reply(n);
        let end = self.rows.len().saturating_sub(n);
        let start = self.first_visible(n);
        let selection = self.selected_range();
        let hovered = self.hit_target(&layout, mouse);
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
        {
            let mut clip = d.begin_scissor_mode(
                transcript.x as i32,
                transcript.y as i32,
                transcript.width as i32,
                transcript.height as i32,
            );
            for (i, row) in self.rows.iter().skip(start).take(n).enumerate() {
                let y = transcript.y + LINE * i as f32;
                let x = layout.message_x(row.speaker);
                if let Some(speaker) = row.speaker {
                    let fill = match speaker {
                        Speaker::User => USER_FILL,
                        Speaker::Pi if hovered.is_some() && hovered == row.target => Color::new(226, 237, 255, 255),
                        Speaker::Pi => PI_FILL,
                        Speaker::Progress => Color::new(239, 247, 243, 255),
                    };
                    clip.draw_rectangle_rec(rrect(x, y, layout.message_width(), LINE), fill);
                }
                if row.heading && row.target.is_some() {
                    let center = rvec2(x + layout.message_width() - 16., y + LINE / 2.);
                    clip.draw_ring(center, 4.5, 6., 0., 360., 24, USER_INK);
                    clip.draw_circle_v(center, 1.5, USER_INK);
                    for axis in [rvec2(1, 0), rvec2(-1, 0), rvec2(0, 1), rvec2(0, -1)] {
                        clip.draw_line_ex(center + axis * 4., center + axis * 8., 1.5, USER_INK);
                    }
                }
                let x = x + MESSAGE_PADDING;
                if let Some((start, end)) = selection.as_ref().and_then(|s| row.highlight(s)) {
                    clip.draw_rectangle_rec(
                        rrect(x + start, y, end - start, LINE),
                        Color::new(208, 226, 255, 255),
                    );
                }
                let ink = if row.speaker == Some(Speaker::Progress) {
                    gui::SECONDARY
                } else if row.heading && row.speaker == Some(Speaker::User) {
                    USER_INK
                } else {
                    gui::TEXT
                };
                fonts.draw(&mut clip, &row.text, rvec2(x, y + 1.), TEXT_SIZE, 0., ink);
            }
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
            fonts,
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
        let hint = self.error.as_deref().unwrap_or(if hovered.is_some() {
            "Double-click to show this edit · Drag to select text"
        } else if running {
            "Pi is working. You can keep editing the board."
        } else if self.transcript_focused {
            "Drag to select reply text · Cmd/Ctrl+C to copy"
        } else {
            "Enter to send · Esc to hide"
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
    speaker: Speaker,
    message: &str,
    advance: &mut impl FnMut(char) -> f32,
) {
    let gap = !rows.is_empty();
    let mut append = |line: &str, heading, speaker| {
        if !transcript.is_empty() {
            transcript.push('\n');
        }
        let start = transcript.len();
        transcript.push_str(line);
        // Keep source byte offsets independent of soft wraps and fallback fonts.
        let glyphs: Vec<_> = line
            .char_indices()
            .map(|(i, ch)| (start + i + ch.len_utf8(), advance(ch), ch.is_whitespace()))
            .collect();
        let mut begin = 0;
        loop {
            let mut end = begin;
            let mut width = 0.;
            let mut break_at = None;
            while let Some((_, advance, space)) = glyphs.get(end) {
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
            let last = if end == 0 { start } else { glyphs[end - 1].0 };
            let mut row = Row {
                text: transcript[offset..last].into(),
                speaker,
                heading,
                target: None,
                stops: vec![(offset, 0.)],
            };
            let mut x = 0.;
            for (offset, width, _) in &glyphs[begin..end] {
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
        append("", false, None);
    }
    append(speaker.label(), true, Some(speaker));
    for line in message.split('\n') {
        append(line, false, Some(speaker));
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
        let screen = rvec2(480, 360);
        let layout = Layout::new(screen, None);
        assert!(layout.message_x(Some(Speaker::User)) > layout.message_x(Some(Speaker::Pi)));
        for speaker in [Speaker::Pi, Speaker::User] {
            let mut chat = Chat::default();
            chat.toggle();
            add_message(
                &mut chat.transcript,
                &mut chat.rows,
                36.,
                speaker,
                "é 🙂\nnext",
                &mut |ch| if ch == '🙂' { 32. } else { 12. },
            );
            let origin = rvec2(layout.message_x(Some(speaker)) + MESSAGE_PADDING, layout.transcript.y);
            let first = origin + rvec2(0., LINE + 5.);
            let last = origin + rvec2(32., LINE * 2. + 5.);
            chat.pointer_frame(screen, first, None, true, 0.);
            chat.pointer_frame(screen, last, None, false, 0.);
            assert_eq!(chat.selected_text(), Some("é 🙂"));
            assert!(chat.transcript_focused);
        }
    }

    #[test]
    fn progress_is_a_temporary_latest_message_not_a_new_reply() {
        let mut chat = Chat::default();
        chat.sent("Describe it");
        chat.set_progress("Reading a file…");
        chat.wrap(400., |_| 8.);
        assert_eq!(chat.rows.last().unwrap().speaker, Some(Speaker::Progress));
        assert!(!chat.reply_ready);
        chat.set_progress("Preparing a reply…");
        chat.wrap(400., |_| 8.);
        assert!(!chat.transcript.contains("Reading a file"));
        chat.received(PromptReply::plain("Final answer".into()));
        chat.wrap(400., |_| 8.);
        assert_eq!(chat.rows.last().unwrap().speaker, Some(Speaker::Pi));
        assert!(!chat.transcript.contains("Preparing a reply"));
        assert!(chat.reply_ready);
    }

    #[test]
    fn new_reply_badge_jumps_to_the_start_of_latest_reply_on_click() {
        let mut chat = Chat::default();
        let screen = rvec2(480, 360);
        let layout = Layout::new(screen, None);
        let badge = rvec2(layout.reply_badge.x + 40., layout.reply_badge.y + 10.);
        chat.toggle();
        chat.sent("Describe it");
        assert!(!chat.reply_ready);
        chat.received(PromptReply::plain("A long reply".into()));
        assert!(chat.reply_ready);
        let mut glyph = |_: char| 8.;
        add_message(&mut chat.transcript, &mut chat.rows, 200., Speaker::User, "Describe it", &mut glyph);
        add_message(&mut chat.transcript, &mut chat.rows, 200., Speaker::Pi, &"A long reply\n".repeat(20), &mut glyph);
        chat.scroll = Some(0);
        assert!(chat.pointer_frame(screen, badge, None, true, 0.).owns_left);
        chat.pointer_frame(screen, rvec2(0, 0), None, false, 0.);
        assert!(chat.reply_ready);
        assert_eq!(chat.scroll, Some(0));
        chat.pointer_frame(screen, badge, None, true, 0.);
        chat.pointer_frame(screen, badge, None, false, 0.);
        chat.reveal_latest_reply(layout.lines());
        assert!(!chat.reply_ready);
        assert_eq!(chat.rows[chat.first_visible(layout.lines())].text, "Pi");
    }

    #[test]
    fn double_click_an_earlier_reply_follows_its_objects_without_editing() {
        use crate::{document::Text, state::State, workspace::Workspace};
        let mut ws = Workspace::default();
        ws.toggle_pi();
        let mut state = State::default();
        let screen = rvec2(1200, 800);
        state.camera.offset = screen * 0.5;
        state.camera.zoom = 1.;
        let measure = |_: &Text| rvec2(60, 24);
        for x in [3000, -3000] {
            ws.chat.sent("Add a note");
            ws.board.prompt_context(&state, Vector2::zero(), &measure);
            let response = serde_json::json!({"message":"Added note", "edits":[
                {"op":"add_text", "at":[x,2000], "text":"Note"}
            ]});
            assert!(ws.board.receive(&response.to_string()).is_none());
            assert!(ws.poll(&mut state, false, &measure));
        }
        let key = state.drawing.things().next().unwrap().0;
        state.drawing.move_things_with_undo(&[key], rvec2(1000, 200));
        state.selected_things = vec![key];
        let revision = state.drawing.revision();
        ws.chat.wrap(400., |_| 8.);
        let layout = Layout::new(screen, None);
        let origin = rvec2(layout.transcript.x + MESSAGE_PADDING, layout.transcript.y + 9.);
        let at = origin + rvec2(8., LINE * 4.);
        assert_eq!(ws.chat.hit_target(&layout, at), Some(0));
        assert_eq!(ws.chat.hit_target(&layout, origin + rvec2(layout.message_width()-26., LINE*3.)), Some(0));
        assert_eq!(ws.chat.hit_target(&layout, origin + rvec2(100., LINE)), None);
        let click = |ws: &mut Workspace, pos| {
            for held in [true, false] {
                assert!(ws.pointer_frame(screen, pos, None, held, 0., false).owns_left);
            }
        };
        click(&mut ws, at);
        assert!(!ws.poll(&mut state, false, &measure));
        assert_eq!(state.camera.target, Vector2::zero());
        ws.pointer_frame(screen, at, None, true, 0., false);
        ws.pointer_frame(screen, at + rvec2(48, 0), None, false, 0., false);
        assert!(ws.chat.selected_text().is_some());
        assert!(ws.chat.take_focus_request().is_none());
        click(&mut ws, at);
        click(&mut ws, at);
        ws.poll(&mut state, true, &measure);
        assert_eq!(state.camera.target, Vector2::zero());
        ws.poll(&mut state, false, &measure);
        let area = ws.chat.focus_area(screen).unwrap();
        let bounds = state.drawing.thing(key).unwrap().bounding_box(&measure).unwrap();
        for p in [bounds.min, bounds.max] {
            let pixel = (p - state.camera.target) * state.camera.zoom + state.camera.offset;
            assert!(area.check_collision_point_rec(pixel));
        }
        assert_eq!(state.drawing.revision(), revision);
        assert_eq!(state.selected_things, [key]);
        state.drawing.undo();
        state.drawing.undo();
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 0);
        click(&mut ws, at);
        click(&mut ws, at);
        ws.poll(&mut state, false, &measure);
        let pixel = (rvec2(3000, 2000) - state.camera.target) * state.camera.zoom + state.camera.offset;
        assert!(area.check_collision_point_rec(pixel));
        assert_eq!(state.drawing.things().count(), 0);
    }

    #[test]
    fn a_reply_received_while_hidden_is_kept_with_earlier_turns() {
        let mut chat = Chat::default();
        chat.toggle();
        chat.sent("first prompt");
        chat.received(PromptReply::plain("first reply".into()));
        chat.sent("second prompt");
        chat.hide();
        chat.received(PromptReply::plain("second reply".into()));
        chat.toggle();
        let turns: Vec<_> = chat
            .turns
            .iter()
            .map(|t| (t.prompt.as_str(), t.reply.as_ref().map(|reply| reply.message.as_str())))
            .collect();
        assert_eq!(
            turns,
            [
                ("first prompt", Some("first reply")),
                ("second prompt", Some("second reply"))
            ]
        );
        assert!(chat.visible && chat.focused && chat.scroll.is_none());
        assert!(chat.reply_ready);
    }
}
