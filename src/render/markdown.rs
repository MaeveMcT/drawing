use std::ops::Range;

use super::{CanvasFonts, Label};
use crate::{document::Typeface, geometry::{rrect, rvec2}, gui::text::TextFonts, markdown};
use raylib::{color::Color, drawing::RaylibDraw, math::Vector2};

struct Run<'a> {
    label: Label<'a>,
    span: markdown::Run,
    x: f32,
    width: f32,
}

impl Run<'_> {
    fn x_at(&self, at: usize) -> f32 {
        if at >= self.span.source.end { return self.x + self.width; }
        if at <= self.span.source.start { return self.x; }
        let mut end = (at - self.span.source.start).min(self.span.text.len());
        while !self.span.text.is_char_boundary(end) { end -= 1; }
        self.x + self.label.line_width(&self.span.text[..end])
    }
}

struct Line<'a> {
    source: Range<usize>,
    runs: Vec<Run<'a>>,
    y: f32,
    size: f32,
}

impl Line<'_> {
    fn x_at(&self, at: usize) -> f32 {
        let at = at - self.source.start;
        let mut x = 0.;
        for run in &self.runs {
            if at < run.span.source.start { break; }
            x = run.x_at(at);
            if at < run.span.source.end { break; }
        }
        x
    }
}

/// Same layout for paint, hit bounds, culling and the live draft caret.
pub(super) struct Markdown<'a> {
    pub extent: Vector2,
    lines: Vec<Line<'a>>,
}

impl<'a> Markdown<'a> {
    pub fn new(fonts: &'a CanvasFonts, face: Typeface, size: u32, scale: f32, source: &str) -> Self {
        let mut layout = Self { extent: Vector2::zero(), lines: Vec::new() };
        let mut start = 0;
        let mut y = 0.;
        for line in source.split('\n') {
            let parsed = markdown::parse(line);
            let heading = parsed.heading > 0;
            let factor = if heading { (1.65 - 0.1 * (parsed.heading - 1) as f32).max(1.1) } else { 1. };
            let plain = Label::new(fonts, face, size, scale * factor);
            let mut x = 0.;
            let runs = parsed.runs.into_iter().map(|span| {
                let style = span.style;
                let bold = style.bold || heading;
                let italic = style.italic;
                let styled = match (style.code, bold, italic) {
                    (true, _, _) => Some(fonts.plex_mono),
                    (false, true, true) => Some(fonts.plex_bold_italic),
                    (false, true, false) => Some(fonts.plex_bold),
                    (false, false, true) => Some(fonts.plex_italic),
                    _ => None,
                };
                let label = if let Some(primary) = styled {
                    Label::with_fonts(TextFonts { primary, emoji: Some(fonts.emoji) }, Typeface::Plex, size, scale * factor)
                } else {
                    let face = if span.source.is_empty() && span.text.starts_with('•') { Typeface::Plex } else { face };
                    Label::new(fonts, face, size, scale * factor)
                };
                let width = label.line_width(&span.text);
                if x > 0. && width > 0. { x += plain.spacing; }
                let run = Run { label, span, x, width };
                x += width;
                run
            }).collect();
            layout.lines.push(Line { source: start..start + line.len(), runs, y, size: plain.size });
            start += line.len() + 1;
            layout.extent = rvec2(layout.extent.x.max(x), y + plain.size);
            y += plain.line_height;
        }
        layout
    }

    pub fn draw(&self, drawing: &mut impl RaylibDraw, pos: Vector2, color: Color) {
        for line in &self.lines {
            for run in &line.runs {
                let at = pos + rvec2(run.x, line.y);
                if run.span.style.code {
                    let tint = Color::new(color.r, color.g, color.b, color.a / 9);
                    drawing.draw_rectangle_rec(rrect(at.x, at.y, run.width, line.size), tint);
                }
                run.label.draw(drawing, &run.span.text, at, color);
            }
        }
    }

    pub fn caret(&self, at: usize) -> (Vector2, f32) {
        let line = self.lines.iter().find(|line| at <= line.source.end).unwrap();
        (rvec2(line.x_at(at), line.y), line.size)
    }

    pub fn source_at(&self, at: Vector2) -> usize {
        let line = self.lines.iter().rev().find(|line| at.y >= line.y).unwrap_or(&self.lines[0]);
        for run in &line.runs {
            if run.span.source.is_empty() { continue; }
            let count = run.span.text.chars().count();
            let mut previous = run.x;
            for (i, (start, ch)) in run.span.text.char_indices().enumerate() {
                let right = run.x + run.label.line_width(&run.span.text[..start + ch.len_utf8()]);
                if at.x < (previous + right) / 2. {
                    let offset = if run.span.source.len() == run.span.text.len() { start } else if i < count / 2 { 0 } else { run.span.source.len() };
                    return line.source.start + run.span.source.start + offset;
                }
                previous = right;
            }
        }
        line.source.end
    }

    pub fn highlight(&self, drawing: &mut impl RaylibDraw, pos: Vector2, selection: Range<usize>, color: Color) {
        for line in &self.lines {
            let start = selection.start.max(line.source.start);
            let end = selection.end.min(line.source.end);
            if start >= end { continue; }
            let x = line.x_at(start);
            drawing.draw_rectangle_rec(rrect(pos.x + x, pos.y + line.y, line.x_at(end) - x, line.size), color);
        }
    }
}
