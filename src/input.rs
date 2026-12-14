use std::collections::HashSet;

use raylib::consts::KeyboardKey::{self, *};

use crate::{
    commands::{HoldCommand, PressCommand},
    state::BrushType,
};

const CTRL: u8 = 1;
const ALT: u8 = 2;
const SUPER: u8 = 4;
const SHIFT: u8 = 8;

const PRESS: &[(KeyboardKey, u8, PressCommand)] = {
    use PressCommand::*;
    &[
        (KEY_M, 0, ToggleDebugging),
        (KEY_S, CTRL, Save),
        (KEY_S, CTRL | ALT, SaveAs),
        (KEY_O, CTRL, Load),
        (KEY_Z, 0, Undo),
        (KEY_R, 0, Redo),
        (KEY_E, 0, ChangeBrushType(BrushType::Deleting)),
        (KEY_Q, 0, ChangeBrushType(BrushType::Drawing)),
        (KEY_F, 0, CycleShape),
        (KEY_T, 0, UseTextTool),
        (KEY_B, 0, PickBackgroundColor),
        (KEY_SLASH, 0, ToggleKeymapWindow),
        (KEY_C, 0, UseColorPicker),
        (KEY_V, 0, ToggleRecording),
        (KEY_V, CTRL, Paste),
        (KEY_V, SUPER, Paste),
        (KEY_APOSTROPHE, 0, LoadAndPlayRecordedInputs),
        (KEY_G, 0, UseSelectionPicker),
        (KEY_U, 0, RecordLocation),
        (KEY_F2, 0, ToggleClean),
        (KEY_F3, 0, ToggleLocations),
        (KEY_F4, 0, ToggleDock),
        (KEY_F9, 0, CycleUiScale),
        (KEY_F10, 0, ResetChrome),
    ]
};

const HOLD: &[(KeyboardKey, HoldCommand)] = {
    use HoldCommand::*;
    &[
        (KEY_W, PanCameraVertical(-250)),
        (KEY_A, PanCameraHorizontal(-250)),
        (KEY_S, PanCameraVertical(250)),
        (KEY_D, PanCameraHorizontal(250)),
        (KEY_K, CameraZoom(5)),
        (KEY_L, CameraZoom(-5)),
        (KEY_LEFT_BRACKET, ChangeToolSize(-50)),
        (KEY_RIGHT_BRACKET, ChangeToolSize(50)),
        (KEY_H, SpawnBrushStrokes),
    ]
};

#[derive(Default)]
pub(crate) struct Shortcuts {
    held_primary: HashSet<KeyboardKey>,
    chord_keys: HashSet<KeyboardKey>,
}

#[derive(Default)]
pub(crate) struct ShortcutFrame {
    pub pressed: Vec<PressCommand>,
    pub held: Vec<HoldCommand>,
    pub control: bool,
}

impl Shortcuts {
    /// Match exact modifiers, and latch the primary key until release. Releasing
    /// a modifier first must not fire the plain binding or begin panning.
    pub(crate) fn resolve(&mut self, down: impl Fn(KeyboardKey) -> bool) -> ShortcutFrame {
        let modifier = |left, right, bit| if down(left) || down(right) { bit } else { 0 };
        let modifiers = modifier(KEY_LEFT_CONTROL, KEY_RIGHT_CONTROL, CTRL)
            | modifier(KEY_LEFT_ALT, KEY_RIGHT_ALT, ALT)
            | modifier(KEY_LEFT_SUPER, KEY_RIGHT_SUPER, SUPER)
            | modifier(KEY_LEFT_SHIFT, KEY_RIGHT_SHIFT, SHIFT);
        let mut frame = ShortcutFrame {
            control: modifiers & CTRL != 0,
            ..ShortcutFrame::default()
        };
        self.held_primary.retain(|key| down(*key));
        for &(key, required, command) in PRESS {
            if modifiers == required && down(key) && !self.held_primary.contains(&key) {
                frame.pressed.push(command);
            }
        }
        if modifiers == 0 {
            for &(key, command) in HOLD {
                // Unmodified held keys are allowed, except keys first observed
                // as part of a modified chord (until their primary is released).
                if down(key) && !self.chord_keys.contains(&key) {
                    frame.held.push(command);
                }
            }
        }
        self.chord_keys.retain(|key| down(*key));
        if modifiers != 0 {
            self.chord_keys
                .extend(HOLD.iter().map(|&(key, _)| key).filter(|&key| down(key)));
        }
        self.held_primary.extend(
            PRESS
                .iter()
                .map(|&(key, _, _)| key)
                .filter(|&key| down(key)),
        );
        frame
    }
}

fn key_label(key: KeyboardKey) -> String {
    match key {
        KEY_SLASH => "/".into(),
        KEY_APOSTROPHE => "'".into(),
        KEY_LEFT_BRACKET => "[".into(),
        KEY_RIGHT_BRACKET => "]".into(),
        _ => format!("{key:?}").trim_start_matches("KEY_").into(),
    }
}

pub(crate) fn press_label(command: PressCommand) -> String {
    PRESS
        .iter()
        .filter(|entry| entry.2 == command)
        .map(|&(key, modifiers, _)| {
            let mut label = String::new();
            for (bit, prefix) in [
                (CTRL, "Ctrl+"),
                (ALT, "Alt+"),
                (SUPER, "Cmd+"),
                (SHIFT, "Shift+"),
            ] {
                if modifiers & bit != 0 {
                    label.push_str(prefix);
                }
            }
            label.push_str(&key_label(key));
            label
        })
        .collect::<Vec<_>>()
        .join(" / ")
}

pub(crate) fn hold_labels(matches: impl Fn(HoldCommand) -> bool, separator: &str) -> String {
    HOLD.iter()
        .filter(|entry| matches(entry.1))
        .map(|&(key, _)| key_label(key))
        .collect::<Vec<_>>()
        .join(separator)
}

pub(crate) fn get_char_pressed() -> Option<u32> {
    let codepoint = unsafe { raylib::ffi::GetCharPressed() };
    (codepoint != 0).then_some(codepoint as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_as_neither_saves_twice_nor_pans_when_modifiers_are_released_first() {
        let mut shortcuts = Shortcuts::default();
        let frame =
            shortcuts.resolve(|key| [KEY_S, KEY_RIGHT_CONTROL, KEY_LEFT_ALT].contains(&key));
        assert_eq!(frame.pressed, [PressCommand::SaveAs]);
        assert!(frame.held.is_empty());
        let frame = shortcuts.resolve(|key| key == KEY_S);
        assert!(frame.pressed.is_empty());
        assert!(frame.held.is_empty());
        shortcuts.resolve(|_| false);
        assert_eq!(
            shortcuts.resolve(|key| key == KEY_S).held,
            [HoldCommand::PanCameraVertical(250)]
        );
    }

    #[test]
    fn paste_does_not_toggle_recording_even_after_releasing_its_modifier() {
        let mut shortcuts = Shortcuts::default();
        assert_eq!(
            shortcuts
                .resolve(|key| [KEY_V, KEY_LEFT_SUPER].contains(&key))
                .pressed,
            [PressCommand::Paste]
        );
        assert!(shortcuts.resolve(|key| key == KEY_V).pressed.is_empty());
        shortcuts.resolve(|_| false);
        assert_eq!(
            shortcuts.resolve(|key| key == KEY_V).pressed,
            [PressCommand::ToggleRecording]
        );
    }
}
