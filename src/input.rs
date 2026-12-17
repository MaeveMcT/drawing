use crate::{
    commands::{HoldCommand, PressCommand},
    replay::ReplayCommand,
    state::BrushType,
};
use raylib::{
    consts::KeyboardKey::{self, *},
    core::input::key_from_i32,
};
use std::{collections::HashMap, path::PathBuf};

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SUPER: u8 = 4;
const SHIFT: u8 = 8;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Press(PressCommand),
    Hold(HoldCommand),
    Replay(ReplayCommand),
}
#[derive(Clone, Copy, PartialEq, Debug)]
struct Chord(KeyboardKey, u8);
impl Chord {
    fn label(self) -> String {
        let mut s = String::new();
        for (bit, label) in [
            (CTRL, "Ctrl+"),
            (ALT, "Alt+"),
            (SUPER, "Cmd+"),
            (SHIFT, "Shift+"),
        ] {
            if self.1 & bit != 0 {
                s.push_str(label);
            }
        }
        match self.0 {
            KEY_NULL => return "Unbound".into(),
            KEY_ZERO => s.push('0'),
            KEY_SLASH => s.push('/'),
            KEY_APOSTROPHE => s.push('\''),
            KEY_LEFT_BRACKET => s.push('['),
            KEY_RIGHT_BRACKET => s.push(']'),
            k => s.push_str(format!("{k:?}").trim_start_matches("KEY_")),
        }
        s
    }
}
fn modifiers(down: &impl Fn(KeyboardKey) -> bool) -> u8 {
    let bit = |l, r, b| if down(l) || down(r) { b } else { 0 };
    bit(KEY_LEFT_CONTROL, KEY_RIGHT_CONTROL, CTRL)
        | bit(KEY_LEFT_ALT, KEY_RIGHT_ALT, ALT)
        | bit(KEY_LEFT_SUPER, KEY_RIGHT_SUPER, SUPER)
        | bit(KEY_LEFT_SHIFT, KEY_RIGHT_SHIFT, SHIFT)
}

use Action::*;
use HoldCommand::*;
use PressCommand::*;
const DEFAULTS: &[(&str, Chord, Action)] = &[
    (
        "Draw freehand",
        Chord(KEY_Q, 0),
        Press(ChangeBrushType(BrushType::Drawing)),
    ),
    (
        "Erase strokes",
        Chord(KEY_E, 0),
        Press(ChangeBrushType(BrushType::Deleting)),
    ),
    ("Cycle shapes", Chord(KEY_F, 0), Press(CycleShape)),
    ("Write or edit text", Chord(KEY_T, 0), Press(UseTextTool)),
    (
        "Select and move",
        Chord(KEY_G, 0),
        Press(UseSelectionPicker),
    ),
    ("Pick ink color", Chord(KEY_C, 0), Press(UseColorPicker)),
    ("Canvas color", Chord(KEY_B, 0), Press(PickBackgroundColor)),
    ("Undo edit", Chord(KEY_Z, 0), Press(Undo)),
    ("Redo edit", Chord(KEY_R, 0), Press(Redo)),
    ("Copy selection", Chord(KEY_C, CTRL), Press(CopySelection)),
    (
        "Copy (alternate)",
        Chord(KEY_C, SUPER),
        Press(CopySelection),
    ),
    ("Cut selection", Chord(KEY_X, CTRL), Press(CutSelection)),
    ("Cut (alternate)", Chord(KEY_X, SUPER), Press(CutSelection)),
    ("Duplicate", Chord(KEY_D, CTRL), Press(DuplicateSelection)),
    (
        "Duplicate (alternate)",
        Chord(KEY_D, SUPER),
        Press(DuplicateSelection),
    ),
    (
        "Delete selection",
        Chord(KEY_DELETE, 0),
        Press(DeleteSelection),
    ),
    (
        "Delete (alternate)",
        Chord(KEY_BACKSPACE, 0),
        Press(DeleteSelection),
    ),
    ("Group selection", Chord(KEY_G, CTRL), Press(GroupSelection)),
    (
        "Group (alternate)",
        Chord(KEY_G, SUPER),
        Press(GroupSelection),
    ),
    (
        "Ungroup selection",
        Chord(KEY_G, CTRL | SHIFT),
        Press(UngroupSelection),
    ),
    (
        "Ungroup (alternate)",
        Chord(KEY_G, SUPER | SHIFT),
        Press(UngroupSelection),
    ),
    ("Bring to Front", Chord(KEY_RIGHT_BRACKET, CTRL | SHIFT), Press(BringToFront)),
    ("Bring Forward", Chord(KEY_RIGHT_BRACKET, CTRL), Press(BringForward)),
    ("Send Backward", Chord(KEY_LEFT_BRACKET, CTRL), Press(SendBackward)),
    ("Send to Back", Chord(KEY_LEFT_BRACKET, CTRL | SHIFT), Press(SendToBack)),
    ("Paste", Chord(KEY_V, CTRL), Press(Paste)),
    ("Paste (alternate)", Chord(KEY_V, SUPER), Press(Paste)),
    ("Save drawing", Chord(KEY_S, CTRL), Press(Save)),
    ("Save drawing (alternate)", Chord(KEY_S, SUPER), Press(Save)),
    ("Save as...", Chord(KEY_S, CTRL | ALT), Press(SaveAs)),
    (
        "Save as... (alternate)",
        Chord(KEY_S, SUPER | SHIFT),
        Press(SaveAs),
    ),
    ("Open drawing", Chord(KEY_O, CTRL), Press(Load)),
    ("Open drawing (alternate)", Chord(KEY_O, SUPER), Press(Load)),
    ("Mark location", Chord(KEY_U, 0), Press(RecordLocation)),
    (
        "Name this location",
        Chord(KEY_U, SHIFT),
        Press(NameLocation),
    ),
    ("Ask Pi", Chord(KEY_K, SUPER), Press(AskPi)),
    ("Ask Pi (alternate)", Chord(KEY_K, CTRL), Press(AskPi)),
    ("Mark & next area", Chord(KEY_N, 0), Press(NextArea)),
    ("Show locations", Chord(KEY_F3, 0), Press(ToggleLocations)),
    (
        "Show history",
        Chord(KEY_H, CTRL | SHIFT),
        Press(ToggleHistory),
    ),
    ("Hide/show UI", Chord(KEY_F2, 0), Press(ToggleClean)),
    ("Toggle tools", Chord(KEY_F4, 0), Press(ToggleDock)),
    (
        "Edit shortcuts",
        Chord(KEY_SLASH, 0),
        Press(ToggleKeymapWindow),
    ),
    ("Scale UI", Chord(KEY_F9, 0), Press(CycleUiScale)),
    ("Reset panels", Chord(KEY_F10, 0), Press(ResetChrome)),
    (
        "Pan up (hold)",
        Chord(KEY_W, 0),
        Hold(PanCameraVertical(-250)),
    ),
    (
        "Pan left (hold)",
        Chord(KEY_A, 0),
        Hold(PanCameraHorizontal(-250)),
    ),
    (
        "Pan down (hold)",
        Chord(KEY_S, 0),
        Hold(PanCameraVertical(250)),
    ),
    (
        "Pan right (hold)",
        Chord(KEY_D, 0),
        Hold(PanCameraHorizontal(250)),
    ),
    ("Fit all content", Chord(KEY_ZERO, 0), Press(FitAll)),
    ("Zoom in (hold)", Chord(KEY_K, 0), Hold(CameraZoom(15))),
    ("Zoom out (hold)", Chord(KEY_L, 0), Hold(CameraZoom(-15))),
    (
        "Smaller (hold)",
        Chord(KEY_LEFT_BRACKET, 0),
        Hold(ChangeToolSize(-50)),
    ),
    (
        "Larger (hold)",
        Chord(KEY_RIGHT_BRACKET, 0),
        Hold(ChangeToolSize(50)),
    ),
    ("Debug overlay", Chord(KEY_M, 0), Press(ToggleDebugging)),
    ("Bounds & axes", Chord(KEY_M, SHIFT), Press(ToggleBounds)),
    ("Record inputs", Chord(KEY_V, 0), Press(ToggleRecording)),
    (
        "Play recording",
        Chord(KEY_APOSTROPHE, 0),
        Press(LoadAndPlayRecordedInputs),
    ),
    (
        "Stress test (hold)",
        Chord(KEY_H, 0),
        Hold(SpawnBrushStrokes(crate::commands::StressArea::Visible)),
    ),
    (
        "Stress offscreen (hold)",
        Chord(KEY_H, SHIFT),
        Hold(SpawnBrushStrokes(crate::commands::StressArea::Offscreen)),
    ),
    (
        "Quit",
        Chord(
            KEY_Q,
            if cfg!(target_os = "macos") {
                SUPER
            } else {
                CTRL
            },
        ),
        Press(Quit),
    ),
    (
        "Replay pause/continue",
        Chord(KEY_F5, 0),
        Replay(ReplayCommand::ToggleContinue),
    ),
    (
        "Replay step frame",
        Chord(KEY_F6, 0),
        Replay(ReplayCommand::StepFrame),
    ),
    (
        "Replay step event",
        Chord(KEY_F7, 0),
        Replay(ReplayCommand::StepEvent),
    ),
    (
        "Replay step stroke",
        Chord(KEY_F8, 0),
        Replay(ReplayCommand::StepStroke),
    ),
    (
        "Open selected link or file",
        Chord(KEY_O, CTRL | SHIFT),
        Press(OpenCard),
    ),
    (
        "Open selected link or file (alternate)",
        Chord(KEY_O, SUPER | SHIFT),
        Press(OpenCard),
    ),
    (
        "Reload selected HTML preview",
        Chord(KEY_R, CTRL | SHIFT),
        Press(ReloadHtml),
    ),
    (
        "Reload selected HTML preview (alternate)",
        Chord(KEY_R, SUPER | SHIFT),
        Press(ReloadHtml),
    ),
];
pub const COUNT: usize = DEFAULTS.len();
type Config = HashMap<String, (i32, u8)>;

pub(crate) struct Shortcuts {
    bindings: Vec<Chord>,
    held: HashMap<KeyboardKey, u8>,
    pub capture: Option<usize>,
    pub message: Option<String>,
    path: Option<PathBuf>,
}
impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            bindings: DEFAULTS.iter().map(|row| row.1).collect(),
            held: HashMap::new(),
            capture: None,
            message: None,
            path: None,
        }
    }
}
#[derive(Default)]
pub(crate) struct ShortcutFrame {
    pub pressed: Vec<PressCommand>,
    pub held: Vec<HoldCommand>,
    pub control: bool,
}

fn primary(code: i32) -> Option<KeyboardKey> {
    match code {
        39..=96 | 259 | 261 | 290..=301 => key_from_i32(code),
        _ => None,
    }
}
impl Shortcuts {
    pub fn load() -> Self {
        Self::from_path(crate::preferences::user_file(".draw-app-keys.json"))
    }
    fn from_path(path: Option<PathBuf>) -> Self {
        let mut keys = Self {
            path,
            ..Self::default()
        };
        if let Some(path) = &keys.path {
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok(config) = serde_json::from_slice::<Config>(&bytes) {
                    let mut bindings = keys.bindings.clone();
                    for (i, (name, _, _)) in DEFAULTS.iter().enumerate() {
                        if let Some(&(code, m)) = config.get(*name) {
                            if let Some(key) = primary(code).filter(|_| m < 16) {
                                bindings[i] = Chord(key, m);
                            }
                        }
                    }
                    // A newly introduced default must not invalidate an older
                    // custom keymap that already used its chord.
                    for (i, (name, _, _)) in DEFAULTS.iter().enumerate() {
                        if !config.contains_key(*name)
                            && bindings
                                .iter()
                                .enumerate()
                                .any(|(j, c)| i != j && *c == bindings[i])
                        {
                            bindings[i] = Chord(KEY_NULL, 0);
                        }
                    }
                    if !bindings
                        .iter()
                        .enumerate()
                        .any(|(i, c)| c.0 != KEY_NULL && bindings[..i].contains(c))
                    {
                        keys.bindings = bindings;
                    }
                }
            }
        }
        keys
    }
    fn save(&mut self) {
        let Some(path) = &self.path else { return };
        let config: Config = DEFAULTS
            .iter()
            .zip(&self.bindings)
            .filter(|(_, c)| c.0 != KEY_NULL)
            .map(|((name, _, _), c)| (name.to_string(), (c.0 as i32, c.1)))
            .collect();
        if crate::persistence::atomic_write(path, |out| {
            Ok(serde_json::to_writer_pretty(out, &config)?)
        })
        .is_err()
        {
            self.message = Some("Session only: save failed".into());
        }
    }
    pub fn reset(&mut self) {
        self.bindings = Self::default().bindings;
        self.capture = None;
        self.message = None;
        self.save();
    }
    pub fn row(&self, i: usize) -> (&'static str, String) {
        (DEFAULTS[i].0, self.bindings[i].label())
    }
    fn labels(&self, filter: impl Fn(Action) -> bool) -> String {
        DEFAULTS
            .iter()
            .zip(&self.bindings)
            .filter(|(row, _)| filter(row.2))
            .map(|(_, key)| key.label())
            .collect::<Vec<_>>()
            .join(" / ")
    }
    pub fn press_label(&self, cmd: PressCommand) -> String {
        self.labels(|a| a == Press(cmd))
    }
    pub fn hold_labels(&self, filter: impl Fn(HoldCommand) -> bool) -> String {
        self.labels(|a| matches!(a,Hold(cmd) if filter(cmd)))
    }

    pub fn replay_label(&self, cmd: ReplayCommand) -> String {
        self.labels(|action| action == Replay(cmd))
    }

    pub fn replay_command(
        &self,
        pressed: impl Fn(KeyboardKey) -> bool,
        down: impl Fn(KeyboardKey) -> bool,
    ) -> Option<ReplayCommand> {
        let held = modifiers(&down);
        DEFAULTS
            .iter()
            .zip(&self.bindings)
            .find_map(|((_, _, action), &Chord(key, required))| match action {
                Replay(command) if key != KEY_NULL && held == required && pressed(key) => {
                    Some(*command)
                }
                _ => None,
            })
    }

    pub fn capture_key(&mut self, key: KeyboardKey, down: impl Fn(KeyboardKey) -> bool) {
        let Some(index) = self.capture else { return };
        if key == KEY_ESCAPE {
            self.capture = None;
            self.message = None;
            return;
        }
        if key as i32 >= 340 {
            return;
        }
        if primary(key as i32).is_none() {
            self.message = Some("Use A-Z, digits or F keys".into());
            return;
        }
        let chord = Chord(key, modifiers(&down));
        self.held.insert(key, 255);
        if let Some(other) = self
            .bindings
            .iter()
            .position(|&c| c == chord)
            .filter(|&i| i != index)
        {
            self.message = Some(format!("Used: {}", DEFAULTS[other].0));
            return;
        }
        self.bindings[index] = chord;
        self.capture = None;
        self.message = None;
        self.save();
    }
    // Remember modifiers at the primary edge. A released Ctrl must not turn
    // Ctrl+D into a pan, nor should a captured chord fire its new command.
    pub fn resolve(&mut self, down: impl Fn(KeyboardKey) -> bool) -> ShortcutFrame {
        let m = modifiers(&down);
        let mut frame = ShortcutFrame {
            control: m & CTRL != 0,
            ..Default::default()
        };
        self.held.retain(|&key, _| down(key));
        for ((_, _, action), &Chord(key, required)) in DEFAULTS.iter().zip(&self.bindings) {
            if key == KEY_NULL || m != required || !down(key) {
                continue;
            }
            match action {
                Press(cmd) if !self.held.contains_key(&key) => frame.pressed.push(*cmd),
                Hold(cmd) if self.held.get(&key).is_none_or(|&first| first == m) => {
                    frame.held.push(*cmd)
                }
                _ => {}
            }
        }
        for &Chord(key, _) in &self.bindings {
            if down(key) {
                self.held.entry(key).or_insert(m);
            }
        }
        frame
    }
}

pub(crate) fn get_char_pressed() -> Option<u32> {
    let codepoint = unsafe { raylib::ffi::GetCharPressed() };
    (codepoint != 0).then_some(codepoint as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn either_command_key_can_open_save_and_save_as() {
        for command_key in [KEY_LEFT_SUPER, KEY_RIGHT_SUPER] {
            for (key, shift, expected) in [(KEY_S, false, Save), (KEY_O, false, Load), (KEY_S, true, SaveAs)] {
                let mut shortcuts = Shortcuts::default();
                let down = |k| k == command_key || k == key || (shift && k == KEY_LEFT_SHIFT);
                let frame = shortcuts.resolve(down);
                assert_eq!(frame.pressed, [expected]);
                assert!(frame.held.is_empty());
                assert!(shortcuts.resolve(down).pressed.is_empty());
            }
        }
    }

    #[test]
    fn save_as_neither_saves_twice_nor_pans_when_modifiers_are_released_first() {
        let mut shortcuts = Shortcuts::default();
        let frame =
            shortcuts.resolve(|key| [KEY_S, KEY_RIGHT_CONTROL, KEY_LEFT_ALT].contains(&key));
        assert_eq!(frame.pressed, [SaveAs]);
        assert!(frame.held.is_empty());
        let frame = shortcuts.resolve(|key| key == KEY_S);
        assert!(frame.pressed.is_empty() && frame.held.is_empty());
        shortcuts.resolve(|_| false);
        assert_eq!(
            shortcuts.resolve(|k| k == KEY_S).held,
            [PanCameraVertical(250)]
        );
    }
    #[test]
    fn paste_does_not_toggle_recording_even_after_releasing_its_modifier() {
        let mut keys = Shortcuts::default();
        assert_eq!(
            keys.resolve(|k| [KEY_V, KEY_LEFT_SUPER].contains(&k))
                .pressed,
            [Paste]
        );
        assert!(keys.resolve(|k| k == KEY_V).pressed.is_empty());
        keys.resolve(|_| false);
        assert_eq!(keys.resolve(|k| k == KEY_V).pressed, [ToggleRecording]);
    }
    #[test]
    fn replay_commands_are_configurable_and_are_not_editor_commands() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("keys.json"));
        let mut keys = Shortcuts::from_path(path.clone());
        keys.capture = DEFAULTS
            .iter()
            .position(|row| row.2 == Replay(ReplayCommand::StepFrame));
        keys.capture_key(KEY_F5, |_| false);
        assert_eq!(keys.message.as_deref(), Some("Used: Replay pause/continue"));
        keys.capture_key(KEY_J, |k| k == KEY_LEFT_CONTROL);
        let mut keys = Shortcuts::from_path(path);
        assert_eq!(keys.replay_label(ReplayCommand::StepFrame), "Ctrl+J");
        assert_eq!(
            keys.replay_command(|key| key == KEY_J, |key| key == KEY_LEFT_CONTROL),
            Some(ReplayCommand::StepFrame)
        );
        assert_eq!(keys.replay_command(|key| key == KEY_F6, |_| false), None);
        assert!(keys
            .resolve(|key| [KEY_J, KEY_LEFT_CONTROL].contains(&key))
            .pressed
            .is_empty());
    }

    #[test]
    fn group_and_ungroup_bindings_can_be_changed_and_reloaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("keys.json"));
        let mut keys = Shortcuts::from_path(path.clone());
        for (command, key) in [(GroupSelection, KEY_J), (UngroupSelection, KEY_I)] {
            keys.capture = DEFAULTS.iter().position(|row| row.2 == Press(command));
            keys.capture_key(key, |k| [key, KEY_LEFT_CONTROL].contains(&k));
        }
        let mut keys = Shortcuts::from_path(path);
        assert_eq!(
            keys.resolve(|k| [KEY_LEFT_CONTROL, KEY_J].contains(&k))
                .pressed,
            [GroupSelection]
        );
        keys.resolve(|_| false);
        assert_eq!(
            keys.resolve(|k| [KEY_LEFT_CONTROL, KEY_I].contains(&k))
                .pressed,
            [UngroupSelection]
        );
    }

    #[test]
    fn custom_hold_key_survives_restart_and_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = Some(dir.path().join("keys.json"));
        let mut keys = Shortcuts::from_path(path.clone());
        keys.capture = DEFAULTS
            .iter()
            .position(|row| row.2 == Hold(PanCameraVertical(-250)));
        let down = |k| [KEY_LEFT_SHIFT, KEY_LEFT_CONTROL, KEY_J].contains(&k);
        keys.capture_key(KEY_J, down);
        let mut keys = Shortcuts::from_path(path.clone());
        for _ in 0..2 {
            assert_eq!(keys.resolve(down).held, [PanCameraVertical(-250)]);
        }
        keys.reset();
        assert_eq!(
            Shortcuts::from_path(path).bindings,
            Shortcuts::default().bindings
        );
    }
    #[test]
    fn existing_custom_ctrl_d_wins_over_the_new_duplicate_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.json");
        std::fs::write(&path, r#"{"Write or edit text":[68,1]}"#).unwrap();
        let mut keys = Shortcuts::from_path(Some(path));
        assert_eq!(
            keys.resolve(|k| [KEY_LEFT_CONTROL, KEY_D].contains(&k))
                .pressed,
            [UseTextTool]
        );
        keys.resolve(|_| false);
        assert_eq!(
            keys.resolve(|k| [KEY_RIGHT_SUPER, KEY_D].contains(&k))
                .pressed,
            [DuplicateSelection]
        );
    }

    #[test]
    fn capture_refuses_collisions_and_latches_chords() {
        let mut keys = Shortcuts {
            capture: Some(0),
            ..Default::default()
        };
        keys.capture_key(KEY_T, |_| false);
        assert!(keys.message.is_some());
        let down = |k| [KEY_D, KEY_LEFT_CONTROL, KEY_LEFT_SHIFT].contains(&k);
        keys.capture_key(KEY_D, down);
        assert!(keys.resolve(down).pressed.is_empty());
        keys.resolve(|_| false);
        assert_eq!(
            keys.resolve(down).pressed,
            [ChangeBrushType(BrushType::Drawing)]
        );
        assert!(keys.resolve(|k| k == KEY_D).held.is_empty());
    }
}
