use std::borrow::Cow;
use std::cmp;
use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;

use arboard::{Clipboard, ImageData};
use image::{DynamicImage, ImageFormat, RgbaImage};

use log::{debug, error, info};
use raylib::automation::{AutomationEvent, AutomationEventList};
use raylib::color::Color;
use raylib::{consts::KeyboardKey, RaylibHandle};

use crate::canvas::Paste;
use crate::document::{Point, Renderable, Stroke, Thing};
use crate::persistence::{self, save, save_with_file_picker};
use crate::replay::{load_replay, play_replay};
use crate::state::{Brush, BrushType, Mode, State, Tool};

const RECORDING_OUTPUT_PATH: &str = "recording.rae";

type CameraZoomPercentageDiff = i32;
type DiffPerSecond = i32;

#[derive(Debug, PartialEq, Eq, Hash)]
pub(crate) enum HoldCommand {
    CameraZoom(CameraZoomPercentageDiff),
    PanCameraHorizontal(DiffPerSecond),
    PanCameraVertical(DiffPerSecond),
    ChangeBrushSize(DiffPerSecond),
    ChangeTextSize(DiffPerSecond),
    SpawnBrushStrokes,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy)]
pub(crate) enum PressCommand {
    Undo,
    Redo,
    UseTextTool,
    ToggleDebugging,
    Save,
    SaveAs,
    Load,
    ChangeBrushType(BrushType),
    PickBackgroundColor,
    ToggleKeymapWindow,
    UseColorPicker,
    ToggleRecording,
    LoadAndPlayRecordedInputs,
    UseSelectionPicker,
    RecordLocation,
}

type KeyboardKeyCombo = Vec<KeyboardKey>;
type PressKeyMappings = Vec<(KeyboardKeyCombo, PressCommand)>;
type HoldKeyMappings = Vec<(KeyboardKey, HoldCommand)>;

pub(crate) struct Keymap {
    pub on_press: PressKeyMappings,
    pub on_hold: HoldKeyMappings,
}

pub(crate) fn default_keymap() -> Keymap {
    let on_press = PressKeyMappings::from([
        (vec![KeyboardKey::KEY_M], PressCommand::ToggleDebugging),
        (
            vec![KeyboardKey::KEY_S, KeyboardKey::KEY_LEFT_CONTROL],
            PressCommand::Save,
        ),
        (
            vec![
                KeyboardKey::KEY_S,
                KeyboardKey::KEY_LEFT_CONTROL,
                KeyboardKey::KEY_LEFT_ALT,
            ],
            PressCommand::SaveAs,
        ),
        (
            vec![KeyboardKey::KEY_O, KeyboardKey::KEY_LEFT_CONTROL],
            PressCommand::Load,
        ),
        (vec![KeyboardKey::KEY_Z], PressCommand::Undo),
        (vec![KeyboardKey::KEY_R], PressCommand::Redo),
        (
            vec![KeyboardKey::KEY_E],
            PressCommand::ChangeBrushType(BrushType::Deleting),
        ),
        (
            vec![KeyboardKey::KEY_Q],
            PressCommand::ChangeBrushType(BrushType::Drawing),
        ),
        (vec![KeyboardKey::KEY_T], PressCommand::UseTextTool),
        (vec![KeyboardKey::KEY_B], PressCommand::PickBackgroundColor),
        (
            vec![KeyboardKey::KEY_SLASH],
            PressCommand::ToggleKeymapWindow,
        ),
        (vec![KeyboardKey::KEY_C], PressCommand::UseColorPicker),
        (vec![KeyboardKey::KEY_V], PressCommand::ToggleRecording),
        (
            vec![KeyboardKey::KEY_APOSTROPHE],
            PressCommand::LoadAndPlayRecordedInputs,
        ),
        (vec![KeyboardKey::KEY_G], PressCommand::UseSelectionPicker),
        (vec![KeyboardKey::KEY_U], PressCommand::RecordLocation),
    ]);
    let on_hold = HoldKeyMappings::from([
        (KeyboardKey::KEY_A, HoldCommand::PanCameraHorizontal(-250)),
        (KeyboardKey::KEY_D, HoldCommand::PanCameraHorizontal(250)),
        (KeyboardKey::KEY_S, HoldCommand::PanCameraVertical(250)),
        (KeyboardKey::KEY_W, HoldCommand::PanCameraVertical(-250)),
        (KeyboardKey::KEY_L, HoldCommand::CameraZoom(-5)),
        (KeyboardKey::KEY_K, HoldCommand::CameraZoom(5)),
        (
            KeyboardKey::KEY_LEFT_BRACKET,
            HoldCommand::ChangeBrushSize(-50),
        ),
        (
            KeyboardKey::KEY_RIGHT_BRACKET,
            HoldCommand::ChangeBrushSize(50),
        ),
        (
            KeyboardKey::KEY_LEFT_BRACKET,
            HoldCommand::ChangeTextSize(-50),
        ),
        (
            KeyboardKey::KEY_RIGHT_BRACKET,
            HoldCommand::ChangeTextSize(50),
        ),
        (KeyboardKey::KEY_H, HoldCommand::SpawnBrushStrokes),
    ]);

    return Keymap { on_press, on_hold };
}

pub fn process_key_down_events(
    keymap: &Keymap,
    screen_width: i32,
    screen_height: i32,
    rl: &mut RaylibHandle,
    brush: &mut Brush,
    state: &mut State,
    delta_time: f32,
) {
    for (key, command) in keymap.on_hold.iter() {
        if rl.is_key_down(*key) {
            use HoldCommand::*;
            match command {
                CameraZoom(percentage_diff) => {
                    // NOTE: There will be rounding errors here, but we can format the zoom
                    // string
                    state.camera.zoom += *percentage_diff as f32 / 100.0;
                }
                PanCameraHorizontal(diff_per_sec) => {
                    state.camera.target.x += *diff_per_sec as f32 * delta_time;
                }
                PanCameraVertical(diff_per_sec) => {
                    state.camera.target.y += *diff_per_sec as f32 * delta_time;
                }
                // TODO: Changing brush size mid stroke doesn't affect the stroke. Is this the
                // behaviour we want?
                ChangeBrushSize(size_diff_per_sec) => {
                    if state.mode == Mode::UsingTool(Tool::Brush) {
                        brush.brush_size += *size_diff_per_sec as f32 * delta_time
                    }
                }
                SpawnBrushStrokes => {
                    // Create bunch of strokes with random coords in screen space for benchmark testing
                    // @SPEEDUP Allow passed in number of points to allocate to new Stroke

                    for _ in 0..50 {
                        let initial_x: i32 = rl.get_random_value(0..screen_width);
                        let initial_y: i32 = rl.get_random_value(0..screen_height);
                        let generated_points: Vec<Point> = (1..10)
                            .map(|n| Point {
                                x: (initial_x + n) as f32,
                                y: (initial_y + n) as f32,
                            })
                            .collect();

                        let mut generated_stroke = Stroke::new(Color::SKYBLUE, 10.0);
                        generated_stroke.points = generated_points;

                        let thing = Thing {
                            kind: Renderable::Stroke(generated_stroke),
                        };
                        state.add_thing_with_undo(thing);
                    }
                }
                ChangeTextSize(size_diff_per_sec) => {
                    if state.mode == Mode::UsingTool(Tool::Text) {
                        let diff_to_apply =
                            cmp::max((*size_diff_per_sec as f32 * delta_time) as u32, 1);
                        if *size_diff_per_sec > 0 {
                            state.text_size.0 = state.text_size.0.saturating_add(diff_to_apply);
                        } else {
                            state.text_size.0 = state.text_size.0.saturating_sub(diff_to_apply);
                        }
                    }
                }
            }
        }
    }
}

pub fn process_key_pressed_events(
    keymap: &Keymap,
    debugging: &mut bool,
    rl: &mut RaylibHandle,
    brush: &mut Brush,
    state: &mut State,
    processed_commands: &mut HashMap<PressCommand, bool>,
    automation_events_list: &mut AutomationEventList,
    automation_events: &mut Vec<AutomationEvent>,
) -> bool {
    let mut toggle_help = false;
    for (keys, command) in keymap.on_press.iter() {
        let mut all_keys_pressed = true;

        for key in keys {
            if !rl.is_key_down(*key) {
                all_keys_pressed = false;

                processed_commands
                    .entry(*command)
                    .and_modify(|processed| *processed = false);

                break;
            }
        }

        let command_already_processed = processed_commands.get(command).unwrap_or(&false);

        if all_keys_pressed && !command_already_processed {
            processed_commands
                .entry(*command)
                .and_modify(|processed| *processed = true);

            if *command == PressCommand::ToggleKeymapWindow {
                toggle_help = true;
            } else {
                execute_press_command(
                    *command,
                    debugging,
                    rl,
                    brush,
                    state,
                    automation_events_list,
                    automation_events,
                );
            }
        }
    }
    toggle_help
}

pub(crate) fn execute_press_command(
    command: PressCommand,
    debugging: &mut bool,
    rl: &mut RaylibHandle,
    brush: &mut Brush,
    state: &mut State,
    automation_events_list: &mut AutomationEventList,
    automation_events: &mut Vec<AutomationEvent>,
) {
    use PressCommand::*;
    match command {
        ToggleDebugging => *debugging = !*debugging,
        Save => {
            if let Some(current_path) = state.output_path.clone() {
                if let Err(err) = save(state, &current_path) {
                    eprintln!(
                        "Could not save {}. Error: {}",
                        current_path.to_string_lossy(),
                        err
                    )
                }
            } else {
                save_with_file_picker(state);
            }
        }
        SaveAs => {
            save_with_file_picker(state);
        }
        Load => {
            persistence::load_with_file_picker(state);
        }
        Undo => {
            state.undo();
        }
        Redo => {
            state.redo();
        }
        // TODO(reece): Want to check if a brush stroke is already happening? Could just cut
        // the working stroke off when changing brush type
        ChangeBrushType(new_type) => {
            state.mode = Mode::UsingTool(Tool::Brush);
            brush.brush_type = new_type;
        }
        UseTextTool => {
            state.mode = Mode::UsingTool(Tool::Text);
            // TODO: Exit text mode without 'saving'
        }
        PickBackgroundColor => {
            state.mode = Mode::PickingBackgroundColor;
        }
        UseColorPicker => {
            state.mode = Mode::UsingTool(Tool::ColorPicker);
        }
        UseSelectionPicker => {
            state.mode = Mode::UsingTool(Tool::Selection);
        }
        RecordLocation => state.locations.push(state.camera.target),
        ToggleKeymapWindow => {}
        ToggleRecording => {
            if state.is_playing_inputs {
                // Don't want to start recording because we replayed the toggle recording
                // input :)
            } else {
                if state.is_recording_inputs {
                    rl.stop_automation_event_recording();
                    state.is_recording_inputs = false;
                    if automation_events_list.export(RECORDING_OUTPUT_PATH) {
                        // TODO: Really need a way to easily put info messages in the UI
                        println!("Recording saved to {}", RECORDING_OUTPUT_PATH);
                    } else {
                        eprintln!("Couldn't save recording file to {}: Don't have any more info than that I'm afraid :/", RECORDING_OUTPUT_PATH);
                    }
                } else {
                    state.is_recording_inputs = true;
                    rl.set_automation_event_base_frame(0);
                    rl.start_automation_event_recording();
                }
            }
        }
        LoadAndPlayRecordedInputs => {
            if state.is_recording_inputs {
                info!("Not loading inputs as we're currently recording");
            } else {
                let default_recording_path = Path::new(RECORDING_OUTPUT_PATH);
                match load_replay(
                    default_recording_path,
                    rl,
                    automation_events_list,
                    automation_events,
                ) {
                    Some(_) => play_replay(state),
                    None => error!("Error loading replay"),
                }
            }
        }
    }
}

/// A key press and a char press are treated differently in Raylib it looks like.
/// Key presses are always uppercase (i.e 'a' will be KEY_A, so will 'A').
/// Char presses are the individual characters that have been pressed, so can differentiate between
/// uppercase and lowercase (same with symbols)
pub fn get_char_pressed() -> Option<u32> {
    let char_pressed = unsafe { raylib::ffi::GetCharPressed() };

    if char_pressed == 0 {
        return None;
    }

    return Some(char_pressed as u32);
}

enum SavedClipboardContents {
    Image {
        width: usize,
        height: usize,
        bytes: Vec<u8>,
    },
    Text(String),
    Empty,
}

/// Keeps deterministic clipboard setup scoped to a replay test and restores the user's clipboard
/// once the application exits.
pub struct TestClipboardGuard {
    clipboard: Clipboard,
    previous: SavedClipboardContents,
}

impl Drop for TestClipboardGuard {
    fn drop(&mut self) {
        let result = match &self.previous {
            SavedClipboardContents::Image {
                width,
                height,
                bytes,
            } => self.clipboard.set_image(ImageData {
                width: *width,
                height: *height,
                bytes: Cow::Borrowed(bytes),
            }),
            SavedClipboardContents::Text(text) => self.clipboard.set_text(text),
            SavedClipboardContents::Empty => self.clipboard.clear(),
        };
        if let Err(error) = result {
            error!("Could not restore clipboard after replay test: {error}");
        }
    }
}

fn test_clipboard_guard() -> Result<TestClipboardGuard, String> {
    let mut clipboard = Clipboard::new().map_err(|error| error.to_string())?;
    let previous = match clipboard.get_image() {
        Ok(image) => SavedClipboardContents::Image {
            width: image.width,
            height: image.height,
            bytes: image.bytes.into_owned(),
        },
        Err(_) => match clipboard.get_text() {
            Ok(text) => SavedClipboardContents::Text(text),
            Err(_) => SavedClipboardContents::Empty,
        },
    };
    Ok(TestClipboardGuard {
        clipboard,
        previous,
    })
}

pub fn set_clipboard_image_for_test(path: &Path) -> Result<TestClipboardGuard, String> {
    let mut guard = test_clipboard_guard()?;
    let image = image::ImageReader::open(path)
        .map_err(|error| error.to_string())?
        .decode()
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let (width, height) = image.dimensions();
    guard
        .clipboard
        .set_image(ImageData {
            width: width as usize,
            height: height as usize,
            bytes: Cow::Owned(image.into_raw()),
        })
        .map_err(|error| error.to_string())?;

    Ok(guard)
}

pub fn set_clipboard_text_for_test(path: &Path) -> Result<TestClipboardGuard, String> {
    let mut guard = test_clipboard_guard()?;
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    guard
        .clipboard
        .set_text(text)
        .map_err(|error| error.to_string())?;
    Ok(guard)
}

pub(crate) fn read_clipboard(text_only: bool) -> Option<Paste> {
    let mut clipboard = match Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(err) => {
            error!("Could not open clipboard: {err}");
            return None;
        }
    };

    if !text_only {
        if let Ok(image) = clipboard.get_image() {
            let width = image.width as u32;
            let height = image.height as u32;
            let Some(rgba) = RgbaImage::from_raw(width, height, image.bytes.into_owned()) else {
                error!("Clipboard returned invalid RGBA image data");
                return None;
            };
            let mut png_data = Vec::new();
            if let Err(err) = DynamicImage::ImageRgba8(rgba)
                .write_to(&mut Cursor::new(&mut png_data), ImageFormat::Png)
            {
                error!("Could not encode clipboard image: {err}");
                return None;
            }

            return Some(Paste::Image {
                width,
                height,
                png_data,
            });
        }
    }

    match clipboard.get_text() {
        Ok(content) => Some(Paste::Text(content)),
        Err(err) => {
            debug!("Could not read clipboard text: {err}");
            None
        }
    }
}
