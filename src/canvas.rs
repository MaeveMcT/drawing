use std::{
    collections::HashSet,
    time::Duration,
};

use raylib::prelude::{Rectangle, Vector2};

use crate::card::{Card, CardTarget};
use crate::geometry::{rrect, rvec2};
use crate::document::{
    BoundingBox2D, CanvasImage, Point, Renderable, ResizeChange, Stroke, Text, TextColor, TextSize,
    Thing, ThingKey,
};
use crate::state::{Brush, BrushType, Mode, State, Tool};

#[derive(Default)]
pub(crate) struct Canvas {
    pointer_down: bool,
    stroke: Option<Stroke>,
    shape_start: Option<Vector2>,
    text: Option<TextDraft>,
    last_text_hit: Option<ThingKey>,
    moving: Option<(Vector2, Vector2)>,
    resize: Option<Resize>,
    card_press: Option<(ThingKey, Vector2)>,
    previous_card_click: Option<CardClick>,
    since_backspace: Duration,
}

pub(crate) struct CanvasPointer {
    pub position: Vector2,
    pub down: bool,
    pub tool_color_open_or_closed: bool,
    pub cycle_text: bool,
    pub interrupt_card_clicks: bool,
}

struct CardClick {
    key: ThingKey,
    position: Vector2,
    age: Duration,
}

const CARD_CLICK_INTERVAL: Duration = Duration::from_millis(350);
const CARD_CLICK_SLOP: f32 = 4.; // screen pixels

pub(crate) enum TextInput {
    Insert(char),
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Backspace,
    Delete,
    SelectAll,
    Newline,
    Commit,
    Cancel,
}

pub(crate) struct TextDraft {
    pub target: Option<ThingKey>,
    pub text: Text,
    pub cursor: usize,
    anchor: Option<usize>,
    pending_format: Option<crate::markdown::Format>,
    open_pair: Option<usize>,
    previous_style: Option<(TextSize, TextColor, crate::document::Typeface)>,
}

impl TextDraft {
    fn previous(&self) -> usize {
        self.text.content[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next(&self) -> usize {
        self.text.content[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |ch| self.cursor + ch.len_utf8())
    }

    pub(crate) fn selection(&self) -> Option<std::ops::Range<usize>> {
        let anchor = self.anchor.filter(|&anchor| anchor != self.cursor)?;
        Some(anchor.min(self.cursor)..anchor.max(self.cursor))
    }

    pub(crate) fn pending_format(&self) -> Option<crate::markdown::Format> {
        self.pending_format
    }

    fn clear_selection(&mut self) -> bool {
        let selection = self.selection();
        self.anchor = None;
        if let Some(range) = selection {
            self.cursor = range.start;
            self.text.content.drain(range);
            true
        } else {
            false
        }
    }

    fn finish_pair(&mut self) {
        if self.open_pair.take().is_some() {
            self.cursor += self.pending_format.and_then(crate::markdown::Format::delimiter).unwrap().len();
        }
    }

    fn insert(&mut self, mut content: String) {
        content.retain(|ch| ch != '\0');
        if content.is_empty() { return; }
        self.clear_selection();
        if let Some(mark) = self.pending_format.and_then(crate::markdown::Format::delimiter) {
            for ch in content.chars() {
                if ch.is_whitespace() {
                    self.finish_pair();
                } else if self.open_pair.is_none() {
                    self.text.content.insert_str(self.cursor, mark);
                    self.text.content.insert_str(self.cursor, mark);
                    self.open_pair = Some(self.cursor);
                    self.cursor += mark.len();
                }
                // Escape typed Markdown punctuation within a toolbar-created span.
                if self.open_pair.is_some() && mark != "`" && matches!(ch, '*' | '_' | '`' | '\\') {
                    self.text.content.insert(self.cursor, '\\');
                    self.cursor += 1;
                }
                self.text.content.insert(self.cursor, ch);
                self.cursor += ch.len_utf8();
            }
        } else {
            self.text.content.insert_str(self.cursor, &content);
            self.cursor += content.len();
        }
    }

    fn format(&mut self, format: crate::markdown::Format) {
        self.text.markdown = true;
        self.finish_pair();
        let previous = self.pending_format.take();
        let selection = self.selection();
        let had_selection = selection.is_some();
        let range = if let Some(mark) = format.delimiter() {
            let Some(range) = selection else {
                self.pending_format = (previous != Some(format)).then_some(format);
                return;
            };
            crate::markdown::spans(&mut self.text.content, range, mark)
        } else {
            crate::markdown::blocks(&mut self.text.content, selection.unwrap_or(self.cursor..self.cursor), format)
        };
        self.anchor = had_selection.then_some(range.start);
        self.cursor = range.end;
    }
}

/// Detached object data, never keys into a live drawing. The origin is the
/// top-left of the group, regardless of which item is backmost.
#[derive(Clone)]
pub(crate) struct ObjectCopy {
    pub things: Vec<Thing>,
    groups: Vec<Vec<usize>>,
    origin: Vector2,
}
impl ObjectCopy {
    pub fn from_selection(state: &State) -> Option<Self> {
        let (things, groups) = state.drawing.copy_objects(&state.selected_things);
        // Text bounds start at the label position; the extent isn't needed.
        let origin = things
            .iter()
            .filter_map(|t| t.bounding_box(&|_| Vector2::zero()).map(|b| b.min))
            .reduce(|a, b| rvec2(a.x.min(b.x), a.y.min(b.y)))?;
        Some(Self {
            things,
            groups,
            origin,
        })
    }
    fn place(self, state: &mut State, offset: Vector2) {
        let mut things = self.things;
        for t in &mut things {
            t.translate(offset);
        }
        let keys = state.drawing.add_objects_with_undo(things, self.groups);
        state.select(keys);
    }
    pub fn duplicate(self, state: &mut State) {
        self.place(state, rvec2(24, 24) * state.units_per_pixel());
    }
}

#[derive(Clone)]
pub(crate) enum Paste {
    Objects(ObjectCopy),
    Text(String),
    Card(CardTarget),
    Image {
        width: u32,
        height: u32,
        png_data: Vec<u8>,
    },
}

struct Resize {
    anchor: Vector2,
    diagonal: Vector2,
    changes: Vec<ResizeChange>,
}

pub(crate) fn shape(stroke: &mut Stroke, kind: BrushType, start: Vector2, end: Vector2, units_per_pixel: f32) {
    stroke.straight = true;
    stroke.points.clear();
    let mut push = |p: Vector2| stroke.points.push(Point { x: p.x, y: p.y });
    let delta = end - start;
    match kind {
        BrushType::Box => {
            for p in [
                start,
                rvec2(end.x, start.y),
                end,
                rvec2(start.x, end.y),
                start,
            ] {
                push(p);
            }
        }
        BrushType::Oval => {
            let center = (start + end) * 0.5;
            for i in 0..=64 {
                let (s, c) = (std::f32::consts::TAU * i as f32 / 64.).sin_cos();
                push(center + rvec2(delta.x * c, delta.y * s) * 0.5);
            }
        }
        _ => {
            push(start);
            push(end);
            if kind == BrushType::Arrow && delta.length() > 0. {
                let head = delta.normalize()
                    * (stroke.brush_size * 3.)
                        .max(16. * units_per_pixel)
                        .min(delta.length() * 0.5);
                let side = rvec2(-head.y, head.x) * 0.55;
                push(end - head + side);
                push(end);
                push(end - head - side);
            }
        }
    }
}

impl Canvas {
    pub(crate) fn update_pointer(
        &mut self,
        state: &mut State,
        brush: &Brush,
        pointer: CanvasPointer,
        elapsed: Duration,
        index: Option<&crate::spatial::SpatialIndex>,
        measure_text: impl Fn(&Text) -> Vector2,
    ) -> Option<ThingKey> {
        self.since_backspace += elapsed;
        if let Some(previous) = &mut self.previous_card_click {
            previous.age += elapsed;
        }
        if pointer.interrupt_card_clicks
            || !matches!(state.mode, Mode::UsingTool(Tool::Selection | Tool::Move))
        {
            self.previous_card_click = None;
        }
        let was_down = std::mem::replace(&mut self.pointer_down, pointer.down);
        let released = was_down && !pointer.down;
        let pressed = !was_down && pointer.down;
        let Mode::UsingTool(tool) = state.mode else {
            return None;
        };
        let position = pointer.position;
        // Input precedes renderer preparation. An edit since the last frame
        // makes the broad phase stale; fall back to the current drawing.
        let index = index.filter(|_| !state.drawing.has_pending_changes());
        match tool {
            Tool::Brush => {
                let scale = state.units_per_pixel();
                let width = brush.brush_size * scale;
                if pointer.down && !pointer.tool_color_open_or_closed {
                    if brush.brush_type == BrushType::Deleting {
                        let strokes = state.drawing.strokes_within_point(position, width);
                        state.drawing.delete_strokes(strokes);
                    } else {
                        let stroke = self
                            .stroke
                            .get_or_insert_with(|| Stroke::new(state.foreground_color.0, width));
                        if brush.brush_type == BrushType::Drawing {
                            // Four identical controls already form a constant cubic
                            // span. Extra frames at rest add no geometry.
                            let point = Point { x: position.x, y: position.y };
                            if !stroke.points.last_chunk::<4>()
                                .is_some_and(|tail| tail.iter().all(|p| *p == point))
                            {
                                stroke.points.push(point);
                            }
                        } else {
                            let origin = *self.shape_start.get_or_insert(position);
                            shape(stroke, brush.brush_type, origin, position, scale);
                        }
                    }
                }
                if released {
                    if let Some(mut stroke) = self.stroke.take() {
                        if let Some(origin) = self.shape_start.take() {
                            if origin == position {
                                return None;
                            }
                            shape(&mut stroke, brush.brush_type, origin, position, scale);
                        }
                        state.drawing.add_thing_with_undo(Thing {
                            kind: Renderable::Stroke(stroke),
                        });
                    }
                }
            }
            Tool::Text if pressed && !pointer.tool_color_open_or_closed => {
                self.begin_text(state, position, pointer.cycle_text, &measure_text);
            }
            Tool::Selection | Tool::Move => {
                let slop = CARD_CLICK_SLOP * state.units_per_pixel();
                if pressed {
                    self.card_press = self
                        .begin_selection(state, position, index, &measure_text)
                        .map(|key| (key, position));
                    if self.card_press.is_none() {
                        self.previous_card_click = None;
                    }
                } else if state.mouse_drag_box.is_some() {
                    Self::update_selection(state, position, pointer.down, index, &measure_text);
                } else if released {
                    let click = self
                        .card_press
                        .take()
                        .filter(|(_, start)| start.distance(position) <= slop);
                    // Small position jitter on a card click is not a move edit.
                    self.commit_transform(state, click.map_or(position, |(_, start)| start));
                    if let Some((key, position)) = click {
                        return self.complete_card_click(key, position, slop);
                    }
                    self.previous_card_click = None;
                } else if pointer.down {
                    if self
                        .card_press
                        .is_some_and(|(_, start)| start.distance(position) > slop)
                    {
                        self.card_press = None;
                        self.previous_card_click = None;
                    }
                    if let Some(resize) = &mut self.resize {
                        resize.preview(state, position);
                    }
                    if self.card_press.is_none() {
                        if let Some((_, current)) = &mut self.moving {
                            *current = position;
                        }
                    }
                }
            }
            _ => {}
        }
        None
    }

    fn complete_card_click(
        &mut self,
        key: ThingKey,
        position: Vector2,
        slop: f32,
    ) -> Option<ThingKey> {
        if self.previous_card_click.take().is_some_and(|previous| {
            previous.key == key
                && previous.age <= CARD_CLICK_INTERVAL
                && previous.position.distance(position) <= slop
        }) {
            Some(key)
        } else {
            self.previous_card_click = Some(CardClick {
                key,
                position,
                age: Duration::ZERO,
            });
            None
        }
    }

    fn update_selection(
        state: &mut State,
        position: Vector2,
        down: bool,
        index: Option<&crate::spatial::SpatialIndex>,
        measure_text: &impl Fn(&Text) -> Vector2,
    ) {
        if down {
            state.mouse_drag_box = Some(BoundingBox2D {
                min: state.mouse_drag_box.map_or(position, |bounds| bounds.min),
                max: position,
            });
        } else if let Some(bounds) = state.mouse_drag_box.take() {
            let selection = BoundingBox2D {
                min: bounds.min,
                max: position,
            }
            .rect();
            if selection.width == 0. && selection.height == 0. {
                return;
            }
            if let Some(index) = index {
                let mut keys = Vec::new();
                index.query(selection, &mut keys);
                state.select(keys);
                return;
            }
            let selected = state
                .drawing
                .things()
                .filter(|(_, thing)| {
                    thing
                        .bounding_box(measure_text)
                        .is_some_and(|bounds| bounds.rect().check_collision_recs(selection))
                })
                .map(|(key, _)| key)
                .collect();
            state.select(selected);
        }
    }

    fn begin_selection(
        &mut self,
        state: &mut State,
        position: Vector2,
        index: Option<&crate::spatial::SpatialIndex>,
        measure_text: &impl Fn(&Text) -> Vector2,
    ) -> Option<ThingKey> {
        if let Some((anchor, _)) = selection_handle(state, measure_text)
            .filter(|(_, handle)| handle.check_collision_point_rec(position))
        {
            self.resize = Some(Resize {
                anchor,
                diagonal: position - anchor,
                changes: state.drawing.capture_resize_changes(&state.selected_things),
            });
            return None;
        }
        // Match the renderer's stacking order.
        let direct = if let Some(index) = index {
            // Include the three-pixel path tolerance plus a pixel for exact
            // edge hits (rectangle intersection uses strict inequalities).
            let pad = 4. * state.units_per_pixel();
            let mut keys = Vec::new();
            index.query(rrect(position.x - pad, position.y - pad, 2. * pad, 2. * pad), &mut keys);
            let candidates = keys.into_iter().filter_map(|key| Some((key, state.drawing.thing(key)?)));
            frontmost_hit(state, position, measure_text, candidates)
        } else {
            thing_at(state, position, measure_text)
        };
        let card = direct
            .and_then(|(key, thing)| matches!(thing.kind, Renderable::Card(_)).then_some(key));
        let hit = direct
            .map(|(key, _)| key)
            // Empty space in a group is a drag target, but it must not cover
            // actual objects. For overlapping gaps, pick the frontmost group.
            .or_else(|| {
                state
                    .drawing
                    .groups()
                    .filter(|members| {
                        combined_bounds(state, members, measure_text)
                            .is_some_and(|bounds| bounds.rect().check_collision_point_rec(position))
                    })
                    .flatten()
                    .filter_map(|&key| state.drawing.thing(key).map(|thing| (key, thing)))
                    .max_by_key(|&(key, _)| state.drawing.stacking_rank(key))
                    .map(|(key, _)| key)
            });
        if let Some(key) = hit {
            if !state.selected_things.contains(&key) {
                state.select(vec![key]);
            }
            self.moving = Some((position, position));
        } else {
            state.select(Vec::new());
            state.mouse_drag_box = Some(BoundingBox2D {
                min: position,
                max: position,
            });
        }
        card
    }

    fn commit_transform(&mut self, state: &mut State, position: Vector2) {
        if let Some(mut resize) = self.resize.take() {
            resize.preview(state, position);
            state.drawing.commit_resize_with_undo(resize.changes);
        } else if let Some((start, _)) = self.moving.take() {
            state
                .drawing
                .move_things_with_undo(&state.selected_things, position - start);
        }
    }

    fn begin_text(
        &mut self,
        state: &mut State,
        position: Vector2,
        cycle: bool,
        measure: &impl Fn(&Text) -> Vector2,
    ) {
        // Drawing and hit-testing use the same bounds and order; work from
        // front to back among text objects, independent of strokes/images.
        let mut hits: Vec<_> = state
            .drawing
            .things()
            .filter_map(|(key, thing)| {
                let Renderable::Text(text) = &thing.kind else {
                    return None;
                };
                thing
                    .bounding_box(measure)?
                    .rect()
                    .check_collision_point_rec(position)
                    .then_some((key, text))
            })
            .collect();
        hits.sort_unstable_by_key(|&(key, _)| std::cmp::Reverse(state.drawing.stacking_rank(key)));
        let target = if cycle && hits.len() > 1 {
            let previous = hits
                .iter()
                .position(|(key, _)| Some(*key) == self.last_text_hit)
                .unwrap_or(0);
            hits.get((previous + 1) % hits.len()).copied()
        } else {
            hits.first().copied()
        };
        let (target, text) = if let Some((key, text)) = target {
            (Some(key), text.clone())
        } else {
            (None, text_at(state, position, String::new()))
        };
        self.start_text(state, target, text);
    }

    pub(crate) fn edit_selected_text(&mut self, state: &mut State) {
        let [key] = state.selected_things.as_slice() else { return; };
        let Some(Thing { kind: Renderable::Text(text) }) = state.drawing.thing(*key) else { return; };
        let (key, text) = (*key, text.clone());
        state.select(Vec::new());
        self.start_text(state, Some(key), text);
    }

    fn start_text(&mut self, state: &mut State, target: Option<ThingKey>, text: Text) {
        let previous_style = target.map(|_| {
            let previous = (state.text_size, state.text_color, state.font);
            state.font = text.font;
            state.text_size = text.size;
            state.text_color = text.color;
            previous
        });
        self.last_text_hit = target;
        self.text = Some(TextDraft {
            target,
            cursor: text.content.len(),
            text,
            anchor: None,
            pending_format: None,
            open_pair: None,
            previous_style,
        });
        state.mode = Mode::TypingText;
    }

    pub(crate) fn edit_text(&mut self, state: &mut State, input: TextInput) {
        self.edit_text_selecting(state, input, false);
    }

    pub(crate) fn point_text_caret(&mut self, mut offset: usize, extend: bool) {
        let Some(draft) = &mut self.text else { return; };
        offset = offset.min(draft.text.content.len());
        while !draft.text.content.is_char_boundary(offset) { offset -= 1; }
        draft.open_pair = None;
        draft.pending_format = None;
        if extend {
            draft.anchor.get_or_insert(draft.cursor);
        } else {
            draft.anchor = Some(offset);
        }
        draft.cursor = offset;
    }

    pub(crate) fn format_text(&mut self, format: crate::markdown::Format) {
        if let Some(draft) = &mut self.text {
            draft.format(format);
        }
    }

    pub(crate) fn edit_text_selecting(&mut self, state: &mut State, input: TextInput, extend: bool) {
        use TextInput::*;
        let Some(draft) = &mut self.text else {
            return;
        };
        match input {
            Insert(ch) => draft.insert(ch.to_string()),
            Newline => draft.insert("\n".into()),
            SelectAll => {
                draft.finish_pair();
                draft.pending_format = None;
                draft.anchor = Some(0);
                draft.cursor = draft.text.content.len();
            }
            Left | Right | Up | Down | Home | End => {
                let inside_pair = draft.open_pair.is_some();
                if matches!(input, Right | Down | Up | End) {
                    draft.finish_pair();
                } else {
                    draft.open_pair = None;
                }
                draft.pending_format = None;
                let selection = draft.selection();
                if extend {
                    draft.anchor.get_or_insert(draft.cursor);
                } else {
                    draft.anchor = None;
                }
                draft.cursor = match input {
                    Left if !extend && selection.is_some() => selection.unwrap().start,
                    Right if !extend && selection.is_some() => selection.unwrap().end,
                    Right if inside_pair => draft.cursor,
                    Left | Right if draft.text.markdown => {
                        let left = matches!(input, Left);
                        crate::markdown::adjacent_char(&draft.text.content, draft.cursor, left)
                            .map_or_else(|| if left { draft.previous() } else { draft.next() }, |r| if left { r.start } else { r.end })
                    }
                    Left => draft.previous(),
                    Right => draft.next(),
                    Up | Down => {
                        let content = &draft.text.content;
                        let start = content[..draft.cursor].rfind('\n').map_or(0, |i| i + 1);
                        let column = content[start..draft.cursor].chars().count();
                        let adjacent = if matches!(input, Up) {
                            start
                                .checked_sub(1)
                                .map(|end| (content[..end].rfind('\n').map_or(0, |i| i + 1), end))
                        } else {
                            content[draft.cursor..].find('\n').map(|gap| {
                                let start = draft.cursor + gap + 1;
                                let end = content[start..]
                                    .find('\n')
                                    .map_or(content.len(), |gap| start + gap);
                                (start, end)
                            })
                        };
                        adjacent.map_or(draft.cursor, |(start, end)| {
                            content[start..end]
                                .char_indices()
                                .nth(column)
                                .map_or(end, |(i, _)| start + i)
                        })
                    }
                    Home => draft.text.content[..draft.cursor]
                        .rfind('\n')
                        .map_or(0, |i| i + 1),
                    End => draft.text.content[draft.cursor..]
                        .find('\n')
                        .map_or(draft.text.content.len(), |i| draft.cursor + i),
                    _ => unreachable!(),
                };
            }
            Backspace | Delete => {
                if matches!(input, Backspace) {
                    if self.since_backspace < Duration::from_millis(100) {
                        return;
                    }
                    self.since_backspace = Duration::ZERO;
                }
                if !draft.clear_selection() {
                    if let Some(pair) = draft.open_pair
                        && let Some(mark) = draft.pending_format.and_then(crate::markdown::Format::delimiter)
                    {
                        if matches!(input, Delete) {
                            draft.finish_pair();
                        } else {
                            let prev = draft.previous();
                            let first = pair + mark.len();
                            let start = if prev > first && draft.text.content.as_bytes()[prev - 1] == b'\\' { prev - 1 } else { prev };
                            if start == first {
                                draft.text.content.drain(pair..draft.cursor + mark.len());
                                draft.cursor = pair;
                                draft.open_pair = None;
                            } else {
                                draft.text.content.drain(start..draft.cursor);
                                draft.cursor = start;
                            }
                            return;
                        }
                    }
                    let back = matches!(input, Backspace);
                    let rich = draft.text.markdown.then(|| crate::markdown::deletion_span(&draft.text.content, draft.cursor, back)).flatten();
                    let range = rich.unwrap_or_else(|| if back { draft.previous()..draft.cursor } else { draft.cursor..draft.next() });
                    draft.cursor = range.start;
                    draft.text.content.drain(range);
                }
            }
            Commit | Cancel => {
                let mut draft = self.text.take().unwrap();
                if matches!(input, Commit) {
                    draft.text.font = state.font;
                    draft.text.color = state.text_color;
                    draft.text.size = state.text_size;
                    if let Some(key) = draft.target {
                        state.drawing.edit_text_with_undo(key, draft.text);
                    } else if !draft.text.content.is_empty() {
                        state.drawing.add_thing_with_undo(Thing {
                            kind: Renderable::Text(draft.text),
                        });
                    }
                }
                state.mode = if let Some((size, color, font)) = draft.previous_style {
                    if matches!(input, Cancel) {
                        state.font = font;
                        state.text_size = size;
                        state.text_color = color;
                    }
                    Mode::UsingTool(Tool::Text)
                } else {
                    Mode::default()
                };
            }
        }
    }

    pub(crate) fn paste(&mut self, state: &mut State, position: Vector2, paste: Paste) {
        self.paste_many(state, position, [paste]);
    }

    pub fn paste_many(
        &mut self,
        state: &mut State,
        mut position: Vector2,
        items: impl IntoIterator<Item = Paste>,
    ) {
        let mut things = Vec::new();
        for paste in items {
            let kind = match paste {
                Paste::Objects(copy) => {
                    let offset = position - copy.origin;
                    copy.place(state, offset);
                    return;
                }
                Paste::Text(mut content) => {
                    content.retain(|ch| ch != '\0');
                    if let Some(draft) = self
                        .text
                        .as_mut()
                        .filter(|_| state.mode == Mode::TypingText)
                    {
                        draft.insert(content);
                        return;
                    }
                    if content.is_empty() {
                        return;
                    }
                    if let Some(target) = CardTarget::from_text(&content) {
                        Renderable::Card(card_at(state, position, target))
                    } else {
                        Renderable::Text(text_at(state, position, content))
                    }
                }
                Paste::Card(target) => Renderable::Card(card_at(state, position, target)),
                Paste::Image {
                    width,
                    height,
                    png_data,
                } => Renderable::Image(image_at(state, position, width, height, png_data)),
            };
            let pixel = state.units_per_pixel();
            position += match &kind {
                Renderable::Card(card) => rvec2(0., card.rect.height + 12. * pixel),
                _ => rvec2(28, 28) * pixel,
            };
            things.push(Thing { kind });
        }
        if !things.is_empty() {
            if self.text.is_some() {
                self.edit_text(state, TextInput::Commit);
            }
            let keys = state.drawing.add_objects_with_undo(things, Vec::new());
            state.select(keys);
        }
    }

    pub(crate) fn pointer_down(&self) -> bool {
        self.pointer_down
    }

    pub(crate) fn stroke(&self) -> Option<&Stroke> {
        self.stroke.as_ref()
    }

    pub(crate) fn text(&self) -> Option<&TextDraft> {
        self.text.as_ref()
    }

    pub(crate) fn move_offset(&self) -> Option<Vector2> {
        self.moving.map(|(start, current)| current - start)
    }
}

pub(crate) fn thing_at<'a>(
    state: &'a State,
    position: Vector2,
    measure_text: &impl Fn(&Text) -> Vector2,
) -> Option<(ThingKey, &'a Thing)> {
    frontmost_hit(state, position, measure_text, state.drawing.things())
}

fn frontmost_hit<'a>(
    state: &State,
    position: Vector2,
    measure_text: &impl Fn(&Text) -> Vector2,
    candidates: impl Iterator<Item = (ThingKey, &'a Thing)>,
) -> Option<(ThingKey, &'a Thing)> {
    candidates
        .filter(|(_, thing)| match &thing.kind {
            Renderable::Stroke(s) => s.hits_path(position, 3. * state.units_per_pixel()),
            _ => thing
                .bounding_box(measure_text)
                .is_some_and(|bounds| bounds.rect().check_collision_point_rec(position)),
        })
        .max_by_key(|&(key, _)| state.drawing.stacking_rank(key))
}

pub(crate) fn image_at(state: &State, position: Vector2, width: u32, height: u32, png_data: Vec<u8>) -> CanvasImage {
    let pixel = state.units_per_pixel();
    CanvasImage {
        rect: rrect(position.x, position.y, width as f32 * pixel, height as f32 * pixel),
        png_data: png_data.into(),
    }
}

pub(crate) fn card_at(state: &State, position: Vector2, target: CardTarget) -> Card {
    use crate::card::MediaKind;
    if target.html_path().is_some() {
        return preview_at(state, position, target);
    }
    let pixel = state.units_per_pixel();
    let (width, height) = match target.media_kind() {
        Some(MediaKind::Audio) => (320., 93.),
        Some(MediaKind::Video) => (320., 242.),
        None => (260., 64.),
    };
    Card {
        rect: rrect(position.x, position.y, width * pixel, height * pixel),
        target,
    }
}

pub(crate) fn preview_at(state: &State, position: Vector2, target: CardTarget) -> Card {
    let pixel = state.units_per_pixel();
    Card {
        rect: rrect(position.x, position.y, Card::PREVIEW_WIDTH * pixel, Card::PREVIEW_HEIGHT * pixel),
        target,
    }
}

fn text_at(state: &State, position: Vector2, content: String) -> Text {
    Text {
        content,
        markdown: false,
        position: Some(position),
        size: state.text_size,
        font: state.font,
        scale: state.units_per_pixel(),
        color: state.text_color,
    }
}

fn combined_bounds(
    state: &State,
    keys: &[ThingKey],
    measure_text: &impl Fn(&Text) -> Vector2,
) -> Option<BoundingBox2D> {
    keys.iter()
        .filter_map(|&key| state.drawing.thing(key))
        .filter_map(|thing| thing.bounding_box(measure_text))
        .reduce(BoundingBox2D::union)
}

/// One outline per selected group and one per ungrouped object.
pub(crate) fn selection_bounds(
    state: &State,
    measure_text: &impl Fn(&Text) -> Vector2,
) -> Vec<BoundingBox2D> {
    if state.selected_things.is_empty() {
        return Vec::new();
    }
    let mut grouped = HashSet::new();
    let mut bounds: Vec<_> = state
        .drawing
        .groups_intersecting(&state.selected_things)
        .filter_map(|members| {
            grouped.extend(members.iter().copied());
            combined_bounds(state, members, measure_text)
        })
        .collect();
    bounds.extend(
        state
            .selected_things
            .iter()
            .filter(|key| !grouped.contains(key))
            .filter_map(|&key| state.drawing.thing(key))
            .filter_map(|thing| thing.bounding_box(measure_text)),
    );
    bounds
}

pub(crate) fn selection_handle(
    state: &State,
    measure_text: &impl Fn(&Text) -> Vector2,
) -> Option<(Vector2, Rectangle)> {
    let bounds = combined_bounds(state, &state.selected_things, measure_text)?;
    let size = 14.0 * state.units_per_pixel();
    let handle = rrect(
        bounds.max.x - size / 2.0,
        bounds.max.y - size / 2.0,
        size,
        size,
    );
    Some((bounds.min, handle))
}

impl Resize {
    fn preview(&mut self, state: &mut State, position: Vector2) {
        let current = position - self.anchor;
        let denominator = self.diagonal.dot(self.diagonal);
        let scale = if denominator == 0. {
            1.0
        } else {
            (current.dot(self.diagonal) / denominator).max(0.05)
        };
        state
            .drawing
            .preview_resize(&mut self.changes, self.anchor, scale);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{TextColor, TextSize};
    use raylib::color::Color;

    fn measure_text(text: &Text) -> Vector2 {
        rvec2(text.size.0 as f32, text.size.0 as f32) * text.scale
    }

    fn pointer(
        canvas: &mut Canvas,
        state: &mut State,
        position: Vector2,
        down: bool,
    ) -> Option<ThingKey> {
        pointer_with_alt(canvas, state, position, down, false)
    }

    fn pointer_with_alt(
        canvas: &mut Canvas,
        state: &mut State,
        position: Vector2,
        down: bool,
        alt: bool,
    ) -> Option<ThingKey> {
        canvas.update_pointer(
            state,
            &Brush {
                brush_type: BrushType::Drawing,
                brush_size: 10.0,
            },
            CanvasPointer {
                position,
                down,
                tool_color_open_or_closed: false,
                cycle_text: alt,
                interrupt_card_clicks: false,
            },
            Duration::from_millis(100),
            None,
            measure_text,
        )
    }

    #[test]
    fn card_activates_on_double_click_without_moving_on_pointer_jitter() {
        let mut state = State::default();
        let mut canvas = Canvas::default();
        let origin = rvec2(100, 100);
        let at = origin + rvec2(20, 20);
        let jitter = rvec2(2, 1);
        canvas.paste(
            &mut state,
            origin,
            Paste::Text("https://example.test".into()),
        );
        let key = state.selected_things[0];
        assert_eq!(pointer(&mut canvas, &mut state, at, true), None);
        assert_eq!(pointer(&mut canvas, &mut state, at + jitter, false), None);
        assert_eq!(pointer(&mut canvas, &mut state, at + jitter, true), None);
        assert_eq!(pointer(&mut canvas, &mut state, at, false), Some(key));
        assert_eq!(state.drawing.history_depths(), (1, 0));
        assert_eq!(
            state
                .drawing
                .thing(key)
                .unwrap()
                .bounding_box(&measure_text)
                .unwrap()
                .min,
            origin
        );
    }

    #[test]
    fn late_clicks_and_drags_do_not_activate_cards() {
        let mut state = State::default();
        let mut canvas = Canvas::default();
        let origin = rvec2(100, 100);
        let at = origin + rvec2(20, 20);
        canvas.paste(
            &mut state,
            origin,
            Paste::Text("https://example.test".into()),
        );
        pointer(&mut canvas, &mut state, at, true);
        pointer(&mut canvas, &mut state, at, false);
        for _ in 0..4 {
            pointer(&mut canvas, &mut state, at, false);
        }
        pointer(&mut canvas, &mut state, at, true);
        assert_eq!(pointer(&mut canvas, &mut state, at, false), None);

        pointer(&mut canvas, &mut state, at, true);
        let moved = at + rvec2(30, 30);
        pointer(&mut canvas, &mut state, moved, true);
        assert_eq!(pointer(&mut canvas, &mut state, moved, false), None);
        pointer(&mut canvas, &mut state, moved, true);
        assert_eq!(pointer(&mut canvas, &mut state, moved, false), None);
        assert_eq!(state.drawing.history_depths(), (2, 0));
    }

    #[test]
    fn box_is_one_erasable_outline_even_when_dragged_backwards() {
        let mut stroke = Stroke::new(Color::BLACK, 4.);
        shape(
            &mut stroke,
            BrushType::Box,
            rvec2(100, 100),
            rvec2(0, 0),
            1.,
        );
        let mut state = State::default();
        let key = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(stroke),
        });
        assert_eq!(state.drawing.strokes_within_point(rvec2(50, 0), 2.), [key]);
        assert!(state
            .drawing
            .strokes_within_point(rvec2(50, 50), 2.)
            .is_empty());
        state.drawing.undo();
        assert!(state.drawing.thing(key).is_none());
    }

    #[test]
    fn stationary_brush_does_not_accumulate_a_sample_per_frame() {
        let mut canvas = Canvas::default();
        let mut state = State::default();
        for _ in 0..1000 {
            pointer(&mut canvas, &mut state, rvec2(10, 20), true);
        }
        pointer(&mut canvas, &mut state, rvec2(11, 20), true);
        let points = &canvas.stroke().unwrap().points;
        assert_eq!(points.len(), 5);
        assert_eq!(points[4], Point { x: 11., y: 20. });
    }

    #[test]
    fn stroke_is_a_preview_until_release_then_undo_removes_it() {
        let mut canvas = Canvas::default();
        let mut state = State::default();
        state.foreground_color.0 = Color::RED;
        pointer(&mut canvas, &mut state, rvec2(10, 20), true);
        state.foreground_color.0 = Color::BLUE;
        pointer(&mut canvas, &mut state, rvec2(20, 30), true);
        assert!(state.drawing.things().next().is_none());
        assert_eq!(canvas.stroke().unwrap().points.len(), 2);

        pointer(&mut canvas, &mut state, rvec2(30, 40), false);
        assert!(canvas.stroke().is_none());
        let Renderable::Stroke(stroke) = &state.drawing.things().next().unwrap().1.kind else {
            panic!("expected stroke");
        };
        assert_eq!(stroke.color, Color::RED);
        assert_eq!(
            stroke.points,
            [Point { x: 10.0, y: 20.0 }, Point { x: 20.0, y: 30.0 }]
        );
        state.drawing.undo();
        assert!(state.drawing.things().next().is_none());
    }

    #[test]
    fn a_tool_switch_waits_for_the_active_stroke_to_commit() {
        use crate::commands::{CommandQueue, PressCommand};

        let mut canvas = Canvas::default();
        let mut state = State::default();
        let mut commands = CommandQueue::default();
        let mut brush = Brush {
            brush_type: BrushType::Drawing,
            brush_size: 10.0,
        };
        pointer(&mut canvas, &mut state, rvec2(10, 20), true);
        assert!(commands
            .ready([PressCommand::UseTextTool], canvas.pointer_down(), false)
            .is_empty());
        assert!(canvas.stroke().is_some());

        pointer(&mut canvas, &mut state, rvec2(20, 30), false);
        for command in commands.ready([], canvas.pointer_down(), false) {
            assert!(command.apply(&mut state, &mut brush).is_none());
        }
        assert!(canvas.stroke().is_none());
        assert_eq!(state.mode, Mode::UsingTool(Tool::Text));
        assert_eq!(state.drawing.things().count(), 1);
        assert!(commands.ready([], false, false).is_empty());
        state.drawing.undo();
        assert!(state.drawing.things().next().is_none());
    }

    #[test]
    fn typed_and_pasted_text_commit_together_with_current_style() {
        let mut canvas = Canvas::default();
        let mut state = State {
            mode: Mode::UsingTool(Tool::Text),
            ..State::default()
        };
        pointer(&mut canvas, &mut state, rvec2(20, 30), true);
        assert_eq!(state.mode, Mode::TypingText);
        canvas.edit_text(&mut state, TextInput::Insert('é'));
        canvas.paste(&mut state, rvec2(100, 200), Paste::Text("π!".into()));
        canvas.edit_text(&mut state, TextInput::Backspace);
        assert_eq!(canvas.text().unwrap().text.content, "éπ");
        assert!(state.drawing.things().next().is_none());

        state.font = crate::document::Typeface::Plex;
        state.text_size = TextSize(24);
        state.text_color = TextColor(Color::BLUE);
        canvas.edit_text(&mut state, TextInput::Commit);
        assert_eq!(state.mode, Mode::default());
        assert!(canvas.text().is_none());
        assert_eq!(only_text(&state).content, "éπ");
        assert_eq!(only_text(&state).position, Some(rvec2(20, 30)));
        assert_eq!(only_text(&state).font, crate::document::Typeface::Plex);
        assert_eq!(only_text(&state).size, TextSize(24));
        assert_eq!(only_text(&state).color, TextColor(Color::BLUE));
        state.drawing.undo();
        assert!(state.drawing.things().next().is_none());
    }

    #[test]
    fn a_url_pasted_into_a_text_draft_stays_literal() {
        let mut state = State {
            mode: Mode::UsingTool(Tool::Text),
            ..State::default()
        };
        let mut canvas = Canvas::default();
        let at = rvec2(20, 30);
        pointer(&mut canvas, &mut state, at, true);
        canvas.paste(&mut state, at, Paste::Text("https://example.test/".into()));
        canvas.edit_text(&mut state, TextInput::Commit);
        assert_eq!(only_text(&state).content, "https://example.test/");
    }

    #[test]
    fn text_edit_targets_the_front_object_and_alt_reaches_the_one_behind_it() {
        fn content(state: &State, key: ThingKey) -> &str {
            let Renderable::Text(text) = &state.drawing.thing(key).unwrap().kind else {
                panic!("expected text");
            };
            &text.content
        }
        let mut state = State {
            mode: Mode::UsingTool(Tool::Text),
            ..State::default()
        };
        let mut canvas = Canvas::default();
        let at = rvec2(20, 30);
        let back = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Text(text_at(&state, at, "back".into())),
        });
        let front = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Text(text_at(&state, at, "aé".into())),
        });
        pointer(&mut canvas, &mut state, at + rvec2(5, 5), true);
        pointer(&mut canvas, &mut state, at + rvec2(5, 5), false);
        assert_eq!(canvas.text().unwrap().target, Some(front));
        canvas.edit_text(&mut state, TextInput::Left);
        canvas.edit_text(&mut state, TextInput::Insert('β'));
        assert_eq!(content(&state, front), "aé"); // Draft hasn't mutated the drawing.
        canvas.edit_text(&mut state, TextInput::Commit);
        assert_eq!(content(&state, front), "aβé");
        state.drawing.undo();
        assert_eq!(content(&state, front), "aé");
        state.drawing.redo();
        assert_eq!(content(&state, front), "aβé");

        pointer_with_alt(&mut canvas, &mut state, at + rvec2(5, 5), true, true);
        assert_eq!(canvas.text().unwrap().target, Some(back));
        canvas.edit_text(&mut state, TextInput::SelectAll);
        canvas.edit_text(&mut state, TextInput::Insert('X'));
        canvas.edit_text(&mut state, TextInput::Cancel);
        assert_eq!(content(&state, back), "back");
        assert_eq!(state.drawing.history_counts(), (3, 0, 0));
    }

    #[test]
    fn committing_an_edit_reuses_the_label_style_but_cancel_restores_it() {
        use crate::document::Typeface;

        let mut state = State {
            mode: Mode::UsingTool(Tool::Text),
            ..State::default()
        };
        let mut canvas = Canvas::default();
        let at = rvec2(20, 30);
        state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Text(Text {
                font: Typeface::Plex,
                size: TextSize(28),
                color: TextColor(Color::BLUE),
                ..text_at(&state, at, "Label".into())
            }),
        });
        let original_style = (state.font, state.text_size, state.text_color);
        pointer(&mut canvas, &mut state, at + rvec2(5, 5), true);
        pointer(&mut canvas, &mut state, at + rvec2(5, 5), false);
        state.text_color = TextColor(Color::RED);
        canvas.edit_text(&mut state, TextInput::Cancel);
        assert_eq!(
            (state.font, state.text_size, state.text_color),
            original_style
        );
        assert_eq!(only_text(&state).color, TextColor(Color::BLUE));

        pointer(&mut canvas, &mut state, at + rvec2(5, 5), true);
        pointer(&mut canvas, &mut state, at + rvec2(5, 5), false);
        state.text_size = TextSize(34);
        canvas.edit_text(&mut state, TextInput::Commit);
        pointer(&mut canvas, &mut state, rvec2(200, 200), true);
        let draft = &canvas.text().unwrap().text;
        assert_eq!(draft.font, Typeface::Plex);
        assert_eq!(draft.size, TextSize(34));
        assert_eq!(draft.color, TextColor(Color::BLUE));
    }

    #[test]
    fn selecting_a_label_transfers_its_style_to_new_text() {
        use crate::{commands::PressCommand, document::Typeface};

        let mut state = State {
            mode: Mode::UsingTool(Tool::Selection),
            ..State::default()
        };
        let mut canvas = Canvas::default();
        let at = rvec2(20, 30);
        let key = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Text(Text {
                font: Typeface::Plex,
                size: TextSize(32),
                color: TextColor(Color::RED),
                scale: 2.,
                ..text_at(&state, at, "Label".into())
            }),
        });
        pointer(&mut canvas, &mut state, at + rvec2(5, 5), true);
        pointer(&mut canvas, &mut state, at + rvec2(5, 5), false);
        assert_eq!(state.selected_things, [key]);
        PressCommand::UseTextTool.apply(
            &mut state,
            &mut Brush {
                brush_type: BrushType::Drawing,
                brush_size: 10.,
            },
        );
        pointer(&mut canvas, &mut state, rvec2(200, 200), true);
        let draft = &canvas.text().unwrap().text;
        assert_eq!(draft.font, Typeface::Plex);
        assert_eq!(draft.size, TextSize(32));
        assert_eq!(draft.color, TextColor(Color::RED));
        assert_eq!(draft.scale, 1.);
    }

    #[test]
    fn pasted_object_is_draggable_then_blank_click_deselects_and_direct_drag_reselects() {
        let mut canvas = Canvas::default();
        let mut state = State::default();
        canvas.paste(&mut state, rvec2(100, 100), Paste::Text("Label".into()));
        assert_eq!(state.selected_things.len(), 1);
        for (from, to) in [
            (rvec2(112, 110), rvec2(122, 130)),
            (rvec2(112, 130), rvec2(100, 100)),
        ] {
            pointer(&mut canvas, &mut state, from, true);
            pointer(&mut canvas, &mut state, to, false);
            assert_eq!(state.selected_things.len(), 1);
            pointer(&mut canvas, &mut state, rvec2(500, 500), true);
            pointer(&mut canvas, &mut state, rvec2(500, 500), false);
            assert!(state.selected_things.is_empty());
        }
        assert_eq!(only_text(&state).position, Some(rvec2(98, 90)));
        assert_eq!(state.drawing.history_depths(), (3, 0));
    }

    #[test]
    fn indexed_selection_keeps_path_tolerance_and_ignores_stale_bounds() {
        let mut canvas = Canvas::default();
        let mut state = State::default();
        state.camera.zoom = 1.;
        state.select(Vec::new());
        let mut stroke = Stroke::new(Color::BLACK, 4.);
        stroke.points.extend([Point { x: 0., y: 0. }, Point { x: 60., y: 0. }]);
        let key = state.drawing.add_thing_with_undo(Thing { kind: Renderable::Stroke(stroke) });
        let mut index = crate::spatial::SpatialIndex::default();
        index.update(key, state.drawing.thing(key), &measure_text);
        state.drawing.take_changed();
        let mut input = |state: &mut State, position, down| {
            canvas.update_pointer(
                state,
                &Brush { brush_type: BrushType::Drawing, brush_size: 1. },
                CanvasPointer {
                    position, down, tool_color_open_or_closed: false,
                    cycle_text: false, interrupt_card_clicks: false,
                },
                Duration::ZERO,
                Some(&index),
                measure_text,
            );
        };
        input(&mut state, rvec2(-20, -20), true);
        input(&mut state, rvec2(80, 20), false);
        assert_eq!(state.selected_things, [key]);
        state.select(Vec::new());
        input(&mut state, rvec2(10, 5), true);
        assert_eq!(state.selected_things, [key]);
        input(&mut state, rvec2(110, 5), false);
        state.select(Vec::new());
        input(&mut state, rvec2(120, 0), true);
        assert_eq!(state.selected_things, [key]);
    }

    #[test]
    fn selection_hits_frontmost_ink_not_the_empty_interior_of_a_shape() {
        let mut canvas = Canvas::default();
        let mut state = State::default();
        let mut outline = Stroke::new(Color::BLACK, 4.);
        shape(&mut outline, BrushType::Box, rvec2(0, 0), rvec2(60, 60), 1.);
        let stroke = state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(outline),
        });
        canvas.paste(&mut state, rvec2(0, 0), Paste::Text("front".into()));
        let label = state.selected_things[0];
        canvas.paste(
            &mut state,
            rvec2(0, 0),
            Paste::Image {
                width: 100,
                height: 100,
                png_data: Default::default(),
            },
        );
        let image = state.selected_things[0];
        let at = rvec2(25, 0);
        assert_eq!(thing_at(&state, at, &measure_text).unwrap().0, image);
        state.drawing.restack_with_undo(&[image], crate::drawing::LayerPlacement::Back);
        state.drawing.restack_with_undo(&[stroke], crate::drawing::LayerPlacement::Front);
        for (at, key) in [
            (rvec2(25, 0), stroke),
            (rvec2(25, 25), label),
            (rvec2(90, 20), image),
        ] {
            pointer(&mut canvas, &mut state, at, true);
            pointer(&mut canvas, &mut state, at, false);
            assert_eq!(state.selected_things, [key]);
        }
    }

    #[test]
    fn grouping_replaces_member_outlines_without_changing_their_geometry() {
        let mut state = State::default();
        let keys: Vec<_> = [20, 80, 140, 200, 260]
            .into_iter()
            .map(|x| {
                let text = text_at(&state, rvec2(x, 20), "Label".into());
                state.drawing.add_thing_with_undo(Thing {
                    kind: Renderable::Text(text),
                })
            })
            .collect();
        state.select(keys.clone());
        let outlines = |state: &State| {
            selection_bounds(state, &measure_text)
                .into_iter()
                .map(|bounds| bounds.rect())
                .collect::<Vec<_>>()
        };
        let original = outlines(&state);
        assert_eq!(original.len(), 5);
        state.drawing.group_with_undo(&keys[..2]);
        state.drawing.group_with_undo(&keys[2..4]);
        let mut first_group = original[0];
        first_group.width += original[1].x - original[0].x;
        let mut second_group = original[2];
        second_group.width += original[3].x - original[2].x;
        let grouped = outlines(&state);
        assert_eq!(grouped.len(), 3);
        assert!(grouped.contains(&first_group));
        assert!(grouped.contains(&second_group));
        assert!(grouped.contains(&original[4]));

        state.drawing.ungroup_with_undo(&keys);
        assert_eq!(outlines(&state), original);
    }

    #[test]
    fn duplicating_a_group_keeps_its_copies_grouped_separately() {
        let mut canvas = Canvas::default();
        let mut state = State::default();
        let keys = state.drawing.add_objects_with_undo(
            [rvec2(10, 10), rvec2(10, 90)]
                .into_iter()
                .map(|start| {
                    let mut stroke = Stroke::new(Color::BLACK, 4.);
                    shape(
                        &mut stroke,
                        BrushType::Line,
                        start,
                        start + rvec2(50, 0),
                        1.,
                    );
                    Thing {
                        kind: Renderable::Stroke(stroke),
                    }
                })
                .collect(),
            Vec::new(),
        );
        state.drawing.group_with_undo(&keys);
        state.select(vec![keys[0]]);
        ObjectCopy::from_selection(&state)
            .unwrap()
            .duplicate(&mut state);
        let copies = state.selected_things.clone();
        assert_eq!(copies.len(), 2);
        assert!(copies.iter().all(|key| !keys.contains(key)));
        state.select(Vec::new());
        pointer(&mut canvas, &mut state, rvec2(50, 34), true);
        pointer(&mut canvas, &mut state, rvec2(50, 34), false);
        assert_eq!(state.selected_things, copies);
        state.drawing.undo();
        assert_eq!(state.drawing.things().count(), 2);
        state.drawing.redo();
        state.select(vec![copies[1]]);
        assert_eq!(state.selected_things, copies);
    }

    #[test]
    fn selection_moves_with_a_preview_and_one_undoable_edit() {
        let (mut canvas, mut state) = select_text();
        pointer(&mut canvas, &mut state, rvec2(30, 40), true);
        pointer(&mut canvas, &mut state, rvec2(40, 60), true);
        assert_eq!(canvas.move_offset(), Some(rvec2(10, 20)));
        assert_eq!(only_text(&state).position, Some(rvec2(20, 30)));

        pointer(&mut canvas, &mut state, rvec2(40, 60), false);
        assert_eq!(only_text(&state).position, Some(rvec2(30, 50)));
        assert!(canvas.move_offset().is_none());
        assert_eq!(state.selected_things.len(), 1);
        state.drawing.undo();
        assert_eq!(only_text(&state).position, Some(rvec2(20, 30)));
    }

    #[test]
    fn resize_uses_original_geometry_and_commits_on_release() {
        let (mut canvas, mut state) = select_text();
        let (anchor, handle) = selection_handle(&state, &measure_text).unwrap();
        assert_eq!(handle.width, 7.0);
        let center = rvec2(handle.x + handle.width / 2., handle.y + handle.height / 2.);
        let diagonal = center - anchor;
        pointer(&mut canvas, &mut state, center, true);
        pointer(&mut canvas, &mut state, anchor + diagonal * 2., true);
        assert_eq!(only_text(&state).size, TextSize(40));
        assert_eq!(state.drawing.history_counts().0, 1);

        pointer(&mut canvas, &mut state, anchor + diagonal * 3., false);
        assert_eq!(only_text(&state).size, TextSize(60));
        state.drawing.undo();
        assert_eq!(only_text(&state).size, TextSize(20));
        state.drawing.redo();
        assert_eq!(only_text(&state).size, TextSize(60));
    }

    fn select_text() -> (Canvas, State) {
        let mut canvas = Canvas::default();
        let mut state = State {
            mode: Mode::UsingTool(Tool::Selection),
            text_size: TextSize(20),
            ..State::default()
        };
        canvas.paste(&mut state, rvec2(20, 30), Paste::Text("text".into()));
        state.camera.zoom = 2.0;
        pointer(&mut canvas, &mut state, rvec2(50, 60), true);
        pointer(&mut canvas, &mut state, rvec2(10, 20), true);
        pointer(&mut canvas, &mut state, rvec2(10, 20), false);
        assert_eq!(state.mode, Mode::UsingTool(Tool::Move));
        (canvas, state)
    }

    fn only_text(state: &State) -> &Text {
        assert_eq!(state.drawing.things().count(), 1);
        let Renderable::Text(text) = &state.drawing.things().next().unwrap().1.kind else {
            panic!("expected text");
        };
        text
    }
}
