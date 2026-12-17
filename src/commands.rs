use crate::drawing::LayerPlacement;
use crate::state::{Brush, BrushType, Mode, State, Tool};

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy)]
#[cfg_attr(all(target_os = "macos", feature = "shared-raylib"), derive(serde::Serialize, serde::Deserialize))]
pub(crate) enum PressCommand {
    Undo,
    Redo,
    RestoreHistory(crate::history::HistoryId),
    UseTextTool,
    ToggleDebugging,
    ToggleBounds,
    Save,
    SaveAs,
    Load,
    Quit,
    ChangeBrushType(BrushType),
    CycleShape,
    PickBackgroundColor,
    ToggleKeymapWindow,
    UseColorPicker,
    ToggleRecording,
    LoadAndPlayRecordedInputs,
    UseSelectionPicker,
    RecordLocation,
    FitAll,
    NextArea,
    CopySelection,
    CutSelection,
    DuplicateSelection,
    DeleteSelection,
    GroupSelection,
    UngroupSelection,
    BringToFront,
    SendToBack,
    BringForward,
    SendBackward,
    Paste,
    OpenCard,
    ReloadHtml,
    ToggleClean,
    ToggleLocations,
    ToggleHistory,
    ToggleDock,
    ResetChrome,
    CycleUiScale,
    LiveBoard,
    AskPi,
    NameLocation,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum HoldCommand {
    CameraZoom(i32),
    PanCameraHorizontal(i32),
    PanCameraVertical(i32),
    ChangeToolSize(i32),
    SpawnBrushStrokes(StressArea),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StressArea {
    Visible,
    Offscreen,
}

pub(crate) enum Effect {
    ToggleDebugging,
    ToggleBounds,
    Save { choose_path: bool },
    Open,
    Quit,
    FitAll,
    NextArea,
    ToggleKeymapWindow,
    ToggleRecording,
    PlayRecording,
    CopySelection { cut: bool },
    Paste,
    OpenCard,
    ReloadHtml,
    ToggleClean,
    ToggleLocations,
    ToggleHistory,
    ToggleDock,
    ResetChrome,
    CycleUiScale,
    LiveBoard,
    AskPi,
    NameLocation,
}

impl PressCommand {
    fn view_only(self) -> bool {
        use PressCommand::*;
        matches!(
            self,
            ToggleClean
                | ToggleLocations
                | ToggleHistory
                | ToggleDock
                | ToggleKeymapWindow
                | ToggleDebugging
                | ToggleBounds
                | ResetChrome
                | CycleUiScale
        )
    }

    pub(crate) fn apply(self, state: &mut State, brush: &mut Brush) -> Option<Effect> {
        use PressCommand::*;
        if matches!(
            self,
            ChangeBrushType(_)
                | CycleShape
                | UseTextTool
                | UseColorPicker
                | PickBackgroundColor
                | UseSelectionPicker
                | Undo
                | Redo
        ) && !state.selected_things.is_empty()
        {
            state.select(Vec::new());
        }
        match self {
            CopySelection | CutSelection => {
                return Some(Effect::CopySelection {
                    cut: self == CutSelection,
                })
            }
            DuplicateSelection => {
                if let Some(copy) = crate::canvas::ObjectCopy::from_selection(state) {
                    copy.duplicate(state);
                }
            }
            DeleteSelection => state.delete_selection(),
            GroupSelection => state.drawing.group_with_undo(&state.selected_things),
            UngroupSelection => state.drawing.ungroup_with_undo(&state.selected_things),
            BringToFront | SendToBack | BringForward | SendBackward => {
                let placement = match self {
                    BringToFront => LayerPlacement::Front,
                    SendToBack => LayerPlacement::Back,
                    BringForward => LayerPlacement::Forward,
                    SendBackward => LayerPlacement::Backward,
                    _ => unreachable!(),
                };
                state.drawing.restack_with_undo(&state.selected_things, placement);
            }
            Undo => state.drawing.undo(),
            Redo => state.drawing.redo(),
            RestoreHistory(id) => {
                if state.drawing.restore_history(id) {
                    state.select(Vec::new());
                }
            }
            CycleShape => {
                brush.brush_type = brush.brush_type.next();
                state.mode = Mode::UsingTool(Tool::Brush);
            }
            ChangeBrushType(kind) => {
                brush.brush_type = kind;
                state.mode = Mode::UsingTool(Tool::Brush);
            }
            UseTextTool => state.mode = Mode::UsingTool(Tool::Text),
            PickBackgroundColor => state.mode = Mode::PickingBackgroundColor,
            UseColorPicker => state.mode = Mode::UsingTool(Tool::ColorPicker),
            UseSelectionPicker => state.mode = Mode::UsingTool(Tool::Selection),
            RecordLocation => state.drawing.add_location_with_undo(crate::document::Location::new(
                state.camera.target,
                state.camera.zoom,
            )),
            FitAll => return Some(Effect::FitAll),
            NextArea => return Some(Effect::NextArea),
            Save | SaveAs => {
                return Some(Effect::Save {
                    choose_path: self == SaveAs,
                })
            }
            Load => return Some(Effect::Open),
            Quit => return Some(Effect::Quit),
            ToggleDebugging => return Some(Effect::ToggleDebugging),
            ToggleBounds => return Some(Effect::ToggleBounds),
            ToggleKeymapWindow => return Some(Effect::ToggleKeymapWindow),
            ToggleRecording => return Some(Effect::ToggleRecording),
            LoadAndPlayRecordedInputs => return Some(Effect::PlayRecording),
            Paste => return Some(Effect::Paste),
            OpenCard => return Some(Effect::OpenCard),
            ReloadHtml => return Some(Effect::ReloadHtml),
            ToggleClean => return Some(Effect::ToggleClean),
            ToggleLocations => return Some(Effect::ToggleLocations),
            ToggleHistory => return Some(Effect::ToggleHistory),
            ToggleDock => return Some(Effect::ToggleDock),
            ResetChrome => return Some(Effect::ResetChrome),
            CycleUiScale => return Some(Effect::CycleUiScale),
            LiveBoard => return Some(Effect::LiveBoard),
            AskPi => return Some(Effect::AskPi),
            NameLocation => return Some(Effect::NameLocation),
        }
        None
    }
}

/// A canvas gesture commits under the tool that started it. Commands that can
/// change the drawing or tool wait for release; view controls stay responsive.
#[derive(Default)]
pub(crate) struct CommandQueue {
    pending: Vec<PressCommand>,
}

impl CommandQueue {
    pub(crate) fn ready(
        &mut self,
        commands: impl IntoIterator<Item = PressCommand>,
        canvas_down: bool,
        typing: bool,
    ) -> Vec<PressCommand> {
        let mut ready = Vec::new();
        if !canvas_down {
            ready = std::mem::take(&mut self.pending);
        }
        for command in commands {
            if canvas_down && !command.view_only() && !(typing && command == PressCommand::Paste) {
                if !typing {
                    self.pending.push(command);
                }
            } else {
                ready.push(command);
            }
        }
        if typing {
            ready.retain(|command| command.view_only() || *command == PressCommand::Paste);
        }
        ready
    }
}

impl HoldCommand {
    /// Benchmark placement requires the desktop adapter's screen transform.
    pub(crate) fn apply(
        self,
        state: &mut State,
        brush: &mut Brush,
        nav: &mut crate::navigation::Navigation,
        elapsed: f32,
    ) -> Option<StressArea> {
        use raylib::math::Vector2;
        match self {
            Self::CameraZoom(rate) => {
                nav.zoom(f64::from(rate) * f64::from(elapsed), Vector2::zero())
            }
            Self::PanCameraHorizontal(rate) => nav.pan(Vector2::new(rate as f32 * elapsed, 0.)),
            Self::PanCameraVertical(rate) => nav.pan(Vector2::new(0., rate as f32 * elapsed)),
            Self::ChangeToolSize(rate) => match state.mode {
                Mode::UsingTool(Tool::Brush) => brush.brush_size += rate as f32 * elapsed,
                Mode::UsingTool(Tool::Text) => {
                    let amount = (rate.unsigned_abs() as f32 * elapsed) as u32;
                    let amount = amount.max(1);
                    if rate > 0 {
                        state.text_size.0 = state.text_size.0.saturating_add(amount);
                    } else {
                        state.text_size.0 = state.text_size.0.saturating_sub(amount).max(1);
                    }
                }
                _ => {}
            },
            Self::SpawnBrushStrokes(area) => return Some(area),
        }
        None
    }
}
