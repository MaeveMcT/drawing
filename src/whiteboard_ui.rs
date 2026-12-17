use std::{fs::File, path::PathBuf};

use raylib::{
    color::Color,
    drawing::{RaylibDraw, RaylibDrawHandle, RaylibMode2DExt},
    math::{Rectangle, Vector2},
    text::RaylibFont,
};
use serde::{Deserialize, Serialize};

use crate::geometry::{rrect, rvec2, Camera2D};
use crate::{
    canvas::TextInput,
    commands::{HoldCommand, PressCommand},
    document::{Location, Typeface},
    gui::{BORDER, FOCUS as BLUE, SECONDARY as MUTED, SURFACE, TEXT as INK, surface},
    history::{History, HistoryId},
    icons::Icon,
    input::{Shortcuts, COUNT},
    menus::{self, MenuSection},
    state::{Brush, BrushType, Mode, State, Tool},
};
const LAYER: Color = Color::new(244, 244, 244, 255);
const HOVER: Color = Color::new(232, 232, 232, 255);
const DISABLED: Color = Color::new(111, 111, 111, 255);
const SELECTED: Color = Color::new(237, 245, 255, 255);
const RED: Color = Color::new(218, 30, 40, 255);
const PADDING: f32 = 16.0;
const HIT: f32 = 40.0;
const HEADER: f32 = 40.0;
const ROW: f32 = 36.0;
const HELP_FOOTER: f32 = 24.0;
const HELP_TRACK: f32 = 16.0;
const BADGE_WIDTH: f32 = 56.0;
const BADGE_GAP: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveBoardIndicator {
    Hidden,
    Off,
    On,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum UiAction {
    Command(PressCommand),
    ToggleDock,
    ToggleLocations,
    ToggleClean,
    JumpLocation(usize),
    ToggleLocationFavourite(usize),
    OpenToolColor,
    TextFormat(crate::markdown::Format),
    EditSelectedText,
    EditSelectionColor,
    FitSelection,
    AdjustToolSize(f32),
    SetFont(Typeface),
    Zoom(f32),
    ResetZoom,
}

use PressCommand::{
    ChangeBrushType, RecordLocation, Redo, ToggleKeymapWindow, Undo, UseColorPicker,
    UseSelectionPicker, UseTextTool,
};
use UiAction::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Action(UiAction),
    More,
    MenuTab(MenuSection),
    MenuCommand(PressCommand),
    ObjectMenu(UiAction),
    Details,
    FontMenu,
    FontChoice(Typeface),
    CloseLocations,
    LocationSearch,
    ClearLocationSearch,
    CloseHistory,
    HistoryFork(Option<HistoryId>),
    HistoryBrowse(Option<HistoryId>),
    CloseHelp,
    Bind(usize),
    ResetKeys,
}

impl Target {
    fn shortcut(self, keys: &Shortcuts) -> String {
        let press_label = |cmd| keys.press_label(cmd);
        match self {
            Self::Action(Command(command)) | Self::MenuCommand(command)
            | Self::ObjectMenu(Command(command)) => press_label(command),
            Self::Action(ToggleDock) => press_label(PressCommand::ToggleDock),
            Self::Action(ToggleLocations) | Self::CloseLocations => {
                press_label(PressCommand::ToggleLocations)
            }
            Self::Action(ToggleClean) => press_label(PressCommand::ToggleClean),
            Self::CloseHelp => press_label(ToggleKeymapWindow),
            Self::CloseHistory => press_label(PressCommand::ToggleHistory),
            Self::Details => {
                keys.hold_labels(|cmd| matches!(cmd, HoldCommand::ChangeToolSize(_)))
            }
            Self::Action(Zoom(delta)) => keys.hold_labels(
                |cmd| matches!(cmd, HoldCommand::CameraZoom(step) if step.signum() as f32 == delta.signum()),
            ),
            _ => String::new(),
        }
    }
}

impl From<UiAction> for Target {
    fn from(action: UiAction) -> Self {
        Self::Action(action)
    }
}

#[derive(Clone, Copy)]
enum Face {
    Icon(Icon),
    Scale,
    Ellipsis,
    FontDropdown,
    Swatch,
    Size,
    Format(&'static str),
    Step(bool),
    Zoom,
    LiveBoard,
    Label,
    Location(usize),
    LocationSearch,
    History(HistoryId),
    Fork(usize),
    Binding(usize),
}

#[derive(Clone, Copy)]
struct Control {
    surface: SurfaceId,
    bounds: Rectangle,
    target: Target,
    label: &'static str,
    face: Face,
    active: bool,
    enabled: bool,
}

#[derive(Clone, Copy)]
struct LocationsPanel {
    bounds: Rectangle,
    rows: usize,
    first: usize,
    count: usize,
}

fn location_label(index: usize) -> String {
    format!("Location {:02}", index + 1)
}

fn matching_locations(locations: &[Location], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    let matches = |(index, location): &(usize, &Location)| {
        query.is_empty()
            || if location.name.is_empty() {
                location_label(*index).to_lowercase().contains(&query)
                    || format!("location {}", index + 1).contains(&query)
            } else {
                location.name.to_lowercase().contains(&query)
            }
    };
    let (favourites, others): (Vec<_>, Vec<_>) = locations.iter().enumerate()
        .filter(matches).partition(|(_, location)| location.favourite);
    favourites.into_iter().chain(others).map(|(index, _)| index).collect()
}

#[derive(Default)]
struct LocationSearch {
    query: String,
    cursor: usize,
    select_all: bool,
}

impl LocationSearch {
    fn edit(&mut self, input: TextInput) {
        use TextInput::*;
        let prev = self.query[..self.cursor].char_indices().next_back().map_or(0, |(i, _)| i);
        let next = self.cursor + self.query[self.cursor..].chars().next().map_or(0, char::len_utf8);
        match input {
            SelectAll => self.select_all = true,
            Left | Home => {
                self.cursor = if self.select_all || matches!(input, Home) { 0 } else { prev };
                self.select_all = false;
            }
            Right | End => {
                self.cursor = if self.select_all || matches!(input, End) { self.query.len() } else { next };
                self.select_all = false;
            }
            Backspace | Delete => {
                if self.select_all {
                    *self = Self::default();
                } else if matches!(input, Backspace) {
                    self.query.drain(prev..self.cursor);
                    self.cursor = prev;
                } else {
                    self.query.drain(self.cursor..next);
                }
            }
            Insert(ch) if !ch.is_control() => {
                if self.select_all {
                    *self = Self::default();
                }
                if self.query.chars().count() < 80 {
                    self.query.insert(self.cursor, ch);
                    self.cursor += ch.len_utf8();
                }
            }
            _ => {}
        }
    }
}

impl LocationsPanel {
    fn max_scroll(self) -> usize {
        self.count.saturating_sub(self.rows)
    }
}

#[derive(Clone, Copy)]
struct ScrollPanel {
    bounds: Rectangle,
    rows: usize,
    first: usize,
    count: usize,
}

impl ScrollPanel {
    fn max_scroll(self) -> f32 {
        self.count.saturating_sub(self.rows) as f32
    }

    fn track(self) -> Rectangle {
        let b = self.bounds;
        rrect(
            b.x + b.width - HELP_TRACK - 4.,
            b.y + HEADER + 4.,
            HELP_TRACK,
            ROW * self.rows as f32 - 8.,
        )
    }

    fn thumb(self) -> Rectangle {
        let track = self.track();
        let height = (track.height * self.rows as f32 / self.count as f32).max(18.);
        let top = track.y + (track.height - height) * self.first as f32 / self.max_scroll();
        rrect(track.x, top, track.width, height)
    }

    fn scroll_at(self, pointer_y: f32, grab_offset: f32) -> f32 {
        let track = self.track();
        let travel = track.height - self.thumb().height;
        ((pointer_y - grab_offset - track.y) / travel).clamp(0., 1.) * self.max_scroll()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SurfaceId {
    Dock,
    Details,
    Fonts,
    TextFormatting,
    ObjectMenu,
    Menu,
    View,
    Zoom,
    Recording,
    LiveBoard,
    Locations,
    Help,
    History,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Surface {
    id: SurfaceId,
    bounds: Rectangle,
    grip: Rectangle,
}

pub(crate) struct Layout {
    width: f32,
    height: f32,
    scale: f32,
    surfaces: Vec<Surface>,
    controls: Vec<Control>,
    dividers: Vec<Rectangle>,
    locations: Option<LocationsPanel>,
    details: Option<Rectangle>,
    help: Option<ScrollPanel>,
    history: Option<ScrollPanel>,
    recording: Option<Rectangle>,
    mode: Mode,
}

impl Layout {
    pub(crate) fn add_text_formatting(&mut self, anchor: Vector2, line_height: f32, active: Option<crate::markdown::Format>) {
        let anchor = self.local(anchor);
        if !hit(rrect(0., 0., self.width, self.height), anchor) { return; }
        let width = 6. * HIT;
        let x = anchor.x.clamp(PADDING, (self.width - width - PADDING).max(PADDING));
        let above = anchor.y - ROW - 10.;
        let below = anchor.y + line_height / self.scale + 10.;
        let top = |y: f32| y.clamp(PADDING, (self.height - ROW - PADDING).max(PADDING));
        let candidates = [above, below].map(|y| rrect(x, top(y), width, ROW));
        let Some(bounds) = candidates.into_iter().find(|bounds| !self.surfaces.iter().any(|s| s.bounds.check_collision_recs(*bounds))) else { return; };
        self.add_surface(SurfaceId::TextFormatting, bounds, 0., 0.);
        for (i, (format, glyph, label)) in crate::markdown::Format::TOOLBAR.into_iter().enumerate() {
            self.add(rrect(x + i as f32 * HIT, bounds.y, HIT, ROW), TextFormat(format), label, Face::Format(glyph), active == Some(format));
        }
    }

    pub(crate) fn shows_history(&self) -> bool {
        self.history.is_some()
    }

    pub(crate) fn contains(&self, mouse: Vector2) -> bool {
        self.contains_local(self.local(mouse))
    }

    pub(crate) fn over_size_control(&self, mouse: Vector2) -> bool {
        let at = self.local(mouse);
        self.control_at(at)
            .is_some_and(|control| control.target == Target::Details)
            || self.details.is_some_and(|bounds| hit(bounds, at))
    }

    fn local(&self, mouse: Vector2) -> Vector2 {
        rvec2(mouse.x / self.scale, mouse.y / self.scale)
    }

    fn contains_local(&self, mouse: Vector2) -> bool {
        self.surfaces
            .iter()
            .any(|surface| hit(surface.bounds, mouse))
    }

    fn add_surface(&mut self, id: SurfaceId, bounds: Rectangle, grip_width: f32, grip_height: f32) {
        self.surfaces.push(Surface {
            id,
            bounds,
            grip: rrect(bounds.x, bounds.y, grip_width, grip_height),
        });
    }

    fn surface(&self, id: SurfaceId) -> Option<Surface> {
        self.surfaces
            .iter()
            .find(|surface| surface.id == id)
            .copied()
    }

    fn move_destination(&self, id: SurfaceId, at: Vector2) -> Option<Vector2> {
        let surface = self.surface(id)?;
        let b = surface.bounds;
        let x =
            at.x.round()
                .clamp(PADDING, (self.width - PADDING - b.width).max(PADDING));
        let y =
            at.y.round()
                .clamp(PADDING, (self.height - PADDING - b.height).max(PADDING));
        let target = rrect(x, y, b.width, b.height);
        self.surfaces
            .iter()
            .all(|other| other.id == id || !target.check_collision_recs(other.bounds))
            .then_some(rvec2(x, y))
    }

    fn move_surface(&mut self, id: SurfaceId, at: Vector2) {
        let Some(at) = self.move_destination(id, at) else {
            return;
        };
        let surface = self
            .surfaces
            .iter_mut()
            .find(|surface| surface.id == id)
            .unwrap();
        let delta = at - rvec2(surface.bounds.x, surface.bounds.y);
        let shift = |b: &mut Rectangle| {
            b.x += delta.x;
            b.y += delta.y;
        };
        shift(&mut surface.bounds);
        shift(&mut surface.grip);
        for control in self
            .controls
            .iter_mut()
            .filter(|control| control.surface == id)
        {
            shift(&mut control.bounds);
        }
        match id {
            SurfaceId::Dock => self.dividers.iter_mut().for_each(shift),
            SurfaceId::Locations => shift(&mut self.locations.as_mut().unwrap().bounds),
            SurfaceId::Help => shift(&mut self.help.as_mut().unwrap().bounds),
            SurfaceId::History => shift(&mut self.history.as_mut().unwrap().bounds),
            SurfaceId::Details => shift(self.details.as_mut().unwrap()),
            SurfaceId::Recording => shift(self.recording.as_mut().unwrap()),
            _ => {}
        }
    }

    fn control_at(&self, mouse: Vector2) -> Option<&Control> {
        self.controls.iter().find(|c| c.surface == SurfaceId::ObjectMenu && hit(c.bounds, mouse))
            .or_else(|| self.controls.iter().find(|c| hit(c.bounds, mouse)))
    }

    fn add(
        &mut self,
        bounds: Rectangle,
        target: impl Into<Target>,
        label: &'static str,
        face: Face,
        active: bool,
    ) {
        let target = target.into();
        let enabled = match target {
            Target::Action(OpenToolColor) => matches!(
                self.mode,
                Mode::UsingTool(Tool::Brush | Tool::Text) | Mode::TypingText
            ),
            Target::More | Target::Bind(_) | Target::ResetKeys => self.mode != Mode::TypingText,
            Target::Action(Command(command)) if command != ToggleKeymapWindow => {
                self.mode != Mode::TypingText
            }
            _ => true,
        };
        self.controls.push(Control {
            surface: self.surfaces.last().unwrap().id,
            bounds,
            target,
            label,
            face,
            active,
            enabled,
        });
    }
}

#[derive(Clone, Copy)]
enum Gesture {
    Canvas,
    Overlay(Option<Target>),
    Drag {
        surface: SurfaceId,
        grab_offset: Vector2,
    },
    Scroll {
        surface: SurfaceId,
        grab_offset: f32,
    },
    Picker,
}

pub(crate) struct PointerFrame {
    pub canvas_down: bool,
    pub picker_owned: bool,
    pub action: Option<UiAction>,
}

pub(crate) struct WhiteboardUi {
    dock: bool,
    locations: bool,
    help: bool,
    clean: bool,
    menu: bool,
    menu_section: MenuSection,
    object_menu: Option<(Vector2, Vec<crate::document::ThingKey>)>,
    details: bool,
    font_menu: bool,
    location_scroll: f32,
    location_search: LocationSearch,
    help_scroll: f32,
    history_open: bool,
    history_path: Vec<HistoryId>,
    history_fork: Option<HistoryId>,
    history_browse: Option<HistoryId>,
    history_cache: Option<(u64, Option<HistoryId>)>,
    history_scroll: Option<f32>,
    pub keys: Shortcuts,
    focus: Option<Target>,
    gesture: Option<Gesture>,
    positions: Vec<(SurfaceId, Vector2)>,
    positions_path: Option<PathBuf>,
    positions_dirty: bool,
    scale_step: usize,
}

impl Default for WhiteboardUi {
    fn default() -> Self {
        Self {
            dock: true,
            locations: false,
            help: false,
            clean: false,
            menu: false,
            menu_section: MenuSection::File,
            object_menu: None,
            details: false,
            font_menu: false,
            location_scroll: 0.0,
            location_search: LocationSearch::default(),
            help_scroll: 0.,
            history_open: false,
            history_path: Vec::new(),
            history_fork: None,
            history_browse: None,
            history_cache: None,
            history_scroll: None,
            keys: Shortcuts::default(),
            focus: None,
            gesture: None,
            positions: Vec::new(),
            positions_path: None,
            positions_dirty: false,
            scale_step: 0,
        }
    }
}

impl WhiteboardUi {
    pub(crate) fn load_preferences() -> Self {
        Self {
            keys: Shortcuts::load(),
            ..Self::with_positions_file(crate::preferences::user_file(".draw-app-layout.json"))
        }
    }

    fn with_positions_file(positions_path: Option<PathBuf>) -> Self {
        let positions = positions_path
            .as_ref()
            .and_then(|path| File::open(path).ok())
            .and_then(|file| serde_json::from_reader(std::io::BufReader::new(file)).ok())
            .unwrap_or_default();
        Self {
            positions,
            positions_path,
            ..Self::default()
        }
    }

    pub(crate) fn save_positions(&mut self) {
        // Moving a grip updates the preview every frame, but only write once
        // the gesture ends. Keyboard moves and layout resets commit immediately.
        if matches!(self.gesture, Some(Gesture::Drag { .. }))
            || !std::mem::take(&mut self.positions_dirty)
        {
            return;
        }
        if let Some(path) = &self.positions_path {
            if let Err(error) = crate::persistence::atomic_write(path, |out| {
                Ok(serde_json::to_writer_pretty(out, &self.positions)?)
            }) {
                log::warn!("Could not save toolbar positions to {}: {error}", path.display());
            }
        }
    }

    pub(crate) fn toggle_help(&mut self) {
        self.help = !self.help;
        if self.help && self.history_open {
            self.toggle_history();
        }
        if !self.help {
            self.keys.capture = None;
            if matches!(
                self.gesture,
                Some(Gesture::Scroll {
                    surface: SurfaceId::Help,
                    ..
                })
            ) {
                self.gesture = Some(Gesture::Overlay(None));
            }
            self.clear_focus_if(|target| {
                matches!(
                    target,
                    Target::CloseHelp | Target::Bind(_) | Target::ResetKeys
                )
            });
        }
    }

    pub(crate) fn toggle_locations(&mut self) {
        self.locations = !self.locations;
        if self.locations && self.history_open {
            self.toggle_history();
        }
        if !self.locations {
            self.clear_focus_if(|target| {
                matches!(
                    target,
                    Target::CloseLocations | Target::LocationSearch | Target::ClearLocationSearch
                        | Target::Action(Command(RecordLocation) | JumpLocation(_) | ToggleLocationFavourite(_))
                )
            });
        }
    }

    pub(crate) fn toggle_history(&mut self) {
        self.history_open = !self.history_open;
        if self.history_open {
            self.history_restored();
            if self.locations {
                self.toggle_locations();
            }
            if self.help {
                self.toggle_help();
            }
        } else {
            self.history_path.clear();
            if matches!(
                self.gesture,
                Some(Gesture::Scroll {
                    surface: SurfaceId::History,
                    ..
                })
            ) {
                self.gesture = Some(Gesture::Overlay(None));
            }
            self.clear_focus_if(|target| {
                matches!(
                    target,
                    Target::CloseHistory
                        | Target::HistoryFork(_)
                        | Target::HistoryBrowse(_)
                        | Target::Action(Command(PressCommand::RestoreHistory(_)))
                )
            });
        }
    }

    pub(crate) fn sync_history(&mut self, drawing: &crate::drawing::Drawing) {
        let key = (drawing.revision(), self.history_browse);
        if self.history_open && !self.clean && self.history_cache != Some(key) {
            let history = &drawing.history;
            let tip = self
                .history_browse
                .map_or(history.tip(), |id| history.branch_tip(id));
            history.update_path(&mut self.history_path, tip);
            self.history_cache = Some(key);
        }
    }

    pub(crate) fn history_restored(&mut self) {
        self.history_fork = None;
        self.history_browse = None;
        self.history_cache = None;
        self.history_scroll = None;
    }

    pub(crate) fn toggle_clean(&mut self) {
        self.clean = !self.clean;
        self.close_object_menu();
        self.focus = None;
        self.menu = false;
        self.details = false;
        self.font_menu = false;
        if matches!(
            self.gesture,
            Some(Gesture::Overlay(_) | Gesture::Drag { .. } | Gesture::Scroll { .. })
        ) {
            self.gesture = Some(Gesture::Overlay(None));
        }
    }

    pub(crate) fn toggle_dock(&mut self) {
        self.dock = !self.dock;
        self.menu = false;
        self.details = false;
        self.font_menu = false;
        if !self.dock {
            self.clear_focus_if(|target| {
                !matches!(
                    target,
                    Target::CloseLocations | Target::LocationSearch | Target::ClearLocationSearch
                        | Target::CloseHelp
                        | Target::Action(
                            ToggleDock
                                | ToggleLocations
                                | ToggleClean
                                | JumpLocation(_)
                                | ToggleLocationFavourite(_)
                                | Command(RecordLocation | ToggleKeymapWindow)
                        )
                )
            });
        }
    }

    pub(crate) fn drawing_changed(&mut self) {
        self.location_scroll = 0.0;
        self.location_search = LocationSearch::default();
        self.close_object_menu();
        self.history_path.clear();
        self.history_restored();
        self.menu = false;
        self.details = false;
        self.font_menu = false;
        self.clear_focus_if(|_| true);
    }

    fn move_surface(&mut self, layout: &Layout, id: SurfaceId, at: Vector2) {
        if let Some(at) = layout.move_destination(id, at) {
            if layout.surface(id).is_some_and(|surface| {
                at == rvec2(surface.bounds.x, surface.bounds.y)
            }) {
                return;
            }
            if let Some((_, position)) = self
                .positions
                .iter_mut()
                .find(|(surface, _)| *surface == id)
            {
                if *position == at {
                    return;
                }
                *position = at;
            } else {
                self.positions.push((id, at));
            }
            self.positions_dirty = true;
        }
    }

    pub(crate) fn move_focused(&mut self, layout: &Layout, delta: Vector2) {
        if let Some(control) = layout
            .controls
            .iter()
            .find(|c| c.enabled && self.focus == Some(c.target))
        {
            if let Some(surface) = layout.surface(control.surface) {
                self.move_surface(
                    layout,
                    surface.id,
                    rvec2(surface.bounds.x, surface.bounds.y) + delta,
                );
            }
        }
    }

    pub(crate) fn reset_positions(&mut self) {
        self.positions_dirty |= !self.positions.is_empty();
        self.positions.clear();
        if matches!(
            self.gesture,
            Some(Gesture::Drag { .. } | Gesture::Scroll { .. })
        ) {
            self.gesture = Some(Gesture::Overlay(None));
        }
    }

    pub(crate) fn cycle_scale(&mut self) {
        self.scale_step = (self.scale_step + 1) % 3;
        if matches!(
            self.gesture,
            Some(Gesture::Drag { .. } | Gesture::Scroll { .. } | Gesture::Overlay(Some(_)))
        ) {
            self.gesture = Some(Gesture::Overlay(None));
        }
    }

    fn preferred_scale(&self) -> f32 {
        [1.0, 1.25, 1.5][self.scale_step]
    }

    pub(crate) fn scale(&self, width: i32, height: i32) -> f32 {
        // Maintain the existing minimum logical layout at small window sizes.
        // Larger chrome automatically returns as soon as there is room again.
        self.preferred_scale()
            .min(width as f32 / 480.0)
            .min(height as f32 / 360.0)
            .max(1.0)
    }

    pub(crate) fn popup_open(&self) -> bool {
        self.menu || self.font_menu || self.object_menu.is_some()
    }

    pub(crate) fn open_object_menu(&mut self, at: Vector2, state: &State) -> bool {
        if self.clean || state.selected_things.is_empty() || state.mode == Mode::TypingText { return false; }
        self.dismiss_context_menu();
        self.object_menu = Some((at, state.selected_things.clone()));
        true
    }

    pub(crate) fn sync_object_menu(&mut self, state: &State) {
        if self.object_menu.as_ref().is_some_and(|(_, keys)| *keys != state.selected_things || state.mode == Mode::TypingText) {
            self.close_object_menu();
        }
    }

    fn close_object_menu(&mut self) -> bool {
        if self.object_menu.take().is_some() {
            self.clear_focus_if(|target| matches!(target, Target::ObjectMenu(_)));
            true
        } else { false }
    }

    fn add_object_menu(&self, layout: &mut Layout, state: &State) {
        let Some((at, keys)) = &self.object_menu else { return; };
        if keys != &state.selected_things { return; }
        let mut entries = Vec::new();
        if let [key] = keys.as_slice() && state.drawing.thing(*key).is_some_and(|thing| matches!(thing.kind, crate::document::Renderable::Text(_))) {
            entries.push((EditSelectedText, "Edit text"));
        }
        if keys.iter().any(|&key| state.drawing.thing(key).is_some_and(|thing| thing.editable_color().is_some())) {
            entries.push((EditSelectionColor, "Change colour…"));
        }
        entries.extend([
            (Command(PressCommand::CutSelection), "Cut"),
            (Command(PressCommand::CopySelection), "Copy"),
            (FitSelection, "Fit selection"),
            (Command(PressCommand::BringToFront), "Bring to front"),
            (Command(PressCommand::BringForward), "Bring forward"),
            (Command(PressCommand::SendBackward), "Send backward"),
            (Command(PressCommand::SendToBack), "Send to back"),
        ]);
        let at = layout.local(*at);
        let row = 32.;
        let width = 184.;
        let height = row * entries.len() as f32;
        let x = at.x.clamp(PADDING, (layout.width - PADDING - width).max(PADDING));
        let y = at.y.clamp(PADDING, (layout.height - PADDING - height).max(PADDING));
        layout.add_surface(SurfaceId::ObjectMenu, rrect(x, y, width, height), 0., 0.);
        for (i, (action, label)) in entries.into_iter().enumerate() {
            layout.add(rrect(x, y + i as f32 * row, width, row), Target::ObjectMenu(action), label, Face::Label, false);
        }
    }

    pub(crate) fn dismiss_font_menu(&mut self) {
        self.font_menu = false;
        self.clear_focus_if(|target| matches!(target, Target::FontChoice(_)));
    }

    pub(crate) fn dismiss_context_menu(&mut self) -> bool {
        if self.close_object_menu() { return true; }
        let surface = if self.font_menu {
            self.dismiss_font_menu();
            SurfaceId::Fonts
        } else if std::mem::take(&mut self.menu) {
            self.clear_focus_if(|target| {
                matches!(target, Target::MenuTab(_) | Target::MenuCommand(_))
            });
            SurfaceId::Menu
        } else if std::mem::take(&mut self.details) {
            self.clear_focus_if(|target| {
                matches!(target, Target::Action(AdjustToolSize(_) | Command(PressCommand::CycleShape)))
            });
            SurfaceId::Details
        } else {
            return false;
        };
        if matches!(self.gesture, Some(Gesture::Drag { surface: id, .. }) if id == surface) {
            self.gesture = Some(Gesture::Overlay(None));
        }
        true
    }

    pub(crate) fn is_clean(&self) -> bool {
        self.clean
    }

    pub(crate) fn has_focus(&self) -> bool {
        self.focus.is_some()
    }

    pub(crate) fn searching_locations(&self) -> bool {
        self.focus == Some(Target::LocationSearch)
    }

    pub(crate) fn edit_location_search(&mut self, input: TextInput) {
        let before = self.location_search.query.clone();
        self.location_search.edit(input);
        if before != self.location_search.query {
            self.location_scroll = 0.;
        }
    }

    fn clear_focus_if(&mut self, hidden: impl Fn(Target) -> bool) {
        if self.focus.is_some_and(&hidden) {
            self.focus = None;
        }
        if matches!(self.gesture, Some(Gesture::Overlay(Some(target))) if hidden(target)) {
            self.gesture = Some(Gesture::Overlay(None));
        }
    }

    pub(crate) fn scroll(&mut self, layout: &Layout, mouse: Vector2, delta: f32) -> bool {
        let mouse = layout.local(mouse);
        if !layout.contains_local(mouse) {
            return false;
        }
        if let Some(panel) = layout.help.filter(|panel| hit(panel.bounds, mouse)) {
            let max = panel.max_scroll();
            self.help_scroll = (self.help_scroll.min(max) - delta).clamp(0., max);
        }
        if let Some(panel) = layout.history.filter(|p| hit(p.bounds, mouse)) {
            self.history_scroll = Some((panel.first as f32 - delta).clamp(0., panel.max_scroll()));
        }
        if let Some(panel) = layout.locations.filter(|p| hit(p.bounds, mouse)) {
            let max = panel.max_scroll() as f32;
            self.location_scroll = (self.location_scroll.min(max) - delta).clamp(0.0, max);
            if self.location_scroll as usize != panel.first {
                self.clear_focus_if(|target| matches!(target, Target::Action(JumpLocation(_) | ToggleLocationFavourite(_))));
            }
        }
        true
    }

    pub(crate) fn layout(
        &self,
        width: i32,
        height: i32,
        state: &State,
        brush: &Brush,
        live_board: LiveBoardIndicator,
    ) -> Layout {
        let scale = self.scale(width, height);
        let (width, height) = (width as f32 / scale, height as f32 / scale);
        let mut layout = Layout {
            width,
            height,
            scale,
            surfaces: Vec::new(),
            controls: Vec::new(),
            dividers: Vec::new(),
            locations: None,
            details: None,
            help: None,
            history: None,
            recording: None,
            mode: state.mode,
        };
        if self.clean {
            return layout;
        }
        let show_live_board = live_board != LiveBoardIndicator::Hidden;
        let wide_rail_end = 480. + 176. + if self.dock { 152. } else { 0. };
        let badge_count = u8::from(show_live_board) + u8::from(state.is_recording_inputs);
        let badge_width = BADGE_WIDTH * f32::from(badge_count)
            + if badge_count == 2 { BADGE_GAP } else { 0. };
        let narrow = width < 880.0 || wide_rail_end + badge_width + PADDING > width;
        let compact = width < 768.0;
        let locations_width = if compact { 152. } else { 240. };
        let help_width = if compact { 170. } else { 240. };
        let rail_x = if narrow { PADDING } else { 480.0 };
        let rail_y = if narrow { 72.0 } else { PADDING };
        let panel_y = rail_y + if narrow { 56.0 } else { 60.0 };
        let area = |x: f32, y: f32| rrect(x, y, HIT, HIT);
        let text_tool = state.using_text_tool_or_typing();
        let has_details = state.mode == Mode::UsingTool(Tool::Brush) || text_tool;
        let dock = rrect(
            PADDING,
            PADDING,
            if has_details { 448.0 } else { 376.0 },
            56.0,
        );

        if self.dock {
            layout.add_surface(SurfaceId::Dock, dock, dock.width, 12.0);
            let tool = match state.mode {
                Mode::UsingTool(tool) => Some(tool),
                Mode::TypingText => Some(Tool::Text),
                _ => None,
            };
            let tools = [
                (
                    ChangeBrushType(BrushType::Drawing),
                    "Draw",
                    Icon::Pencil,
                    tool == Some(Tool::Brush) && brush.brush_type == BrushType::Drawing,
                ),
                (
                    ChangeBrushType(BrushType::Deleting),
                    "Erase",
                    Icon::Eraser,
                    tool == Some(Tool::Brush) && brush.brush_type == BrushType::Deleting,
                ),
                (UseTextTool, "Text", Icon::Text, tool == Some(Tool::Text)),
                (
                    UseSelectionPicker,
                    "Select",
                    Icon::Cursor,
                    matches!(tool, Some(Tool::Selection | Tool::Move)),
                ),
                (
                    UseColorPicker,
                    "Eyedropper",
                    Icon::Eyedropper,
                    tool == Some(Tool::ColorPicker),
                ),
            ];
            for (i, (command, name, icon, active)) in tools.into_iter().enumerate() {
                layout.add(
                    area(20.0 + i as f32 * HIT, 28.0),
                    Command(command),
                    name,
                    Face::Icon(icon),
                    active,
                );
            }
            layout.add(
                area(220.0, 28.0),
                OpenToolColor,
                "Tool color",
                Face::Swatch,
                false,
            );
            layout.dividers.push(rrect(263.0, 36.0, 1.0, 24.0));
            if text_tool {
                layout.add(
                    rrect(268., 28., 80., HIT),
                    Target::FontMenu,
                    "Text font",
                    Face::FontDropdown,
                    self.font_menu,
                );
            } else {
                for (i, (command, name, icon)) in
                    [(Undo, "Undo", Icon::Undo), (Redo, "Redo", Icon::Redo)]
                        .into_iter()
                        .enumerate()
                {
                    layout.add(
                        area(268. + i as f32 * HIT, 28.),
                        Command(command),
                        name,
                        Face::Icon(icon),
                        false,
                    );
                }
            }
            layout.add(
                area(348.0, 28.0),
                Target::More,
                "File, Edit, and View menus",
                Face::Ellipsis,
                self.menu,
            );
            if has_details {
                layout.dividers.push(rrect(391.0, 36.0, 1.0, 24.0));
                layout.add(
                    rrect(396.0, 28.0, 64.0, HIT),
                    Target::Details,
                    if state.using_text_tool_or_typing() {
                        "Text size"
                    } else {
                        "Shapes and brush size"
                    },
                    Face::Size,
                    self.details,
                );
            }
        }

        if self.dock && self.details && has_details {
            let b = rrect(PADDING, panel_y, 112.0, if text_tool { 124. } else { 168. });
            layout.add_surface(SurfaceId::Details, b, b.width, HEADER);
            layout.details = Some(b);
            if !text_tool {
                layout.add(
                    rrect(b.x + 4., b.y + 124., 104., HIT),
                    Command(PressCommand::CycleShape),
                    match brush.brush_type.next() {
                        BrushType::Line => "Next: Line",
                        BrushType::Arrow => "Next: Arrow",
                        BrushType::Box => "Next: Box",
                        BrushType::Oval => "Next: Oval",
                        _ => "Freehand",
                    },
                    Face::Label,
                    false,
                );
            }
            layout.add(
                area(b.x + 12.0, b.y + 80.0),
                AdjustToolSize(-1.0),
                "Decrease tool size",
                Face::Step(false),
                false,
            );
            layout.add(
                area(b.x + 60.0, b.y + 80.0),
                AdjustToolSize(1.0),
                "Increase tool size",
                Face::Step(true),
                false,
            );
        }

        if self.dock && self.font_menu && text_tool {
            let right = width
                - PADDING
                - if self.locations {
                    locations_width + 12.
                } else {
                    0.
                }
                - if self.help { help_width } else { 0. };
            let x = (right - 112.).clamp(PADDING, 268.);
            let bounds = rrect(x, panel_y, 112., 16. + ROW * Typeface::ALL.len() as f32);
            layout.add_surface(SurfaceId::Fonts, bounds, bounds.width, 12.);
            for (index, face) in Typeface::ALL.into_iter().enumerate() {
                layout.add(
                    rrect(
                        bounds.x + 4.,
                        bounds.y + 16. + ROW * index as f32,
                        bounds.width - 8.,
                        ROW,
                    ),
                    Target::FontChoice(face),
                    face.label(),
                    Face::Label,
                    face == state.font,
                );
            }
        }

        if self.dock && self.menu && state.mode != Mode::TypingText {
            let items = self.menu_section.items();
            let rows = (1 + items.len()) as f32;
            let menu_row = ROW.min((height - PADDING - panel_y - 16.) / rows).floor();
            let menu_width = if compact && self.help && self.locations {
                112.
            } else {
                224.
            };
            let menu = rrect(PADDING, panel_y, menu_width, menu_row * rows + 16.0);
            layout.add_surface(SurfaceId::Menu, menu, menu.width, 12.0);
            let tab_width = (menu.width - 8.) / MenuSection::ALL.len() as f32;
            for (i, section) in MenuSection::ALL.into_iter().enumerate() {
                layout.add(
                    rrect(
                        menu.x + 4. + tab_width * i as f32,
                        menu.y + 16.,
                        tab_width,
                        menu_row,
                    ),
                    Target::MenuTab(section),
                    section.label(),
                    Face::Label,
                    section == self.menu_section,
                );
            }
            for (i, &(command, label)) in items.iter().enumerate() {
                layout.add(
                    rrect(
                        menu.x + 4.,
                        menu.y + 16. + menu_row * (i + 1) as f32,
                        menu.width - 8.,
                        menu_row,
                    ),
                    Target::MenuCommand(command),
                    label,
                    if command == PressCommand::CycleUiScale {
                        Face::Scale
                    } else {
                        Face::Label
                    },
                    false,
                );
                layout.controls.last_mut().unwrap().enabled = menus::enabled(command, state);
            }
        }

        layout.add_surface(
            SurfaceId::View,
            rrect(rail_x, rail_y, 168.0, 56.0),
            168.0,
            12.0,
        );
        for (i, (action, name, icon, active)) in [
            (
                ToggleDock,
                if self.dock {
                    "Hide tools"
                } else {
                    "Show tools"
                },
                Icon::Tools,
                self.dock,
            ),
            (ToggleLocations, "Locations", Icon::Target, self.locations),
            (
                Command(ToggleKeymapWindow),
                "Keyboard shortcuts",
                Icon::Help,
                self.help,
            ),
            (ToggleClean, "Clean mode", Icon::Clean, false),
        ]
        .into_iter()
        .enumerate()
        {
            layout.add(
                area(rail_x + 4.0 + i as f32 * HIT, rail_y + 12.0),
                action,
                name,
                Face::Icon(icon),
                active,
            );
        }

        let mut tail = rail_x + 176.0;
        if self.dock {
            layout.add_surface(
                SurfaceId::Zoom,
                rrect(tail, rail_y, 144.0, 56.0),
                144.0,
                12.0,
            );
            let y = rail_y + 12.0;
            layout.add(
                area(tail + 4.0, y),
                Zoom(-1.0),
                "Zoom out",
                Face::Icon(Icon::ZoomOut),
                false,
            );
            layout.add(
                rrect(tail + 44.0, y, 56.0, HIT),
                ResetZoom,
                "Reset zoom to 100%",
                Face::Zoom,
                false,
            );
            layout.add(
                area(tail + 100.0, y),
                Zoom(1.0),
                "Zoom in",
                Face::Icon(Icon::ZoomIn),
                false,
            );
            tail += 152.0;
        }
        if show_live_board {
            let bounds = rrect(tail, rail_y, BADGE_WIDTH, 48.0);
            let active = live_board == LiveBoardIndicator::On;
            layout.add_surface(SurfaceId::LiveBoard, bounds, bounds.width, 12.0);
            layout.add(
                rrect(tail, rail_y + 12., bounds.width, bounds.height - 12.),
                Command(PressCommand::LiveBoard),
                if active {
                    "Live Board is on · Connection options"
                } else {
                    "Enable Live Board"
                },
                Face::LiveBoard,
                active,
            );
            layout.controls.last_mut().unwrap().enabled &= !state.is_playing_inputs;
            tail += BADGE_WIDTH + BADGE_GAP;
        }
        if state.is_recording_inputs {
            let bounds = rrect(tail, rail_y, BADGE_WIDTH, 48.0);
            layout.recording = Some(bounds);
            layout.add_surface(SurfaceId::Recording, bounds, bounds.width, 12.0);
        }

        let mut right = width - PADDING;
        if self.locations {
            let panel_width = locations_width;
            let matches = matching_locations(&state.drawing.locations, &self.location_search.query);
            let count = matches.len();
            let rows = count.max(1)
                .min(((height - PADDING - panel_y - HEADER - ROW) / ROW).max(0.0) as usize)
                .min(8);
            let bounds = rrect(
                right - panel_width,
                panel_y,
                panel_width,
                HEADER + (rows + 1) as f32 * ROW,
            );
            let first = (self.location_scroll as usize).min(count.saturating_sub(rows));
            let panel = LocationsPanel {
                bounds,
                rows,
                first,
                count,
            };
            layout.add_surface(SurfaceId::Locations, bounds, panel_width - 80.0, HEADER);
            layout.locations = Some(panel);
            let end = bounds.x + bounds.width;
            layout.add(
                area(end - 80.0, bounds.y),
                Command(RecordLocation),
                "Save current location",
                Face::Icon(Icon::AddLocation),
                false,
            );
            layout.add(
                area(end - 40.0, bounds.y),
                Target::CloseLocations,
                "Close Locations",
                Face::Icon(Icon::Close),
                false,
            );
            let search_y = bounds.y + HEADER;
            let clear_width = if self.location_search.query.is_empty() { 0. } else { ROW };
            layout.add(
                rrect(bounds.x + 4., search_y, bounds.width - 12. - clear_width, ROW),
                Target::LocationSearch,
                "",
                Face::LocationSearch,
                false,
            );
            if clear_width > 0. {
                layout.add(
                    rrect(end - 8. - clear_width, search_y, clear_width, ROW),
                    Target::ClearLocationSearch,
                    "Clear search",
                    Face::Icon(Icon::Close),
                    false,
                );
            }
            for (row, &index) in matches.iter().skip(first).take(rows).enumerate() {
                let y = search_y + (row + 1) as f32 * ROW;
                let favourite = state.drawing.locations[index].favourite;
                layout.add(
                    rrect(bounds.x + 4., y, bounds.width - 12. - ROW, ROW),
                    JumpLocation(index),
                    "",
                    Face::Location(index),
                    false,
                );
                layout.add(
                    rrect(end - 8. - ROW, y, ROW, ROW),
                    ToggleLocationFavourite(index),
                    if favourite { "Unfavourite location" } else { "Favourite location" },
                    Face::Icon(if favourite { Icon::StarFilled } else { Icon::Star }),
                    favourite,
                );
            }
            right = bounds.x - 12.0;
        }
        if self.help {
            let panel_width = help_width;
            let rows =
                (((height - panel_y - PADDING - HEADER - HELP_FOOTER) / ROW) as usize).clamp(1, 12);
            let first = (self.help_scroll as usize).min(COUNT + 1 - rows);
            let bounds = rrect(
                right - panel_width,
                panel_y,
                panel_width,
                HEADER + rows as f32 * ROW + HELP_FOOTER,
            );
            layout.add_surface(SurfaceId::Help, bounds, panel_width - HIT, HEADER);
            layout.help = Some(ScrollPanel {
                bounds,
                rows,
                first,
                count: COUNT + 1,
            });
            for n in 0..rows {
                let i = first + n;
                let b = rrect(
                    bounds.x + 4.,
                    bounds.y + HEADER + n as f32 * ROW,
                    panel_width - HELP_TRACK - 12.,
                    ROW,
                );
                if i == COUNT {
                    layout.add(
                        b,
                        Target::ResetKeys,
                        "Reset all shortcuts",
                        Face::Label,
                        false,
                    );
                } else {
                    layout.add(
                        b,
                        Target::Bind(i),
                        "",
                        Face::Binding(i),
                        self.keys.capture == Some(i),
                    );
                }
            }
            layout.add(
                area(right - HIT, bounds.y),
                Target::CloseHelp,
                "Close shortcuts",
                Face::Icon(Icon::Close),
                false,
            );
        }
        if self.history_open && !self.popup_open() && !self.details {
            self.add_history_panel(&mut layout, &state.drawing.history, panel_y, right);
        }
        for &(id, at) in &self.positions {
            layout.move_surface(id, at);
        }
        self.add_object_menu(&mut layout, state);
        layout
    }

    fn add_history_panel(&self, layout: &mut Layout, history: &History, y: f32, right: f32) {
        let entries = self
            .history_fork
            .map_or(self.history_path.as_slice(), |id| history.alternatives(id));
        let count = entries.len();
        if count == 0 {
            return;
        }
        let width = 280.;
        let rows = (((layout.height - y - PADDING - HEADER - HELP_FOOTER) / ROW) as usize)
            .clamp(1, 12)
            .min(count);
        let bounds = rrect(
            right - width,
            y,
            width,
            HEADER + rows as f32 * ROW + HELP_FOOTER,
        );
        let centered = if self.history_fork.is_none() && self.history_browse.is_none() {
            (count - 1)
                .saturating_sub(history.depth(history.current()))
                .saturating_sub(rows / 2)
        } else {
            0
        };
        let first = self
            .history_scroll
            .map_or(centered, |position| position as usize)
            .min(count - rows);
        layout.add_surface(SurfaceId::History, bounds, width - 2. * HIT, 12.);
        layout.history = Some(ScrollPanel {
            bounds,
            rows,
            first,
            count,
        });
        layout.add(
            rrect(right - HIT, y, HIT, HIT),
            Target::CloseHistory,
            "Close History",
            Face::Icon(Icon::Close),
            false,
        );
        if self.history_fork.is_some() || self.history_browse.is_some() {
            let back = if self.history_fork.is_some() {
                Target::HistoryFork(None)
            } else {
                Target::HistoryBrowse(None)
            };
            layout.add(
                rrect(right - 2. * HIT, y + 12., HIT, HIT - 12.),
                back,
                "Back",
                Face::Label,
                false,
            );
        }
        for row in 0..rows {
            let id = entries[count - 1 - first - row];
            let y = y + HEADER + row as f32 * ROW;
            let marker = self.history_fork.is_none() && !history.alternatives(id).is_empty();
            let end = right - if count > rows { HELP_TRACK + 6. } else { 6. };
            let split = end
                - if marker {
                    52.
                } else if self.history_fork.is_some() {
                    64.
                } else {
                    0.
                };
            layout.add(
                rrect(bounds.x + 4., y, split - bounds.x - 4., ROW),
                Command(PressCommand::RestoreHistory(id)),
                "",
                Face::History(id),
                id == history.current(),
            );
            if marker {
                layout.add(
                    rrect(split, y, end - split, ROW),
                    Target::HistoryFork(Some(id)),
                    "Show branches",
                    Face::Fork(history.alternatives(id).len()),
                    false,
                );
            } else if self.history_fork.is_some() {
                layout.add(
                    rrect(split, y, end - split, ROW),
                    Target::HistoryBrowse(Some(id)),
                    "Browse",
                    Face::Label,
                    false,
                );
            }
        }
    }

    pub(crate) fn hovered_history(&self, layout: &Layout, mouse: Vector2) -> Option<HistoryId> {
        if matches!(
            self.gesture,
            Some(Gesture::Canvas | Gesture::Picker | Gesture::Drag { .. } | Gesture::Scroll { .. })
        ) {
            return None;
        }
        match layout
            .control_at(layout.local(mouse))
            .filter(|c| c.enabled && !c.active)?
            .target
        {
            Target::Action(Command(PressCommand::RestoreHistory(id))) => Some(id),
            _ => None,
        }
    }

    fn activate(&mut self, target: Target) -> Option<UiAction> {
        match target {
            Target::ObjectMenu(action) => {
                self.close_object_menu();
                Some(action)
            }
            Target::More => {
                self.menu = !self.menu;
                self.details = false;
                self.font_menu = false;
                None
            }
            Target::MenuTab(section) => {
                self.menu_section = section;
                None
            }
            Target::MenuCommand(command) => {
                if command != PressCommand::CycleUiScale {
                    self.menu = false;
                    if self.focus == Some(target) {
                        self.focus = Some(Target::More);
                    }
                }
                Some(Command(command))
            }
            Target::Details => {
                self.details = !self.details;
                self.menu = false;
                self.font_menu = false;
                None
            }
            Target::FontMenu => {
                self.font_menu = !self.font_menu;
                self.menu = false;
                self.details = false;
                None
            }
            Target::FontChoice(font) => {
                self.font_menu = false;
                if self.focus == Some(target) {
                    self.focus = Some(Target::FontMenu);
                }
                Some(SetFont(font))
            }
            Target::CloseLocations => Some(ToggleLocations),
            Target::LocationSearch | Target::ClearLocationSearch => {
                if target == Target::ClearLocationSearch {
                    self.location_search = LocationSearch::default();
                    self.location_scroll = 0.;
                }
                self.focus = Some(Target::LocationSearch);
                None
            }
            Target::CloseHistory => Some(Command(PressCommand::ToggleHistory)),
            Target::HistoryFork(fork) => {
                self.history_fork = fork;
                self.history_scroll = None;
                self.clear_focus_if(|_| true);
                None
            }
            Target::CloseHelp => Some(Command(ToggleKeymapWindow)),
            Target::HistoryBrowse(branch) => {
                self.history_browse = branch;
                self.history_fork = None;
                self.history_scroll = None;
                self.clear_focus_if(|_| true);
                None
            }
            Target::Bind(i) => {
                self.keys.capture = Some(i);
                self.keys.message = None;
                None
            }
            Target::ResetKeys => {
                self.keys.reset();
                None
            }
            Target::Action(action) => Some(action),
        }
    }

    pub(crate) fn keyboard(
        &mut self,
        layout: &Layout,
        direction: Option<bool>,
        activate: bool,
        dismiss: bool,
    ) -> Option<UiAction> {
        if dismiss
            || self.focus.is_some_and(|target| {
                !layout
                    .controls
                    .iter()
                    .any(|c| c.enabled && c.target == target)
            })
        {
            self.focus = None;
        }
        if dismiss {
            return None;
        }
        let controls = || layout.controls.iter().filter(|control| control.enabled);
        if let Some(forward) = direction {
            let current = self
                .focus
                .and_then(|focus| controls().position(|c| c.target == focus));
            let count = controls().count();
            self.focus = if count == 0 {
                None
            } else {
                let index = match (current, forward) {
                    (Some(i), true) => (i + 1) % count,
                    (Some(i), false) => (i + count - 1) % count,
                    (None, true) => 0,
                    (None, false) => count - 1,
                };
                controls().nth(index).map(|c| c.target)
            };
        }
        if activate {
            let target = self.focus?;
            if controls().any(|c| c.target == target) {
                return self.activate(target);
            }
        }
        None
    }

    pub(crate) fn pointer(
        &mut self,
        layout: &Layout,
        mouse: Vector2,
        down: bool,
        blocked: bool,
    ) -> PointerFrame {
        let mouse = layout.local(mouse);
        let hovered = layout.control_at(mouse).filter(|control| control.enabled);
        if down && self.gesture.is_none() {
            self.focus = None;
            let target = hovered.map(|control| control.target);
            let grip = layout
                .surfaces
                .iter()
                .find(|surface| surface.grip.width > 0. && hit(surface.grip, mouse));
            if !target.is_some_and(|target| matches!(target, Target::ObjectMenu(_))) {
                self.close_object_menu();
            }
            if !blocked
                && !target.is_some_and(|t| {
                    matches!(
                        t,
                        Target::More | Target::MenuTab(_) | Target::MenuCommand(_)
                    )
                })
                && !grip.is_some_and(|g| g.id == SurfaceId::Menu)
            {
                self.menu = false;
            }
            if !blocked
                && !layout.details.is_some_and(|bounds| hit(bounds, mouse))
                && target != Some(Target::Details)
            {
                self.details = false;
            }
            if !blocked
                && !target.is_some_and(|target| {
                    matches!(target, Target::FontMenu | Target::FontChoice(_))
                })
                && !grip.is_some_and(|surface| surface.id == SurfaceId::Fonts)
            {
                self.font_menu = false;
            }
            self.gesture = Some(if blocked {
                Gesture::Picker
            } else if let Some((surface, panel)) = [
                (SurfaceId::Help, layout.help),
                (SurfaceId::History, layout.history),
            ]
            .into_iter()
            .find_map(|(surface, panel)| {
                panel
                    .filter(|p| p.max_scroll() > 0. && hit(p.track(), mouse))
                    .map(|p| (surface, p))
            }) {
                let thumb = panel.thumb();
                let grab_offset = if hit(thumb, mouse) {
                    mouse.y - thumb.y
                } else {
                    thumb.height / 2.
                };
                Gesture::Scroll {
                    surface,
                    grab_offset,
                }
            } else if target.is_some_and(|target| matches!(target, Target::ObjectMenu(_))) {
                Gesture::Overlay(target)
            } else if let Some(grip) = grip {
                Gesture::Drag {
                    surface: grip.id,
                    grab_offset: mouse - rvec2(grip.bounds.x, grip.bounds.y),
                }
            } else if layout.contains_local(mouse) {
                Gesture::Overlay(target)
            } else {
                Gesture::Canvas
            });
        }
        let mut frame = PointerFrame {
            canvas_down: down && matches!(self.gesture, Some(Gesture::Canvas)),
            picker_owned: matches!(self.gesture, Some(Gesture::Picker)),
            action: None,
        };
        if let Some(Gesture::Drag {
            surface,
            grab_offset,
        }) = self.gesture
        {
            self.move_surface(layout, surface, mouse - grab_offset);
        }
        if let Some(Gesture::Scroll {
            surface,
            grab_offset,
        }) = self.gesture
        {
            match surface {
                SurfaceId::Help => {
                    if let Some(panel) = layout.help {
                        self.help_scroll = panel.scroll_at(mouse.y, grab_offset).round();
                    }
                }
                SurfaceId::History => {
                    if let Some(panel) = layout.history.filter(|p| p.max_scroll() > 0.) {
                        self.history_scroll = Some(panel.scroll_at(mouse.y, grab_offset).round());
                    }
                }
                _ => {}
            }
        }
        if !down {
            if let Some(Gesture::Overlay(Some(pressed))) = self.gesture.take() {
                if let Some(control) = hovered.filter(|control| control.target == pressed) {
                    frame.action = self.activate(control.target);
                }
            }
        }
        frame
    }

    pub(crate) fn draw(
        &self,
        drawing: &mut RaylibDrawHandle,
        font: &impl RaylibFont,
        layout: &Layout,
        state: &State,
        brush: &Brush,
        mouse: Vector2,
    ) {
        let mouse = layout.local(mouse);
        if layout.scale == 1.0 {
            self.draw_controls(drawing, font, layout, state, brush, mouse);
        } else {
            let scale = crate::desktop::framebuffer_scale(drawing);
            let mut drawing = drawing.begin_mode2D(Camera2D {
                zoom: layout.scale * scale,
                ..Camera2D::default()
            });
            self.draw_controls(&mut drawing, font, layout, state, brush, mouse);
        }
    }

    fn draw_controls(
        &self,
        drawing: &mut impl RaylibDraw,
        font: &impl RaylibFont,
        layout: &Layout,
        state: &State,
        brush: &Brush,
        mouse: Vector2,
    ) {
        for panel in &layout.surfaces {
            surface(drawing, panel.bounds);
            if matches!(panel.id, SurfaceId::TextFormatting | SurfaceId::ObjectMenu) { continue; }
            let hot = hit(panel.grip, mouse)
                || matches!(self.gesture, Some(Gesture::Drag { surface, .. }) if surface == panel.id);
            let grip = panel.grip;
            let x = grip.x + grip.width / 2.0;
            let ink = if hot { BLUE } else { MUTED };
            for offset in [-5.0, 0.0, 5.0] {
                drawing.draw_circle((x + offset) as i32, (grip.y + 6.0) as i32, 1.2, ink);
            }
        }
        for &divider in &layout.dividers {
            drawing.draw_rectangle_rec(divider, BORDER);
        }
        if let Some(panel) = layout.locations {
            let b = panel.bounds;
            panel_heading(drawing, font, b, "Locations");
            if panel.count == 0 {
                text(
                    drawing,
                    font,
                    if state.drawing.locations.is_empty() { "No locations yet" } else { "No matches" },
                    b.x + 12.0,
                    b.y + HEADER + ROW + 11.0,
                    14.0,
                    MUTED,
                );
            }
            if panel.max_scroll() > 0 {
                let y = b.y + HEADER + ROW + 4.0;
                let h = b.height - HEADER - ROW - 8.0;
                let x = b.x + b.width - 6.0;
                drawing.draw_rectangle_rec(rrect(x, y, 2.0, h), HOVER);
                let thumb = (h * panel.rows as f32 / panel.count as f32).max(10.0);
                let top = y + (h - thumb) * panel.first as f32 / panel.max_scroll() as f32;
                drawing.draw_rectangle_rec(rrect(x, top, 2.0, thumb), DISABLED);
            }
        }
        if let Some(panel) = layout.history {
            let b = panel.bounds;
            let heading = if let Some(id) = self.history_fork {
                format!("Branches at #{id}")
            } else if let Some(id) = self.history_browse {
                format!("Branch #{id}")
            } else {
                "History".into()
            };
            panel_heading(drawing, font, b, &heading);
            if panel.max_scroll() > 0. {
                let rail = |r: Rectangle| rrect(r.x + 4., r.y, r.width - 8., r.height);
                drawing.draw_rectangle_rec(rail(panel.track()), HOVER);
                drawing.draw_rectangle_rec(rail(panel.thumb()), MUTED);
            }
            let footer = b.y + b.height - HELP_FOOTER;
            drawing.draw_rectangle_rec(rrect(b.x + 4., footer, b.width - 8., 1.), BORDER);
            text(
                drawing,
                font,
                "Hover to preview  |  Click to restore",
                b.x + 8.,
                footer + 6.,
                12.,
                MUTED,
            );
        }
        if let Some(panel) = layout.help {
            let bounds = panel.bounds;
            let track = panel.track();
            let thumb = panel.thumb();
            let rail = |b: Rectangle| rrect(b.x + 4., b.y, b.width - 8., b.height);
            drawing.draw_rectangle_rec(rail(track), HOVER);
            let scrolling = matches!(
                self.gesture,
                Some(Gesture::Scroll {
                    surface: SurfaceId::Help,
                    ..
                })
            );
            drawing.draw_rectangle_rec(
                rail(thumb),
                if scrolling || hit(track, mouse) {
                    BLUE
                } else {
                    DISABLED
                },
            );

            let footer_y = bounds.y + bounds.height - HELP_FOOTER;
            drawing.draw_rectangle_rec(
                rrect(bounds.x + 4., footer_y, bounds.width - 8., 1.),
                BORDER,
            );
            let status = format!(
                "Scroll or drag  |  {}-{} of {}",
                panel.first + 1,
                panel.first + panel.rows,
                COUNT + 1
            );
            let size = 12.
                * ((bounds.width - 16.) / font.measure_text(&status, 12., 0.).x.max(1.)).min(1.);
            text(
                drawing,
                font,
                &status,
                bounds.x + 8.,
                footer_y + 6.,
                size,
                MUTED,
            );

            let title = self
                .keys
                .message
                .as_deref()
                .unwrap_or(if self.keys.capture.is_some() {
                    "Press keys / Esc"
                } else {
                    "Keyboard shortcuts"
                });
            let size =
                14. * ((bounds.width - HIT - 16.) / font.measure_text(title, 14., 0.).x).min(1.);
            text(
                drawing,
                font,
                title,
                bounds.x + 8.,
                bounds.y + 16.,
                size,
                INK,
            );
        }
        if let Some(b) = layout.details {
            let text_tool = state.using_text_tool_or_typing();
            panel_heading(
                drawing,
                font,
                b,
                if text_tool {
                    "Text"
                } else {
                    brush.brush_type.label()
                },
            );
            let color = if text_tool {
                state.text_color.0
            } else {
                state.foreground_color.0
            };
            let y = b.y + HEADER + 7.0;
            let hex = format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b);
            let swatch = rrect(b.x + 12.0, y + 1.0, 12.0, 12.0);
            drawing.draw_rectangle_rec(swatch, color);
            drawing.draw_rectangle_lines_ex(swatch, 1.0, MUTED);
            text(drawing, font, &hex, b.x + 30.0, y, 14.0, INK);
            let metadata = if text_tool {
                "Text size (px)"
            } else {
                "Brush size (px)"
            };
            text(drawing, font, metadata, b.x + 12.0, y + 17.0, 13.0, MUTED);
        }
        if let Some(bounds) = layout.recording {
            drawing.draw_circle(bounds.x as i32 + 13, bounds.y as i32 + 24, 3.5, RED);
            text(
                drawing,
                font,
                "REC",
                bounds.x + 23.0,
                bounds.y + 17.0,
                13.0,
                RED,
            );
        }
        let hovered = layout.control_at(mouse);
        for control in &layout.controls {
            let bounds = control.bounds;
            if control.surface != SurfaceId::ObjectMenu && layout.surface(SurfaceId::ObjectMenu)
                .is_some_and(|menu| menu.bounds.check_collision_recs(bounds)) { continue; }
            let hot = hovered.is_some_and(|c| std::ptr::eq(c, control));
            let focused = self.focus == Some(control.target) && control.enabled;
            let pressed = matches!(self.gesture, Some(Gesture::Overlay(Some(target))) if target == control.target)
                && hot;
            let inset = rrect(
                bounds.x + 2.0,
                bounds.y + 2.0,
                bounds.width - 4.0,
                bounds.height - 4.0,
            );
            if pressed {
                drawing.draw_rectangle_rec(inset, HOVER);
            } else if control.active {
                drawing.draw_rectangle_rec(inset, SELECTED);
                drawing.draw_rectangle_rec(
                    rrect(inset.x, inset.y + inset.height - 2.0, inset.width, 2.0),
                    BLUE,
                );
            } else if hot && control.enabled {
                drawing.draw_rectangle_rec(inset, LAYER);
            }
            if focused {
                drawing.draw_rectangle_lines_ex(inset, 3.0, BLUE);
            }
            let color = if !control.enabled {
                DISABLED
            } else if control.active {
                BLUE
            } else {
                INK
            };
            let cx = bounds.x + bounds.width / 2.0;
            let cy = bounds.y + bounds.height / 2.0;
            match control.face {
                Face::Icon(icon) => icon.draw(drawing, rvec2(cx, cy), color),
                Face::Ellipsis => {
                    for offset in [-5, 0, 5] {
                        drawing.draw_circle(cx as i32 + offset, cy as i32, 1.5, color);
                    }
                }
                Face::Step(plus) => {
                    drawing.draw_rectangle_rec(rrect(cx - 6.0, cy - 1.0, 12.0, 2.0), color);
                    if plus {
                        drawing.draw_rectangle_rec(rrect(cx - 1.0, cy - 6.0, 2.0, 12.0), color);
                    }
                }
                Face::Swatch => {
                    let swatch =
                        if matches!(state.mode, Mode::TypingText | Mode::UsingTool(Tool::Text)) {
                            state.text_color.0
                        } else {
                            state.foreground_color.0
                        };
                    let well = rrect(cx - 10.0, cy - 10.0, 20.0, 20.0);
                    drawing.draw_rectangle_rec(well, swatch);
                    drawing.draw_rectangle_lines_ex(well, 1.0, MUTED);
                }
                Face::Zoom | Face::Size => {
                    let label = match control.face {
                        Face::Size if state.using_text_tool_or_typing() => {
                            format!("{} px", state.text_size.0)
                        }
                        Face::Size
                            if !matches!(
                                brush.brush_type,
                                BrushType::Drawing | BrushType::Deleting
                            ) =>
                        {
                            brush.brush_type.label().into()
                        }
                        Face::Size => format!("{:.0} px", brush.brush_size),
                        _ => crate::navigation::label(state.camera.zoom),
                    };
                    let x = cx - font.measure_text(&label, 15.0, 0.0).x / 2.0;
                    text(drawing, font, &label, x, cy - 8.0, 15.0, color);
                }
                Face::Scale => {
                    let label = format!("UI size {:.0}%", self.preferred_scale() * 100.0);
                    text(drawing, font, &label, bounds.x + 8.0, cy - 7.0, 14.0, color);
                }
                Face::FontDropdown => {
                    text(
                        drawing,
                        font,
                        state.font.label(),
                        bounds.x + 5.,
                        cy - 7.,
                        13.,
                        color,
                    );
                    let x = bounds.x + bounds.width - 9.;
                    drawing.draw_line_v(rvec2(x - 3., cy - 1.), rvec2(x, cy + 2.), color);
                    drawing.draw_line_v(rvec2(x, cy + 2.), rvec2(x + 3., cy - 1.), color);
                }
                Face::LiveBoard => {
                    let x = bounds.x + 13.;
                    let ink = if !control.enabled {
                        color
                    } else if control.active {
                        BLUE
                    } else {
                        MUTED
                    };
                    if control.active {
                        drawing.draw_circle(x as i32, cy as i32, 3.5, ink);
                    } else {
                        drawing.draw_circle_lines(x as i32, cy as i32, 3.5, ink);
                    }
                    text(drawing, font, "LIVE", x + 8., cy - 7., 13., ink);
                }
                Face::Format(glyph) => {
                    let size = 15.;
                    let width = font.measure_text(glyph, size, 0.).x;
                    text(drawing, font, glyph, cx - width / 2., cy - size / 2., size, color);
                }
                Face::Label => {
                    let width = font.measure_text(control.label, 15., 0.).x;
                    let size = 15. * ((bounds.width - 12.) / width.max(1.)).min(1.);
                    text(
                        drawing,
                        font,
                        control.label,
                        bounds.x + 8.,
                        cy - size / 2.,
                        size,
                        color,
                    );
                }
                Face::History(id) => {
                    let history = &state.drawing.history;
                    let label = history
                        .edit(id)
                        .map_or("Start of history", |edit| edit.action.history_label());
                    let suffix = if control.active {
                        " (current)"
                    } else if self
                        .history_fork
                        .is_some_and(|parent| history.preferred(parent) == Some(id))
                    {
                        " (preferred)"
                    } else {
                        ""
                    };
                    let label = format!("#{id}  {label}{suffix}");
                    let size = 14.
                        * ((bounds.width - 16.) / font.measure_text(&label, 14., 0.).x.max(1.))
                            .min(1.);
                    text(
                        drawing,
                        font,
                        &label,
                        bounds.x + 8.,
                        cy - size / 2.,
                        size,
                        color,
                    );
                }
                Face::Fork(count) => {
                    let label = format!("{count} >");
                    let x = cx - font.measure_text(&label, 13., 0.).x / 2.;
                    text(drawing, font, &label, x, cy - 6.5, 13., BLUE);
                }
                Face::Binding(i) => {
                    let (label, chord) = self.keys.row(i);
                    let size = 15.
                        * ((bounds.width - 20.)
                            / (font.measure_text(label, 15., 0.).x
                                + font.measure_text(&chord, 15., 0.).x))
                            .min(1.);
                    text(
                        drawing,
                        font,
                        label,
                        bounds.x + 6.,
                        cy - size / 2.,
                        size,
                        color,
                    );
                    text(
                        drawing,
                        font,
                        &chord,
                        bounds.x + bounds.width - 6. - font.measure_text(&chord, size, 0.).x,
                        cy - size / 2.,
                        size,
                        BLUE,
                    );
                }
                Face::LocationSearch => {
                    let x = bounds.x + 8.;
                    let y = cy - 8.;
                    let size = 14.;
                    let available = bounds.width - 18.;
                    let search = &self.location_search;
                    let width = |s| font.measure_text(s, size, 0.).x;
                    drawing.draw_rectangle_rec(rrect(x - 2., bounds.y + ROW - 3., available + 4., 1.), BORDER);
                    if search.query.is_empty() {
                        text(drawing, font, "Search locations", x, y, size, MUTED);
                    } else {
                        let mut start = 0;
                        while width(&search.query[start..search.cursor]) > available {
                            start += search.query[start..].chars().next().unwrap().len_utf8();
                        }
                        let mut end = search.query.len();
                        while width(&search.query[start..end]) > available {
                            end -= search.query[..end].chars().next_back().unwrap().len_utf8();
                        }
                        let value = &search.query[start..end];
                        if focused && search.select_all {
                            drawing.draw_rectangle_rec(rrect(x, y - 1., width(value), size + 3.), SELECTED);
                        }
                        text(drawing, font, value, x, y, size, INK);
                        if focused && !search.select_all {
                            let caret = x + width(&search.query[start..search.cursor]);
                            drawing.draw_line_ex(rvec2(caret, y), rvec2(caret, y + size + 2.), 1., BLUE);
                        }
                    }
                }
                Face::Location(index) => {
                    let location = &state.drawing.locations[index];
                    if !location.name.is_empty() {
                        let mut label: String = location
                            .name
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(80)
                            .collect();
                        while font.measure_text(&label, 15., 0.).x > bounds.width - 24.
                            && !label.is_empty()
                        {
                            label.pop();
                        }
                        if label != location.name {
                            label.push('…');
                        }
                        text(drawing, font, &label, bounds.x + 8., cy - 8., 15., color);
                        continue;
                    }
                    let coordinate = |n: f32| {
                        if n.abs() < 100_000.0 {
                            format!("{n:.0}")
                        } else {
                            format!("{n:.0e}")
                        }
                    };
                    let coords = if location.zoom == 1. {
                        format!("{}, {}", coordinate(location.x), coordinate(location.y))
                    } else {
                        crate::navigation::label(location.zoom)
                    };
                    let right = bounds.x + bounds.width - 8.0;
                    let coord_width = font.measure_text(&coords, 14., 0.).x;
                    let full_label = location_label(index);
                    let label = if font.measure_text(&full_label, 15., 0.).x + coord_width + 24. > bounds.width {
                        format!("{:02}", index + 1)
                    } else {
                        full_label
                    };
                    text(drawing, font, &label, bounds.x + 8.0, cy - 8.0, 15.0, color);
                    text(
                        drawing,
                        font,
                        &coords,
                        right - coord_width,
                        cy - 7.0,
                        14.0,
                        MUTED,
                    );
                }
            }
        }
        let focused = if state.mode == Mode::UsingTool(Tool::ColorPicker) {
            None
        } else {
            layout
                .controls
                .iter()
                .find(|c| c.enabled && self.focus == Some(c.target))
        };
        let tooltip = focused.or(hovered);
        if let Some(control) = tooltip.filter(|c| {
            !c.label.is_empty()
                && (!matches!(c.face, Face::Label)
                    || matches!(c.target, Target::Action(Command(_))))
        }) {
            let b = control.bounds;
            let shortcut = control.target.shortcut(&self.keys);
            let label = if shortcut.is_empty() {
                std::borrow::Cow::Borrowed(control.label)
            } else {
                std::borrow::Cow::Owned(format!("{}  {shortcut}", control.label))
            };
            let width = font.measure_text(&label, 15.0, 0.0).x.ceil() + 16.0;
            let x =
                (b.x + (b.width - width) / 2.0).clamp(4.0, (layout.width - width - 4.0).max(4.0));
            let y = if b.y + b.height + 36.0 > layout.height {
                b.y - 36.0
            } else {
                b.y + b.height + 4.0
            };
            drawing.draw_rectangle_rec(rrect(x, y, width, 32.0), INK);
            text(drawing, font, &label, x + 8.0, y + 8.0, 15.0, SURFACE);
        }
    }
}

fn hit(bounds: Rectangle, mouse: Vector2) -> bool {
    mouse.x >= bounds.x
        && mouse.x < bounds.x + bounds.width
        && mouse.y >= bounds.y
        && mouse.y < bounds.y + bounds.height
}

fn text(
    drawing: &mut impl RaylibDraw,
    font: &impl RaylibFont,
    value: &str,
    x: f32,
    y: f32,
    size: f32,
    color: Color,
) {
    drawing.draw_text_ex(font, value, rvec2(x.floor(), y.floor()), size, 0.0, color);
}

fn panel_heading(
    drawing: &mut impl RaylibDraw,
    font: &impl RaylibFont,
    bounds: Rectangle,
    label: &str,
) {
    text(
        drawing,
        font,
        label,
        bounds.x + 12.0,
        bounds.y + 12.0,
        16.0,
        INK,
    );
    drawing.draw_rectangle_rec(
        rrect(
            bounds.x + 1.0,
            bounds.y + HEADER - 1.0,
            bounds.width - 2.0,
            1.0,
        ),
        BORDER,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brush() -> Brush {
        Brush {
            brush_type: BrushType::Drawing,
            brush_size: 8.0,
        }
    }

    fn layout(ui: &WhiteboardUi) -> Layout {
        ui.layout(
            1280,
            720,
            &State::default(),
            &brush(),
            LiveBoardIndicator::Hidden,
        )
    }

    #[test]
    fn history_branch_browsing_and_hover_are_read_only_but_click_restores() {
        use crate::drawing::BoardEdit;
        let mut state = State::default();
        let mut ui = WhiteboardUi::default();
        let mut active_brush = brush();
        let set = |state: &mut State, color| {
            state
                .drawing
                .commit_batch(vec![BoardEdit::SetBackground(color)]);
        };
        set(&mut state, Color::RED);
        set(&mut state, Color::GREEN);
        state.drawing.undo();
        state.drawing.undo();
        set(&mut state, Color::BLUE);
        state.drawing.mark_saved();
        let revision = state.drawing.revision();
        ui.toggle_history();
        let layout = |ui: &WhiteboardUi, state: &State| {
            ui.layout(480, 360, state, &brush(), LiveBoardIndicator::Hidden)
        };
        let at = |layout: &Layout, target| {
            let bounds = layout
                .controls
                .iter()
                .find(|control| control.target == target)
                .unwrap()
                .bounds;
            rvec2(bounds.x + bounds.width / 2., bounds.y + bounds.height / 2.)
        };
        let click = |ui: &mut WhiteboardUi, layout: &Layout, target| {
            let at = at(layout, target);
            assert!(!ui.pointer(layout, at, true, false).canvas_down);
            ui.pointer(layout, at, false, false).action
        };
        ui.sync_history(&state.drawing);
        let l = layout(&ui, &state);
        assert_eq!(click(&mut ui, &l, Target::HistoryFork(Some(0))), None);
        let l = layout(&ui, &state);
        assert_eq!(click(&mut ui, &l, Target::HistoryBrowse(Some(1))), None);
        ui.sync_history(&state.drawing);
        let l = layout(&ui, &state);
        let command = PressCommand::RestoreHistory(2);
        let at = at(&l, Command(command).into());
        assert_eq!(ui.hovered_history(&l, at), Some(2));
        let mut preview = state.drawing.preview_history(2).unwrap();
        assert_eq!(preview.background_color.0, Color::GREEN);
        assert!(state.drawing.update_history_preview(&mut preview, 2, 1));
        assert_eq!(preview.background_color.0, Color::RED);
        assert_eq!(state.drawing.background_color.0, Color::BLUE);
        assert_eq!(state.drawing.revision(), revision);
        assert!(!state.drawing.unsaved());
        assert_eq!(
            click(&mut ui, &l, Command(command).into()),
            Some(Command(command))
        );
        command.apply(&mut state, &mut active_brush);
        assert_eq!(state.drawing.background_color.0, Color::GREEN);
        assert!(state.drawing.unsaved());
        state.drawing.undo();
        state.drawing.undo();
        state.drawing.redo();
        assert_eq!(state.drawing.background_color.0, Color::RED);
        assert_eq!(state.drawing.history.len(), 3);
    }

    #[test]
    fn pointer_owner_does_not_change_when_crossing_ui() {
        let mut ui = WhiteboardUi::default();
        let layout = layout(&ui);
        let canvas = rvec2(400.0, 400.0);
        let draw = rvec2(40.0, 40.0);
        assert!(ui.pointer(&layout, canvas, true, false).canvas_down);
        assert!(ui.pointer(&layout, draw, true, true).canvas_down);
        let release = ui.pointer(&layout, draw, false, false);
        assert!(!release.canvas_down);
        assert_eq!(release.action, None);
        assert!(!ui.pointer(&layout, draw, true, false).canvas_down);
        assert!(!ui.pointer(&layout, canvas, true, false).canvas_down);
        assert_eq!(ui.pointer(&layout, canvas, false, false).action, None);
        ui.pointer(&layout, draw, true, false);
        let release = ui.pointer(&layout, draw, false, false);
        assert_eq!(
            release.action,
            Some(Command(ChangeBrushType(BrushType::Drawing)))
        );
    }

    #[test]
    fn dragging_a_panel_moves_its_hit_targets_without_drawing_or_activating_on_release() {
        let mut ui = WhiteboardUi::default();
        let original = layout(&ui);
        let grab = rvec2(220, 22);
        assert!(!ui.pointer(&original, grab, true, false).canvas_down);
        assert!(
            !ui.pointer(&original, grab + rvec2(80, 300), true, false)
                .canvas_down
        );
        let moved = layout(&ui);
        let draw = rvec2(40, 46) + rvec2(80, 300);
        assert!(moved.control_at(rvec2(40, 46)).is_none());
        assert_eq!(
            moved.control_at(draw).unwrap().target,
            Command(ChangeBrushType(BrushType::Drawing)).into()
        );
        assert_eq!(
            ui.pointer(&moved, grab + rvec2(80, 300), false, false)
                .action,
            None
        );
        assert!(!ui.pointer(&moved, draw, true, false).canvas_down);
        assert_eq!(
            ui.pointer(&moved, draw, false, false).action,
            Some(Command(ChangeBrushType(BrushType::Drawing)))
        );

        let small = ui.layout(480, 360, &State::default(), &brush(), LiveBoardIndicator::Hidden);
        let b = small.surface(SurfaceId::Dock).unwrap().bounds;
        assert!(b.x + b.width <= 480.0 - PADDING && b.y + b.height <= 360.0 - PADDING);
    }

    #[test]
    fn panel_positions_survive_relaunch_and_can_be_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        let reopen = || WhiteboardUi::with_positions_file(Some(path.clone()));
        let mut ui = reopen();
        let original = layout(&ui);
        let default_dock = original.surface(SurfaceId::Dock).unwrap().bounds;
        let grip = rvec2(220, 22);
        let destination = grip + rvec2(80, 300);
        ui.pointer(&original, grip, true, false);
        ui.pointer(&original, destination, true, false);
        ui.save_positions();
        assert!(!path.exists());

        ui.pointer(&layout(&ui), destination, false, false);
        ui.save_positions();
        let mut ui = reopen();
        let restored = layout(&ui);
        let dock = restored.surface(SurfaceId::Dock).unwrap().bounds;
        assert_eq!(dock.x, default_dock.x + 80.0);
        assert_eq!(dock.y, default_dock.y + 300.0);

        ui.focus = Some(Command(ChangeBrushType(BrushType::Drawing)).into());
        ui.move_focused(&restored, rvec2(16, 0));
        ui.save_positions();
        let mut ui = reopen();
        assert_eq!(layout(&ui).surface(SurfaceId::Dock).unwrap().bounds.x, dock.x + 16.0);

        ui.drawing_changed();
        assert_eq!(layout(&ui).surface(SurfaceId::Dock).unwrap().bounds.y, dock.y);
        ui.reset_positions();
        ui.save_positions();
        assert_eq!(layout(&reopen()).surface(SurfaceId::Dock).unwrap().bounds, default_dock);
    }

    #[test]
    fn corrupt_panel_positions_fall_back_to_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        std::fs::write(&path, "not JSON").unwrap();
        let ui = WhiteboardUi::with_positions_file(Some(path));
        assert_eq!(layout(&ui).surfaces, layout(&WhiteboardUi::default()).surfaces);
    }

    #[test]
    fn larger_chrome_keeps_hit_targets_in_sync_with_what_is_drawn() {
        let mut ui = WhiteboardUi::default();
        ui.cycle_scale();
        ui.cycle_scale();
        ui.toggle_locations();
        ui.toggle_help();
        let mut state = State::default();
        state
            .drawing
            .locations
            .push(crate::document::Location::new(rvec2(100, 200), 1.));
        let layout = ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::Hidden);
        assert_eq!(layout.scale, 1.5);
        let row = layout
            .controls
            .iter()
            .find(|c| c.target == JumpLocation(0).into())
            .unwrap();
        let press = rvec2(row.bounds.x + 12.0, row.bounds.y + 12.0) * layout.scale;
        assert!(layout.contains(press));
        assert!(!ui.pointer(&layout, press, true, false).canvas_down);
        assert_eq!(
            ui.pointer(&layout, press, false, false).action,
            Some(JumpLocation(0))
        );
        let compact = ui.layout(480, 360, &state, &brush(), LiveBoardIndicator::Hidden);
        assert_eq!(compact.scale, 1.0);
        assert!(
            compact
                .surfaces
                .iter()
                .all(|s| s.bounds.x + s.bounds.width <= 480.0
                    && s.bounds.y + s.bounds.height <= 360.0)
        );
        assert_eq!(ui.scale(1280, 720), 1.5);
    }

    #[test]
    fn picker_owns_its_release_even_when_no_longer_blocking() {
        let mut ui = WhiteboardUi::default();
        let layout = layout(&ui);
        let draw = rvec2(40.0, 40.0);
        for (down, blocked) in [(true, true), (true, false), (false, false)] {
            let frame = ui.pointer(&layout, draw, down, blocked);
            assert!(frame.picker_owned);
            assert!(!frame.canvas_down);
            assert_eq!(frame.action, None);
        }
        assert!(!ui.pointer(&layout, draw, false, true).picker_owned);
    }

    #[test]
    fn clean_mode_hides_every_surface_without_resetting_panels_or_leaking_a_drag() {
        let mut ui = WhiteboardUi::default();
        ui.toggle_locations();
        ui.toggle_help();
        ui.toggle_dock();
        let state = State {
            is_recording_inputs: true,
            ..State::default()
        };
        let before = ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::On);
        let canvas = rvec2(400.0, 400.0);
        let toggle = rvec2(504.0, 40.0);
        assert!(before.locations.is_some() && before.help.is_some() && before.recording.is_some());
        assert!(!before.contains(rvec2(40.0, 40.0)));
        ui.pointer(&before, toggle, true, false);
        ui.toggle_clean();
        let hidden = ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::On);
        assert!(hidden.surfaces.is_empty() && hidden.controls.is_empty());
        assert!(!ui.scroll(&hidden, toggle, -1.0));
        assert!(!ui.pointer(&hidden, canvas, true, false).canvas_down);
        ui.toggle_clean();
        let after = ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::On);
        assert_eq!(ui.pointer(&after, toggle, false, false).action, None);
        assert_eq!(before.surfaces, after.surfaces);
    }

    #[test]
    fn locations_scroll_and_keep_replay_rows_stable() {
        let mut ui = WhiteboardUi::default();
        let mut state = State::default();
        state.drawing.locations = vec![crate::document::Location::new(rvec2(0, 0), 1.); 50];
        assert!(ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::Hidden).locations.is_none());
        ui.toggle_locations();
        let layout = ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::Hidden);
        assert_eq!(
            layout.control_at(rvec2(544.0, 40.0)).unwrap().target,
            ToggleLocations.into()
        );
        for (index, y) in [170.0, 206.0].into_iter().enumerate() {
            assert_eq!(
                layout.control_at(rvec2(1152.0, y)).unwrap().target,
                JumpLocation(index).into()
            );
        }
        let row = rvec2(1152.0, 170.0);
        assert!(ui.scroll(&layout, row, -1.0));
        let scrolled = ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::Hidden);
        assert_eq!(
            scrolled.control_at(row).unwrap().target,
            JumpLocation(1).into()
        );
        assert!(ui.scroll(&scrolled, row, -100.0));
        let end = ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::Hidden).locations.unwrap();
        assert_eq!(end.first + end.rows, state.drawing.locations.len());
    }

    #[test]
    fn location_search_filters_before_scrolling_and_keeps_original_indices() {
        let mut state = State::default();
        for index in 0..12 {
            let mut location = Location::new(rvec2(index, 0), 1.);
            if [1, 6, 10, 11].contains(&index) {
                location.name = format!("DÉTAIL {index}");
            }
            location.favourite = index >= 10;
            state.drawing.locations.push(location);
        }
        assert_eq!(matching_locations(&state.drawing.locations, " location 01 "), [0]);
        let mut ui = WhiteboardUi::default();
        ui.toggle_locations();
        let layout = |ui: &WhiteboardUi| ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::Hidden);
        let first = layout(&ui);
        ui.scroll(&first, rvec2(1152, 170), -3.);
        let search = rvec2(1130, 134);
        assert!(!ui.pointer(&first, search, true, false).canvas_down);
        ui.pointer(&first, search, false, false);
        assert!(ui.searching_locations());
        for ch in "détail".chars() {
            ui.edit_location_search(TextInput::Insert(ch));
        }
        assert_eq!(ui.location_scroll, 0.);
        let filtered = layout(&ui);
        let rows: Vec<_> = filtered.controls.iter().filter_map(|c| match c.target {
            Target::Action(JumpLocation(index)) => Some(index),
            _ => None,
        }).collect();
        assert_eq!(rows, [10, 11, 1, 6]);
        let star = rvec2(1238, 170);
        assert!(!ui.pointer(&filtered, star, true, false).canvas_down);
        assert_eq!(ui.pointer(&filtered, star, false, false).action, Some(ToggleLocationFavourite(10)));
        assert_eq!(ui.pointer(&filtered, rvec2(1152, 170), true, false).action, None);
        assert_eq!(ui.pointer(&filtered, rvec2(1152, 170), false, false).action, Some(JumpLocation(10)));
        ui.pointer(&filtered, search, true, false);
        ui.pointer(&filtered, search, false, false);
        ui.edit_location_search(TextInput::Insert('x'));
        assert_eq!(layout(&ui).locations.unwrap().count, 0);
        ui.edit_location_search(TextInput::Backspace);
        assert_eq!(layout(&ui).locations.unwrap().count, 4);
        let clear = rvec2(1238, 134);
        ui.pointer(&filtered, clear, true, false);
        ui.pointer(&filtered, clear, false, false);
        assert_eq!(layout(&ui).locations.unwrap().count, 12);
    }

    #[test]
    fn shortcuts_scrollbar_tracks_wheel_and_drags_to_the_last_row() {
        let mut ui = WhiteboardUi::default();
        ui.toggle_help();
        ui.cycle_scale();
        let original = layout(&ui);
        let at = original.help.unwrap().bounds;
        ui.move_surface(&original, SurfaceId::Help, rvec2(at.x - 120., at.y));
        let first = layout(&ui);
        let panel = first.help.unwrap();
        let track = panel.track();
        let on_track = |y| rvec2(track.x + track.width / 2., y) * first.scale;
        assert!(ui.scroll(&first, on_track(track.y + 10.), -4.));
        let scrolled = layout(&ui);
        let panel = scrolled.help.unwrap();
        assert_eq!(panel.first, 4);
        assert!(panel.thumb().y > track.y);

        let thumb = panel.thumb();
        let start = on_track(thumb.y + thumb.height / 2.);
        assert!(!ui.pointer(&scrolled, start, true, false).canvas_down);
        let beyond = on_track(track.y + track.height + 40.);
        assert!(!ui.pointer(&scrolled, beyond, true, false).canvas_down);
        assert_eq!(ui.pointer(&scrolled, beyond, false, false).action, None);
        let end = layout(&ui);
        assert!(end
            .controls
            .iter()
            .any(|control| control.target == Target::ResetKeys));
        assert_eq!(end.help.unwrap().first + panel.rows, COUNT + 1);
        assert!(ui.keys.capture.is_none());
    }

    #[test]
    fn portable_edit_menu_routes_group_and_ungroup_to_the_same_commands_as_shortcuts() {
        let mut ui = WhiteboardUi::default();
        let mut state = State::default();
        let click = |ui: &mut WhiteboardUi, state: &State, target| {
            let layout = ui.layout(1280, 720, state, &brush(), LiveBoardIndicator::Hidden);
            let control = layout
                .controls
                .iter()
                .find(|control| control.target == target)
                .unwrap();
            let at = rvec2(
                control.bounds.x + control.bounds.width / 2.,
                control.bounds.y + control.bounds.height / 2.,
            );
            assert!(!ui.pointer(&layout, at, true, false).canvas_down);
            ui.pointer(&layout, at, false, false).action
        };
        click(&mut ui, &state, Target::More);
        click(&mut ui, &state, Target::MenuTab(MenuSection::Edit));
        assert_eq!(
            click(
                &mut ui,
                &state,
                Target::MenuCommand(PressCommand::GroupSelection)
            ),
            None
        );

        let keys = state.drawing.add_objects_with_undo(
            (0..2)
                .map(|_| crate::document::Thing {
                    kind: crate::document::Renderable::Stroke(crate::document::Stroke::new(
                        Color::BLACK,
                        2.,
                    )),
                })
                .collect(),
            Vec::new(),
        );
        state.select(keys.clone());
        click(&mut ui, &state, Target::More);
        let Some(Command(group)) = click(
            &mut ui,
            &state,
            Target::MenuCommand(PressCommand::GroupSelection),
        ) else {
            panic!("expected Group command")
        };
        group.apply(&mut state, &mut brush());
        assert_eq!(state.drawing.expand_selection(vec![keys[0]]), keys);

        click(&mut ui, &state, Target::More);
        let Some(Command(ungroup)) = click(
            &mut ui,
            &state,
            Target::MenuCommand(PressCommand::UngroupSelection),
        ) else {
            panic!("expected Ungroup command")
        };
        ungroup.apply(&mut state, &mut brush());
        assert_eq!(state.drawing.expand_selection(vec![keys[0]]), [keys[0]]);
    }

    #[test]
    fn live_board_indicator_opens_connection_options_before_and_during_sharing() {
        let mut ui = WhiteboardUi::default();
        let mut state = State::default();
        let action = Command(PressCommand::LiveBoard);
        for (indicator, active) in [(LiveBoardIndicator::Off, false), (LiveBoardIndicator::On, true)] {
            let layout = ui.layout(480, 360, &state, &brush(), indicator);
            let control = layout
                .controls
                .iter()
                .find(|c| c.target == Target::Action(action))
                .unwrap();
            assert_eq!(control.active, active);
            assert!(control.enabled);
            let center = rvec2(control.bounds.x + 20., control.bounds.y + 18.);
            let press = ui.pointer(&layout, center, true, false);
            assert!(!press.canvas_down && press.action.is_none());
            assert_eq!(ui.pointer(&layout, center, false, false).action, Some(action));
            ui.focus = Some(control.target);
            assert_eq!(ui.keyboard(&layout, None, true, false), Some(action));
        }

        state.is_playing_inputs = true;
        let layout = ui.layout(480, 360, &state, &brush(), LiveBoardIndicator::On);
        assert!(layout.controls.iter().any(|c| {
            c.target == Target::Action(action) && c.active && !c.enabled
        }));
        assert_eq!(ui.keyboard(&layout, None, true, false), None);
        assert!(ui
            .layout(480, 360, &state, &brush(), LiveBoardIndicator::Hidden)
            .surface(SurfaceId::LiveBoard)
            .is_none());
    }

    #[test]
    fn all_surfaces_fit_without_overlaps_at_supported_sizes() {
        let mut ui = WhiteboardUi::default();
        ui.toggle_help();
        ui.toggle_locations();
        ui.menu = true;
        let mut state = State {
            is_recording_inputs: true,
            ..State::default()
        };
        state.drawing.locations = vec![crate::document::Location::new(rvec2(0, 0), 1.); 20];
        for (width, height) in [
            (480, 360),
            (767, 360),
            (768, 360),
            (879, 360),
            (880, 360),
            (943, 360),
            (944, 360),
            (1280, 720),
        ] {
            let layout = ui.layout(width, height, &state, &brush(), LiveBoardIndicator::On);
            for (index, panel) in layout.surfaces.iter().enumerate() {
                let b = panel.bounds;
                assert!(b.x >= PADDING && b.y >= PADDING);
                assert!(b.x + b.width <= width as f32 - PADDING);
                assert!(b.y + b.height <= height as f32 - PADDING);
                assert!(layout.surfaces[index + 1..].iter().all(|other| {
                    let other = other.bounds;
                    b.x + b.width <= other.x
                        || other.x + other.width <= b.x
                        || b.y + b.height <= other.y
                        || other.y + other.height <= b.y
                }));
            }
            for c in &layout.controls {
                assert!(layout.contains(rvec2(c.bounds.x, c.bounds.y)));
                assert_eq!(
                    layout
                        .control_at(rvec2(c.bounds.x, c.bounds.y))
                        .unwrap()
                        .target,
                    c.target
                );
            }
        }
    }

    #[test]
    fn keyboard_focus_wraps_activates_and_clears_without_toggling_panels() {
        let mut ui = WhiteboardUi::default();
        let before = layout(&ui);
        assert_eq!(
            ui.keyboard(&before, Some(false), true, false),
            Some(Zoom(1.0))
        );
        assert_eq!(
            ui.keyboard(&before, Some(true), true, false),
            Some(Command(ChangeBrushType(BrushType::Drawing)))
        );
        assert!(ui.has_focus());
        ui.toggle_dock();
        assert!(!ui.has_focus());
        ui.toggle_help();
        let help = layout(&ui);
        assert_eq!(
            ui.keyboard(&help, Some(false), true, false),
            Some(Command(ToggleKeymapWindow))
        );
        assert_eq!(ui.keyboard(&help, None, true, true), None);
        assert!(!ui.has_focus());
        assert!(ui.help);
    }

    #[test]
    fn dismissing_context_menus_keeps_persistent_panels_and_cancels_pending_clicks() {
        let mut ui = WhiteboardUi::default();
        ui.toggle_help();
        for (trigger, surface, target) in [
            (Target::More, SurfaceId::Menu, Target::MenuCommand(Undo)),
            (Target::Details, SurfaceId::Details, Target::Action(AdjustToolSize(1.))),
            (Target::FontMenu, SurfaceId::Fonts, Target::FontChoice(Typeface::ALL[0])),
        ] {
            ui.activate(trigger);
            ui.gesture = Some(Gesture::Overlay(Some(target)));
            assert!(ui.dismiss_context_menu(), "{surface:?}");
            assert!(matches!(ui.gesture, Some(Gesture::Overlay(None))));
            assert!(!ui.dismiss_context_menu());
            assert!(ui.help);
        }
    }

    #[test]
    fn size_inspector_adjusts_text_while_typing_without_opening_the_file_menu() {
        let mut ui = WhiteboardUi::default();
        let state = State {
            mode: Mode::TypingText,
            ..State::default()
        };
        let layout = ui.layout(480, 360, &state, &brush(), LiveBoardIndicator::Hidden);
        let size = rvec2(428.0, 40.0);
        ui.pointer(&layout, size, true, false);
        assert_eq!(ui.pointer(&layout, size, false, false).action, None);
        let details_layout = ui.layout(480, 360, &state, &brush(), LiveBoardIndicator::Hidden);
        assert!(details_layout.details.is_some());
        let plus = rvec2(96.0, 228.0);
        ui.pointer(&details_layout, plus, true, false);
        assert_eq!(
            ui.pointer(&details_layout, plus, false, false).action,
            Some(AdjustToolSize(1.0))
        );
        assert!(!ui.menu);
    }

    #[test]
    fn typing_disables_commands_but_leaves_canvas_view_controls_available() {
        let ui = WhiteboardUi::default();
        let state = State {
            mode: Mode::TypingText,
            ..State::default()
        };
        let layout = ui.layout(1280, 720, &state, &brush(), LiveBoardIndicator::Hidden);
        assert!(!layout.control_at(rvec2(40.0, 40.0)).unwrap().enabled);
        assert!(layout.control_at(rvec2(240.0, 40.0)).unwrap().enabled);
        assert!(layout.control_at(rvec2(584.0, 40.0)).unwrap().enabled);
    }
}
