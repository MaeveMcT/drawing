//! Canvas Markdown is line-oriented so empty lines and caret positions survive
//! editing. CommonMark supplies the inline structure; the canvas supports a
//! small vocabulary and leaves unsupported constructs literal.
use std::ops::Range;

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Bold,
    Italic,
    Heading,
    Bullets,
    Numbered,
    Code,
}

impl Format {
    pub(crate) const TOOLBAR: [(Self, &'static str, &'static str); 6] = [
        (Self::Bold, "B", "Bold"),
        (Self::Italic, "I", "Italic"),
        (Self::Heading, "H", "Heading"),
        (Self::Bullets, "•", "Bulleted list"),
        (Self::Numbered, "1.", "Numbered list"),
        (Self::Code, "</>", "Inline code"),
    ];

    pub(crate) fn delimiter(self) -> Option<&'static str> {
        match self {
            Self::Bold => Some("**"),
            Self::Italic => Some("*"),
            Self::Code => Some("`"),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) struct Style {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

pub(crate) struct Run {
    pub source: Range<usize>,
    pub text: String,
    pub style: Style,
}

pub(crate) struct Line {
    pub heading: usize,
    pub runs: Vec<Run>,
}

fn marker(line: &str) -> Option<(Format, usize)> {
    let count = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&count) && line.as_bytes().get(count) == Some(&b' ') {
        return Some((Format::Heading, count + 1));
    }
    if line.starts_with([ '-', '*', '+' ]) && line.as_bytes().get(1) == Some(&b' ') {
        return Some((Format::Bullets, 2));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && digits <= 9 && (line[digits..].starts_with(". ") || line[digits..].starts_with(") ")))
        .then_some((Format::Numbered, digits + 2))
}

pub(crate) fn parse(line: &str) -> Line {
    let literal = || Line {
        heading: 0,
        runs: vec![Run { source: 0..line.len(), text: line.into(), style: Style::default() }],
    };
    let mut parsed = Line { heading: 0, runs: Vec::new() };
    let mut start = 0;
    if let Some((kind, len)) = marker(line) {
        start = len;
        match kind {
            Format::Heading => parsed.heading = len - 1,
            Format::Bullets | Format::Numbered => parsed.runs.push(Run {
                source: len..len,
                text: if kind == Format::Bullets { "• ".into() } else { line[..len].into() },
                style: Style::default(),
            }),
            _ => unreachable!(),
        }
    }
    let body = &line[start..];
    let leading = body.len() - body.trim_start().len();
    let trailing = body.len() - body.trim_end().len();
    // Pass only the inline part to CommonMark, retaining indentation and
    // trailing spaces for the canvas caret while someone is typing.
    if leading == body.len() {
        parsed.runs.push(Run { source: start..line.len(), text: body.into(), style: Style::default() });
        return parsed;
    }
    if leading > 0 {
        parsed.runs.push(Run { source: start..start + leading, text: body[..leading].into(), style: Style::default() });
    }
    start += leading;
    let end = line.len() - trailing;
    // A synthetic prefix forces inline interpretation even for a line that
    // starts with e.g. a Markdown fence; unsupported constructs stay literal.
    let input = format!("x {}", &line[start..end]);
    let offset = |index: usize| start + index.saturating_sub(2);
    let (mut bold, mut italic) = (0usize, 0usize);
    for (event, range) in Parser::new(&input).into_offset_iter() {
        let (text, code) = match event {
            Event::Start(Tag::Strong) => { bold += 1; continue; }
            Event::End(TagEnd::Strong) => { bold -= 1; continue; }
            Event::Start(Tag::Emphasis) => { italic += 1; continue; }
            Event::End(TagEnd::Emphasis) => { italic -= 1; continue; }
            Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) => continue,
            Event::Text(_) if range.end <= 2 => continue,
            Event::Text(text) if range.start == 0 => (text[2..].to_owned(), false),
            Event::Text(text) => (text.into_string(), false),
            Event::Code(text) => (text.into_string(), true),
            Event::InlineHtml(text) | Event::Html(text) => (text.into_string(), false),
            // This is not an HTML/links/image renderer.
            _ => return literal(),
        };
        let mut source = offset(range.start)..offset(range.end);
        if let Some(delta) = line[source.clone()].find(&text) {
            source.start += delta;
            source.end = source.start + text.len();
        }
        if !text.is_empty() {
            parsed.runs.push(Run { source, text, style: Style { bold: bold > 0, italic: italic > 0, code } });
        }
    }
    if trailing > 0 {
        parsed.runs.push(Run { source: end..line.len(), text: line[end..].into(), style: Style::default() });
    }
    parsed
}

/// Find the visible character on either side of a source caret without
/// stepping through Markdown delimiters. Newlines remain editable.
pub(crate) fn adjacent_char(source: &str, at: usize, backward: bool) -> Option<Range<usize>> {
    let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
    let end = source[at..].find('\n').map_or(source.len(), |i| at + i);
    let line = &source[start..end];
    let parsed = parse(line);
    let spans = parsed.runs.into_iter().filter(|run| !run.source.is_empty()).flat_map(|run| {
        let raw = &line[run.source.clone()];
        let owner = start + run.source.start;
        // An escape/entity that expands to another string is atomic.
        let mut chars = Vec::new();
        if raw == run.text {
            chars.extend(raw.char_indices().map(|(i, ch)| owner + i..owner + i + ch.len_utf8()));
        } else {
            chars.push(owner..start + run.source.end);
        }
        chars
    }).collect::<Vec<_>>();
    if backward {
        spans.into_iter().rev().find(|r| r.end <= at)
            .or_else(|| (at == start && start > 0).then(|| start - 1..start))
    } else {
        spans.into_iter().find(|r| r.start >= at)
            .or_else(|| (at == end && end < source.len()).then(|| end..end + 1))
    }
}

pub(crate) fn deletion_span(source: &str, at: usize, backward: bool) -> Option<Range<usize>> {
    let mut range = adjacent_char(source, at, backward)?;
    // Last character in a span: remove the pair as well, instead of exposing
    // empty formatting markers after Delete or Backspace.
    while let Some(outer) = ["**", "*", "`"].into_iter().find_map(|mark| {
        enclosing_span(source, &range, mark).filter(|outer| *outer != range)
    }) {
        range = outer;
    }
    Some(range)
}

/// Toggle block prefixes on the selected lines and keep the range attached to
/// their content. A collapsed range formats just the caret's line.
pub(crate) fn blocks(source: &mut String, range: Range<usize>, format: Format) -> Range<usize> {
    let start = source[..range.start].rfind('\n').map_or(0, |i| i + 1);
    let end = if range.end > range.start && source.as_bytes()[range.end - 1] == b'\n' {
        range.end - 1
    } else {
        source[range.end..].find('\n').map_or(source.len(), |i| range.end + i)
    };
    let remove = source[start..end].split('\n').all(|line| marker(line).is_some_and(|(kind, _)| kind == format));
    let mut replacement = String::new();
    let mut mapped = range.clone();
    let mut at = start;
    for (i, line) in source[start..end].split('\n').enumerate() {
        if i > 0 { replacement.push('\n'); }
        let old = marker(line).map_or(0, |(_, len)| len);
        let new = if remove { String::new() } else { match format {
            Format::Heading => "# ".into(),
            Format::Bullets => "- ".into(),
            Format::Numbered => format!("{}. ", i + 1),
            _ => unreachable!(),
        }};
        let map = |offset: usize| start + replacement.len() + new.len() + (offset - at).saturating_sub(old);
        if (at..=at + line.len()).contains(&range.start) { mapped.start = map(range.start); }
        if (at..=at + line.len()).contains(&range.end) { mapped.end = map(range.end); }
        replacement.push_str(&new);
        replacement.push_str(&line[old..]);
        at += line.len() + 1;
    }
    if range.end > end { mapped.end = start + replacement.len() + range.end - end; }
    source.replace_range(start..end, &replacement);
    mapped
}

/// Apply/toggle paired markers on each selected line, never enclosing a block
/// prefix or whitespace. The returned endpoints still select the same text.
pub(crate) fn spans(source: &mut String, range: Range<usize>, mark: &str) -> Range<usize> {
    let mut pieces = Vec::new();
    let mut at = range.start;
    for selected in source[range.clone()].split('\n') {
        let prefix = if at == 0 || source.as_bytes()[at - 1] == b'\n' {
            marker(selected).map_or(0, |(_, len)| len)
        } else { 0 };
        let text = &selected[prefix..];
        let start = at + prefix + text.len() - text.trim_start().len();
        let len = text.trim().len();
        at += selected.len() + 1;
        if len == 0 { continue; }
        let part = start..start + len;
        let paired = enclosing_span(source, &part, mark);
        pieces.push((part, paired));
    }
    let remove = pieces.iter().all(|(_, paired)| paired.is_some());
    let mut selection = range;
    for (part, paired) in pieces.into_iter().rev() {
        if remove {
            let bounds = paired.unwrap();
            let opening = bounds.start;
            let closing = bounds.end - mark.len();
            let map = |i: usize| i - (i.saturating_sub(opening)).min(mark.len()) - (i.saturating_sub(closing)).min(mark.len());
            selection = map(selection.start)..map(selection.end);
            source.drain(closing..bounds.end);
            source.drain(opening..opening + mark.len());
        } else if paired.is_none() {
            source.insert_str(part.end, mark);
            source.insert_str(part.start, mark);
            if selection.end > part.end { selection.end += mark.len(); }
            selection.end += mark.len();
            if selection.start >= part.start { selection.start += mark.len(); }
        }
    }
    selection
}

fn enclosing_span(source: &str, selected: &Range<usize>, mark: &str) -> Option<Range<usize>> {
    let start = source[..selected.start].rfind('\n').map_or(0, |i| i + 1);
    let end = source[selected.end..].find('\n').map_or(source.len(), |i| selected.end + i);
    let input = format!("x {}", &source[start..end]);
    Parser::new(&input).into_offset_iter().find_map(|(event, range)| {
        if !matches!((event, mark), (Event::Start(Tag::Strong), "**") | (Event::Start(Tag::Emphasis), "*") | (Event::Code(_), "`")) || range.start < 2 {
            return None;
        }
        let outer = start + range.start - 2..start + range.end - 2;
        let raw = &source[outer.clone()];
        (raw.starts_with(mark) && raw.ends_with(mark)
            && outer.len() > 2 * mark.len()
            && (outer.start..=outer.start + mark.len()).contains(&selected.start)
            && (outer.end - mark.len()..=outer.end).contains(&selected.end)).then_some(outer)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_yields_formatted_runs_and_source_offsets() {
        let line = "# **café *today*** `a*b` ";
        let parsed = parse(line);
        assert_eq!(parsed.heading, 1);
        for run in &parsed.runs { assert_eq!(line[run.source.clone()], run.text); }
        assert!(parsed.runs.iter().any(|r| r.text == "today" && r.style.bold && r.style.italic));
        assert!(parsed.runs.iter().any(|r| r.text == "a*b" && r.style.code));
        assert_eq!(parse("- item").runs[0].text, "• ");
        assert_eq!(parse("2. item").runs[0].text, "2. ");
    }

    #[test]
    fn formatting_a_utf8_selection_twice_restores_source() {
        let mut text = "α\nβ".to_string();
        let range = blocks(&mut text, 0..5, Format::Numbered);
        assert_eq!(text, "1. α\n2. β");
        let range = spans(&mut text, range, "**");
        assert_eq!(text, "1. **α**\n2. **β**");
        let range = spans(&mut text, range, "**");
        assert_eq!(text, "1. α\n2. β");
        blocks(&mut text, range, Format::Numbered);
        assert_eq!(text, "α\nβ");
    }
}
