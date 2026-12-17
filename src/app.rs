use crate::autosave::{Autosave, Launch, Status as SaveStatus};
use crate::canvas::{Canvas, CanvasPointer, TextInput};
use crate::clipboard::{BoardClipboard, ClipboardItems};
use crate::commands::{CommandQueue, Effect, PressCommand};
use crate::geometry::{rrect, rvec2, Camera2D};
use crate::gui::{
    draw_color_dropper_icon, draw_color_dropper_preview, draw_color_picker, gui_button,
    lock_widgets, style_widgets, surface,
    GuiColorPickerInfo, SECONDARY, TEXT,
};
use crate::replay::{
    debug_replay_after_frame, load_replay, play_replay, replay_inputs, RecordedInput,
    ReplayCommand, ReplayDebugger,
};
use crate::whiteboard_ui::{Layout, LiveBoardIndicator, UiAction, WhiteboardUi};
use crate::{
    input::{get_char_pressed, Shortcuts},
    persistence,
};
use log::error;
use raylib::{
    automation::AutomationEvent,
    prelude::{Vector2, *},
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::diagnostics::{FrameInfo, Monitor, ReplayTrace};
use crate::document::{Point, Renderable, Stroke, Text, TextSize, Thing};
use crate::navigation::Navigation;
use crate::render::{
    CanvasRenderer, CanvasView, HistoryPreview, measure_canvas_text, sample_canvas_pixel,
};
use crate::state::{Brush, BrushType, Mode, State, Tool};

const RECORDING_OUTPUT_PATH: &str = "recording.rae";

struct AutomationBinding;

impl Drop for AutomationBinding {
    fn drop(&mut self) {
        // Raylib may outlive this runtime. Stop borrowing the list before it drops.
        unsafe { raylib::ffi::SetAutomationEventList(std::ptr::null_mut()) };
    }
}

#[derive(Debug)]
pub struct TestSettings {
    pub save_after_replay: bool,
    pub save_path: Option<PathBuf>,
    pub snapshot_path: Option<PathBuf>,
    pub debug_replay: bool,
    pub pause_at_frame: Option<usize>,
    pub trace_path: Option<PathBuf>,
    pub quit_after_replay: bool,
    pub background: bool,
}

#[derive(Default)]
struct DebugTools {
    monitor: Option<Monitor>,
    bounds: bool,
}
impl DebugTools {
    fn toggle_monitor(&mut self) {
        self.monitor = self.monitor.is_none().then(Monitor::default);
    }
}

#[derive(Default)]
pub(crate) enum Startup {
    #[default]
    Standard,
    Board(Launch),
    Reload(crate::dev_reload::DevReload),
}

const REPLAY_FPS: u32 = 60;
const IDLE_AFTER: Duration = Duration::from_millis(250);

// Raylib uses zero for uncapped. Keep frame-indexed recordings and playback
// at the same cadence regardless of the display or recent pointer activity.
fn frame_limit(background: bool, fixed_clock: bool, active: bool, preview: bool) -> u32 {
    if background || (active && !fixed_clock) {
        0
    } else if preview && !fixed_clock {
        120
    } else {
        REPLAY_FPS
    }
}

#[test]
fn interactive_frames_are_uncapped_without_speeding_up_recordings() {
    assert_eq!(frame_limit(false, false, true, false), 0);
    assert_eq!(frame_limit(false, false, true, true), 0);
    assert_eq!(frame_limit(false, true, true, true), 60);
    assert_eq!(frame_limit(true, true, false, false), 0);
    assert_eq!(frame_limit(false, false, false, true), 120);
    assert_eq!(frame_limit(false, false, false, false), 60);
}

pub fn run(
    window: &mut crate::desktop::DesktopWindow,
    replay_path: Option<PathBuf>,
    test_options: Option<TestSettings>,
    clipboard: BoardClipboard,
    live_board: Option<crate::live_board::LiveBoard>,
    startup: Startup,
) -> bool {
    let (rl, thread) = window.context();
    run_in_context(
        rl,
        thread,
        replay_path,
        test_options,
        clipboard,
        live_board,
        startup,
    )
}

pub(crate) fn run_in_context(
    rl: &mut RaylibHandle,
    rl_thread: &RaylibThread,
    replay_path: Option<PathBuf>,
    test_options: Option<TestSettings>,
    mut clipboard: BoardClipboard,
    mut live_board: Option<crate::live_board::LiveBoard>,
    startup: Startup,
) -> bool {
    let (mut dev_reload, launch) = match startup {
        Startup::Standard => (None, None),
        Startup::Board(launch) => (None, Some(launch)),
        Startup::Reload(reload) => (Some(reload), None),
    };
    let background = test_options
        .as_ref()
        .is_some_and(|options| options.background);
    let mut tools = DebugTools::default();
    let normal_session = replay_path.is_none() && test_options.is_none();
    let live_board_indicator = |sharing| {
        if !normal_session || !cfg!(any(unix, windows)) {
            LiveBoardIndicator::Hidden
        } else if sharing {
            LiveBoardIndicator::On
        } else {
            LiveBoardIndicator::Off
        }
    };
    let mut commands = CommandQueue::default();
    let mut notice = crate::gui::Notice::default();

    let mut screen_width = rl.get_screen_width();
    let mut screen_height = rl.get_screen_height();
    // Replays use only recorded input and can run unattended.
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let native_menu = if normal_session {
        crate::menus::RuntimeMenu::install(rl, dev_reload.as_ref())
    } else {
        None
    };
    let load_font = |rl: &mut RaylibHandle, data: &[u8], name, size| {
        let face = ttf_parser::Face::parse(data, 0).expect("bundled font is valid");
        let mut codepoints = Vec::new();
        for table in face.tables().cmap.expect("bundled font cmap").subtables {
            if table.is_unicode() {
                table.codepoints(|cp| {
                    if let Some(ch) = char::from_u32(cp).filter(|ch| !ch.is_control()) {
                        if face.glyph_index(ch).is_some() {
                            codepoints.push(ch);
                        }
                    }
                });
            }
        }
        codepoints.sort_unstable();
        codepoints.dedup();
        let codepoints: String = codepoints.into_iter().collect();
        let font = rl
            .load_font_from_memory(rl_thread, ".ttf", data, size, Some(&codepoints))
            .unwrap_or_else(|error| panic!("Could not load {name}: {error}"));
        font.texture()
            .set_texture_filter(rl_thread, TextureFilter::TEXTURE_FILTER_BILINEAR);
        font
    };
    // Rasterize for the framebuffer; chrome still uses logical sizes for layout and drawing.
    let ui_atlas_size = |rl: &RaylibHandle| {
        (15. * crate::desktop::framebuffer_scale(rl)).round().max(15.) as i32
    };
    let sans = include_bytes!("../assets/ibm-plex-sans-regular.ttf");
    let mut ui_pixels = ui_atlas_size(rl);
    let mut ui_font = load_font(rl, sans, "Plex Sans UI", ui_pixels);
    let plex_sans = load_font(rl, sans, "Plex Sans", 48);
    let plex_serif = load_font(
        rl,
        include_bytes!("../assets/ibm-plex-serif-regular.ttf"),
        "Plex Serif",
        48,
    );
    let plex_mono = load_font(
        rl,
        include_bytes!("../assets/ibm-plex-mono-regular.ttf"),
        "Plex Mono",
        48,
    );
    let [plex_bold, plex_italic, plex_bold_italic] = [
        (&include_bytes!("../assets/ibm-plex-sans-bold.ttf")[..], "Plex Sans Bold"),
        (&include_bytes!("../assets/ibm-plex-sans-italic.ttf")[..], "Plex Sans Italic"),
        (&include_bytes!("../assets/ibm-plex-sans-bold-italic.ttf")[..], "Plex Sans Bold Italic"),
    ].map(|(data, name)| load_font(rl, data, name, 48));
    let emoji = load_font(rl, crate::gui::text::EMOJI_FONT, "Noto Emoji", 48);
    style_widgets(rl, &ui_font);

    let mut replay_debugger = test_options
        .as_ref()
        .filter(|options| options.debug_replay)
        .map(|options| {
            let mut debugger = ReplayDebugger::new();
            if let Some(frame) = options.pause_at_frame {
                debugger.run_to(frame);
            } else if background {
                debugger.toggle_continue();
            }
            debugger
        });

    let replay_keys = replay_debugger.as_ref().filter(|_| !background).map(|_| {
        if test_options
            .as_ref()
            .is_some_and(|options| options.quit_after_replay)
        {
            Shortcuts::default()
        } else {
            Shortcuts::load()
        }
    });

    let mut automation_events_list = rl.load_automation_event_list(None);
    rl.set_automation_event_list(&mut automation_events_list);
    let _automation_binding = AutomationBinding;
    let mut automation_events = automation_events_list.events();

    let color_picker_scaling_factor = 4; // TODO: Make other GUI things scalable.
                                         // TODO: Configurable scaling

    let color_dropper_icon_bytes = include_bytes!("../assets/color-dropper.png").to_vec();
    let color_dropper_icon_image = Image::load_image_from_mem(".png", &color_dropper_icon_bytes)
        .expect("Couldn't create color dropper icon from packaged color dropper image");
    let color_dropper_icon = rl
        .load_texture_from_image(rl_thread, &color_dropper_icon_image)
        .expect("Couldn't find color dropper icon file");
    let color_dropper_width = color_dropper_icon.width(); // REFACTOR: Will want something similar
                                                          // for other tool icons
    let color_dropper_height = color_dropper_icon.height();
    let color_dropper_scaled_width = color_dropper_width * color_picker_scaling_factor;
    let color_dropper_scaled_height = color_dropper_height * color_picker_scaling_factor;
    let color_dropper_source_rect = rrect(0, 0, color_dropper_width, color_dropper_height);

    let seconds_per_frame = 1.0 / REPLAY_FPS as f32;
    let duration_per_frame = Duration::from_secs_f32(seconds_per_frame);
    let mut last_limit = None;

    let camera = Camera2D {
        offset: rvec2(screen_width / 2, screen_height / 2),
        target: rvec2(0, 0),
        rotation: 0.0,
        zoom: 1.0,
    };

    let initial_brush_size = 10.0;

    let mut brush = Brush {
        brush_type: BrushType::Drawing,
        brush_size: initial_brush_size,
    };

    let mut state = State {
        camera,
        ..State::default()
    };

    state.drawing.mark_saved();
    let project = launch.and_then(|launch| {
        launch.install(&mut state).unwrap_or_else(|error| {
            eprintln!("Could not open board: {error}");
            std::process::exit(1);
        })
    });
    let mut autosave =
        (normal_session && dev_reload.is_none()).then(|| Autosave::new(project, &state));
    if let Some(reload) = &mut dev_reload {
        reload.restore(&mut state, &mut brush);
    }
    let mut ui = if normal_session {
        WhiteboardUi::load_preferences()
    } else {
        WhiteboardUi::default()
    };
    let mut replay_input = RecordedInput::default();

    if let Some(replay_path) = replay_path {
        if let Some(()) = load_replay(
            &replay_path,
            rl,
            &mut automation_events_list,
            &mut automation_events,
        ) {
            if background {
                crate::replay::validate_background_events(&automation_events)
                    .unwrap_or_else(|err| panic!("{}: {err}", replay_path.display()));
            }
            play_replay(&mut state);
            if replay_debugger.is_none() {
                replay_input.restore_for_playback();
            }
        } else if test_options.is_some() {
            panic!("Could not load replay {}", replay_path.display());
        } else {
            error!("Could not load replay")
        }
    }
    let mut trace = test_options
        .as_ref()
        .and_then(|options| options.trace_path.as_deref())
        .map(|path| {
            ReplayTrace::create(path)
                .unwrap_or_else(|e| panic!("Could not create trace {}: {e}", path.display()))
        });

    let mut navigation = Navigation::from_camera(&state.camera);
    let mut canvas = Canvas::default();
    let mut renderer = CanvasRenderer::default();
    let mut history_preview = HistoryPreview::default();
    let mut media = crate::media::Media::default();
    let mut workspace = crate::workspace::Workspace::default();
    let mut dismissing_panel = false;
    let mut preview_borderless = false;
    let mut last_mouse_pos = if replay_debugger.is_some() || background {
        state.mouse_pos
    } else {
        rl.get_mouse_position()
    };

    let mut color_picker_info: Option<GuiColorPickerInfo> = None;
    let mut background_picker: Option<GuiColorPickerInfo> = None;
    let mut background_before = None;
    let mut selection_color: Option<SelectionColor> = None;

    let font = crate::render::CanvasFonts {
        pixel: rl.get_font_default(),
        plex: &plex_sans,
        plex_serif: &plex_serif,
        plex_mono: &plex_mono,
        plex_bold: &plex_bold,
        plex_italic: &plex_italic,
        plex_bold_italic: &plex_bold_italic,
        emoji: &emoji,
    };

    let measure_text = |text: &Text| measure_canvas_text(&font, text);

    let mut left_was_down = false;
    let mut text_select_gesture = false;
    let mut middle_gesture = CanvasGesture::default();
    let mut last_pan_mouse = last_mouse_pos;
    let mut right_gesture = CanvasGesture::default();
    let mut overlay_keys = OverlayKeys::default();
    let mut quit = false;
    let mut last_activity = Instant::now();
    let mut last_pointer_update = last_activity;
    let mut title = None;
    #[cfg(all(target_os = "macos", feature = "shared-raylib"))]
    if let Some(host) = dev_reload.as_ref().and_then(crate::dev_reload::DevReload::host) {
        host.request(crate::reload_abi::EDITOR_STARTED, &[]);
    }
    loop {
        // A test may leave the editor open. Never append a later interactive
        // recording to the trace of the requested fixture.
        if !state.is_playing_inputs {
            trace = None;
        }
        quit |= rl.window_should_close();
        let delta_time = if state.is_playing_inputs {
            seconds_per_frame
        } else {
            rl.get_frame_time().min(0.05)
        };
        let current_fps = rl.get_fps();

        if let Some((debugger, keys)) = replay_debugger.as_mut().zip(replay_keys.as_ref()) {
            // Recorded keys can be held between frames, but cannot operate the live debugger.
            if let Some(command) = keys.replay_command(
                |key| rl.is_key_pressed(key) && !debugger.key_down(key),
                |key| rl.is_key_down(key) && !debugger.key_down(key),
            ) {
                command.apply(debugger);
            }
        }
        let did_simulate = replay_debugger
            .as_ref()
            .is_none_or(ReplayDebugger::should_simulate);
        // TODO(reece): Improve how the lines look. Make a line renderer or something?
        // TODO(reece): BUG: Brush marker looks like it's a bit off centre from the mouse cursor
        // TODO(reece): Use shaders for line drawing?
        //
        // TODO(reece): Installable so it's searchable as a program

        let start_time = Instant::now();
        screen_width = rl.get_screen_width();
        screen_height = rl.get_screen_height();
        let next_ui_pixels = ui_atlas_size(rl);
        if next_ui_pixels != ui_pixels {
            let next_font = load_font(rl, sans, "Plex Sans UI", next_ui_pixels);
            style_widgets(rl, &next_font);
            ui_font = next_font;
            ui_pixels = next_ui_pixels;
        }
        state.camera.offset = rvec2(screen_width / 2, screen_height / 2);

        let live_mouse_pos = rl.get_mouse_position();
        let replay_mouse_pos = replay_debugger.as_ref().map(|debugger| {
            let (x, y) = debugger.mouse_position();
            rvec2(x, y)
        });
        let simulated_mouse_pos = replay_mouse_pos.unwrap_or(live_mouse_pos);
        let mouse_drawing_pos = rl.get_screen_to_world2D(simulated_mouse_pos, state.camera);

        ui.sync_history(&state.drawing);
        ui.sync_object_menu(&state);
        let mut layout = ui.layout(
            screen_width,
            screen_height,
            &state,
            &brush,
            live_board_indicator(live_board.is_some()),
        );
        add_text_formatting(&mut layout, &ui, &canvas, &state, rl);
        let over_chrome = layout.contains(simulated_mouse_pos);
        let workspace_pointer = if normal_session {
            workspace.pointer_frame(
                rvec2(screen_width, screen_height),
                simulated_mouse_pos,
                (!over_chrome).then_some(mouse_drawing_pos),
                rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT),
                rl.get_mouse_wheel_move(),
                media.fullscreen()
                    || dismissing_panel
                    || state.is_playing_inputs
                    || state.is_recording_inputs,
            )
        } else {
            Default::default()
        };
        let over_ui = over_chrome || workspace_pointer.over_panel;
        let can_start_canvas_navigation = !over_ui
            && !media.fullscreen()
            && !dismissing_panel
            && workspace.allows_canvas_pan()
            && color_picker_info.is_none()
            && state.mode != Mode::PickingBackgroundColor;
        let pan_delta = if did_simulate {
            middle_gesture.start(
                rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_MIDDLE),
                can_start_canvas_navigation,
            );
            let delta = last_pan_mouse - simulated_mouse_pos;
            last_pan_mouse = simulated_mouse_pos;
            if middle_gesture.canvas_owned { delta } else { Vector2::zero() }
        } else {
            Vector2::zero()
        };
        let mut picker_owned = false;
        let mut pick_ink = false;
        let mut stress_seeds = Vec::new();

        if media.fullscreen() {
            // The native page owns the content area. Only the return strip and
            // dismissal keys reach the board; never start a gesture underneath.
            let keys = ui.keys.resolve(|key| rl.is_key_down(key));
            quit |= keys.pressed.contains(&PressCommand::Quit);
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            if let Some(menu) = &native_menu {
                quit |= menu.take_commands(&state).contains(&crate::commands::PressCommand::Quit);
            }
            if quit
                || media.take_preview_escape()
                || rl.is_key_pressed(KeyboardKey::KEY_ESCAPE)
                || (rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT)
                    && simulated_mouse_pos.y < crate::media::RETURN_BAR) {
                media.restore();
                dismissing_panel = true;
            }
        } else if workspace.captures_keyboard() || workspace_pointer.owns_left || dismissing_panel {
            // Keyboard focus doesn't capture navigation over the canvas.
            let canvas_cursor = (did_simulate
                && can_start_canvas_navigation
                && !workspace_pointer.owns_left)
                .then_some(simulated_mouse_pos);
            navigate_with_workspace_focus(
                &mut navigation,
                &mut state.camera,
                pan_delta,
                rl.get_mouse_wheel_move(),
                canvas_cursor,
            );
            // A panel press owns its eventual release, even outside the panel.
            let keys = ui.keys.resolve(|key| rl.is_key_down(key));
            let toggle = workspace_shortcuts(&keys.pressed, &mut quit);
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let toggle = if let Some(menu) = &native_menu {
                let menu_toggle = workspace_shortcuts(&menu.take_commands(&state), &mut quit);
                toggle || menu_toggle
            } else {
                toggle
            };
            if workspace.captures_keyboard() {
                if state.mode == Mode::TypingText {
                    // Clicking the Pi panel leaves the canvas text editor normally.
                    canvas.edit_text(&mut state, TextInput::Commit);
                    color_picker_info = None;
                }
                if toggle {
                    workspace.toggle_pi();
                } else if !quit {
                    workspace.input(
                        rl,
                        &mut state,
                        &mut clipboard,
                        &measure_text,
                        &mut notice,
                        &ui_font,
                        &emoji,
                        &workspace_pointer,
                    );
                }
            }
            dismissing_panel = !workspace.captures_keyboard()
                && (rl.is_key_down(KeyboardKey::KEY_ESCAPE)
                    || rl.is_key_down(KeyboardKey::KEY_ENTER)
                    || rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT));
            last_activity = Instant::now();
        } else if did_simulate {
            state.mouse_pos = simulated_mouse_pos;

            let mut color_picker_closed_this_frame = false;
            let picker_is_open =
                color_picker_info.is_some() || state.mode == Mode::PickingBackgroundColor;
            let left_down = rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT);
            let left_pressed = left_down && !left_was_down;
            left_was_down = left_down;
            let pointer = ui.pointer(&layout, simulated_mouse_pos, left_down, picker_is_open);
            picker_owned = pointer.picker_owned;
            let media_live = test_options.is_none() && !state.is_playing_inputs;
            let (media_owned, media_result) = if media_live {
                media.pointer(
                    &state,
                    mouse_drawing_pos,
                    left_pressed && pointer.canvas_down,
                    left_down,
                    &measure_text,
                )
            } else {
                (false, Ok(()))
            };
            if let Err(message) = media_result.and_then(|_| media.expand_requested(&state, rl)) {
                notice.show(message);
            }
            let canvas_left_down = pointer.canvas_down && !media_owned;
            pick_ink =
                canvas_left_down && !over_ui && state.mode == Mode::UsingTool(Tool::ColorPicker);
            let right_pressed = right_gesture.start(
                rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_RIGHT),
                !over_ui,
            );
            let capturing = ui.keys.capture.is_some();
            // The simulation uses the recording, never the keys operating its debugger.
            let simulated_key_down = |rl: &RaylibHandle, key| {
                replay_debugger
                    .as_ref()
                    .map_or_else(|| rl.is_key_down(key), |debugger| debugger.key_down(key))
            };
            let escape_pressed = overlay_keys
                .pressed(&|key| simulated_key_down(rl, key), KeyboardKey::KEY_ESCAPE)
                && !capturing;
            if capturing {
                if left_pressed {
                    ui.keys.capture = None;
                    ui.keys.message = None;
                } else {
                    while let Some(key) = rl.get_key_pressed() {
                        ui.keys.capture_key(key, |k| simulated_key_down(rl, k));
                    }
                }
            }
            if escape_pressed {
                if picker_is_open {
                    selection_color = None;
                    close_color_picker(&mut color_picker_info, &mut color_picker_closed_this_frame);
                    if state.mode == Mode::PickingBackgroundColor {
                        state.mode = Mode::default();
                    }
                } else if !ui.dismiss_context_menu() {
                    if state.mode == Mode::TypingText {
                        canvas.edit_text(&mut state, TextInput::Cancel);
                    } else if !ui.has_focus() && !canvas_left_down {
                        if state.mode == Mode::UsingTool(Tool::ColorPicker) {
                            pick_ink = false;
                            state.mode = Mode::default();
                        } else if !state.selected_things.is_empty() {
                            state.select(Vec::new());
                        }
                    }
                }
            }
            if selection_color.is_none() && !state.using_text_tool_or_typing()
                && state.mode != Mode::UsingTool(Tool::Brush)
            {
                color_picker_info = None;
            }
            let key_down = |key| simulated_key_down(rl, key);
            let backspace_down = key_down(KeyboardKey::KEY_BACKSPACE);
            let search_backspace = overlay_keys.pressed(&key_down, KeyboardKey::KEY_BACKSPACE)
                || (!state.is_playing_inputs && rl.is_key_pressed_repeat(KeyboardKey::KEY_BACKSPACE));
            let was_searching = ui.searching_locations();
            let keyboard_action = if capturing {
                None
            } else {
                overlay_keys.update(
                    &key_down,
                    &mut ui,
                    &layout,
                    state.mode,
                    picker_is_open,
                    escape_pressed,
                )
            };
            let ui_action = pointer.action.or_else(|| {
                keyboard_action.filter(|action| {
                    !canvas_left_down
                        || matches!(
                            action,
                            UiAction::ToggleClean
                                | UiAction::ToggleDock
                                | UiAction::ToggleLocations
                        )
                })
            });

            if right_pressed && !escape_pressed && !canvas_left_down && !picker_is_open {
                if !ui.open_object_menu(state.mouse_pos, &state)
                    && (state.mode == Mode::UsingTool(Tool::Brush) || state.using_text_tool_or_typing())
                {
                    color_picker_info = Some(GuiColorPickerInfo::new(state.mouse_pos, screen_width, screen_height));
                }
            }

            // color picker closer check
            if let Some(picker_info) = &color_picker_info {
                if picker_owned
                    && left_pressed
                    && !picker_info
                        .frame()
                        .check_collision_point_rec(state.mouse_pos)
                {
                    close_color_picker(&mut color_picker_info, &mut color_picker_closed_this_frame);
                }
            }

            let mut keys = ui.keys.resolve(key_down);
            if capturing || ui.keys.capture.is_some() {
                keys.pressed.clear();
                keys.held.clear();
            }
            #[cfg(any(target_os = "macos", target_os = "windows"))]
            let menu_commands = native_menu.as_ref().map_or_else(Vec::new, |menu| {
                let commands = menu.take_commands(&state);
                if capturing {
                    Vec::new()
                } else {
                    commands
                }
            });
            #[cfg(not(any(target_os = "macos", target_os = "windows")))]
            let menu_commands = [];
            // File actions finish the draft first; a bare key rebound to a
            // file action must still type a character rather than open a dialog.
            let command_modifier = keys.control
                || key_down(KeyboardKey::KEY_LEFT_SUPER)
                || key_down(KeyboardKey::KEY_RIGHT_SUPER);
            let finishes_draft = |cmd: &PressCommand| {
                matches!(
                    cmd,
                    PressCommand::Save
                        | PressCommand::SaveAs
                        | PressCommand::Load
                        | PressCommand::Quit
                )
            };
            if state.mode == Mode::TypingText
                && ((command_modifier && keys.pressed.iter().any(finishes_draft))
                    || menu_commands.iter().any(finishes_draft))
            {
                canvas.edit_text(&mut state, TextInput::Commit);
                color_picker_info = None;
            }
            let searching = ui.searching_locations();
            if searching && state.mode == Mode::TypingText {
                canvas.edit_text(&mut state, TextInput::Commit);
                color_picker_info = None;
            }
            let typing = state.mode == Mode::TypingText;
            if typing {
                keys.pressed.retain(|cmd| {
                    command_modifier
                        && matches!(
                            cmd,
                            PressCommand::Paste
                                | PressCommand::CopySelection
                                | PressCommand::CutSelection
                        )
                });
                keys.held.clear();
            }
            let menu_paste = menu_commands.contains(&PressCommand::Paste);
            for command in menu_commands {
                if !keys.pressed.contains(&command) {
                    keys.pressed.push(command);
                }
            }
            let mut text_key = overlay_keys.text_input(&key_down);
            if searching || was_searching {
                let paste = menu_paste || (command_modifier && keys.pressed.contains(&PressCommand::Paste));
                keys.pressed.retain(|cmd| *cmd == PressCommand::Quit);
                keys.held.clear();
                if searching && !capturing && !picker_is_open {
                    if paste {
                        match clipboard.text() {
                            Ok(text) => {
                                for ch in text.lines().next().unwrap_or_default().chars().take(80) {
                                    ui.edit_location_search(TextInput::Insert(ch));
                                }
                                last_activity = Instant::now();
                            }
                            Err(message) => notice.show(message),
                        }
                    } else if let Some(input) = text_key.take()
                        && (!matches!(input, TextInput::Backspace) || search_backspace)
                    {
                        ui.edit_location_search(input);
                        last_activity = Instant::now();
                    }
                    // Drain typed characters here so they never reach the canvas draft.
                    let codepoints = if state.is_playing_inputs {
                        std::mem::take(&mut state.replay_text_input)
                    } else {
                        std::iter::from_fn(get_char_pressed).collect()
                    };
                    if !command_modifier && !codepoints.is_empty() {
                        for ch in codepoints.into_iter().filter_map(char::from_u32) {
                            ui.edit_location_search(TextInput::Insert(ch));
                        }
                        last_activity = Instant::now();
                    }
                }
                text_key = None;
            }
            let picker_color = if let Some(session) = &mut selection_color {
                Some(&mut session.color)
            } else if state.mode == Mode::PickingBackgroundColor {
                Some(&mut state.drawing.background_color.0)
            } else if color_picker_info.is_some() {
                Some(if typing || state.mode == Mode::UsingTool(Tool::Text) {
                    &mut state.text_color.0
                } else {
                    &mut state.foreground_color.0
                })
            } else {
                None
            };
            if let Some(color) = picker_color {
                let shift =
                    key_down(KeyboardKey::KEY_LEFT_SHIFT) || key_down(KeyboardKey::KEY_RIGHT_SHIFT);
                if text_key
                    .as_ref()
                    .is_some_and(|input| adjust_picker_color(color, input, shift))
                {
                    text_key = None;
                }
            }
            let alt = key_down(KeyboardKey::KEY_LEFT_ALT) || key_down(KeyboardKey::KEY_RIGHT_ALT);
            if alt && !typing && !picker_is_open && !canvas_left_down {
                let delta = match text_key {
                    Some(TextInput::Left) => rvec2(-16, 0),
                    Some(TextInput::Right) => rvec2(16, 0),
                    Some(TextInput::Up) => rvec2(0, -16),
                    Some(TextInput::Down) => rvec2(0, 16),
                    _ => Vector2::zero(),
                };
                if delta != Vector2::zero() {
                    ui.move_focused(&layout, delta);
                }
            }
            let extend_text_selection = key_down(KeyboardKey::KEY_LEFT_SHIFT) || key_down(KeyboardKey::KEY_RIGHT_SHIFT);
            let draft_command = typing && !keys.pressed.is_empty();
            if draft_command {
                for command in keys.pressed.drain(..) {
                    if command == PressCommand::Paste {
                        match clipboard.text() {
                            Ok(text) => canvas.paste(
                                &mut state,
                                mouse_drawing_pos,
                                crate::canvas::Paste::Text(text),
                            ),
                            Err(message) => notice.show(message),
                        }
                    } else if let Some(draft) = canvas.text() && let Some(range) = draft.selection() {
                        match clipboard.copy_text(&draft.text.content[range], test_options.is_some()) {
                            Ok(()) if command == PressCommand::CutSelection => {
                                canvas.edit_text(&mut state, TextInput::Delete)
                            }
                            Ok(()) => {}
                            Err(message) => notice.show(message),
                        }
                    }
                }
            }

            // Live click timing includes time spent waiting for native events.
            // The replay clock advances only with simulated frames.
            let pointer_elapsed = if state.is_playing_inputs {
                duration_per_frame
            } else {
                start_time.saturating_duration_since(last_pointer_update)
            };
            last_pointer_update = start_time;
            if !canvas_left_down { text_select_gesture = false; }
            if canvas_left_down && (left_pressed || text_select_gesture) {
                let caret = canvas.text().and_then(|draft| crate::render::draft_caret_at(&font, draft, &state, mouse_drawing_pos, left_pressed));
                if let Some(caret) = caret {
                    canvas.point_text_caret(caret, text_select_gesture || extend_text_selection);
                    text_select_gesture = true;
                }
            }
            let activated_card = canvas.update_pointer(
                &mut state,
                &brush,
                CanvasPointer {
                    position: mouse_drawing_pos,
                    down: canvas_left_down,
                    tool_color_open_or_closed: color_picker_info.is_some()
                        || color_picker_closed_this_frame,
                    cycle_text: alt,
                    interrupt_card_clicks: (left_pressed && !canvas_left_down)
                        || right_pressed
                        || middle_gesture.canvas_owned,
                },
                pointer_elapsed,
                renderer.prepared_index(),
                &measure_text,
            );
            if let Some(key) = activated_card.filter(|_| media_live) {
                match media.activate(&state, key, rl) {
                    Ok(true) => {}
                    Ok(false) => activate_card(state.card_target(key), false, &mut notice),
                    Err(message) => notice.show(message),
                }
            }
            if state.mode == Mode::PickingBackgroundColor {
                if picker_owned
                    && left_pressed
                    && background_picker.is_some_and(|picker| {
                        !picker.frame().check_collision_point_rec(state.mouse_pos)
                    })
                {
                    state.mode = Mode::default();
                }
            } else if typing {
                if let Some(input) = text_key {
                    if matches!(input, TextInput::Commit) {
                        color_picker_info = None;
                    }
                    canvas.edit_text_selecting(&mut state, input, extend_text_selection);
                } else if !draft_command {
                    let codepoint = if state.is_playing_inputs {
                        (!state.replay_text_input.is_empty())
                            .then(|| state.replay_text_input.remove(0))
                    } else {
                        get_char_pressed()
                    };
                    if let Some(ch) = codepoint
                        .and_then(char::from_u32)
                        .filter(|ch| !ch.is_control())
                    {
                        canvas.edit_text(&mut state, TextInput::Insert(ch));
                    }
                }
            }

            let ui_command = match ui_action {
                Some(UiAction::Command(command)) => Some(command),
                Some(UiAction::ToggleDock) => Some(PressCommand::ToggleDock),
                Some(UiAction::ToggleLocations) => Some(PressCommand::ToggleLocations),
                Some(UiAction::ToggleClean) => Some(PressCommand::ToggleClean),
                _ => None,
            };
            if let Some(command) = ui_command.filter(|command| !keys.pressed.contains(command)) {
                keys.pressed.push(command);
            }
            let input_active = !keys.pressed.is_empty() || !keys.held.is_empty();
            let mut opened = false;
            for command in commands.ready(
                keys.pressed,
                canvas_left_down,
                typing || state.mode == Mode::TypingText,
            ) {
                if matches!(
                    command,
                    PressCommand::ChangeBrushType(_)
                        | PressCommand::UseTextTool
                        | PressCommand::UseSelectionPicker
                        | PressCommand::UseColorPicker
                        | PressCommand::PickBackgroundColor
                ) {
                    color_picker_info = None;
                }
                if background {
                    assert!(
                        !matches!(
                            command,
                            PressCommand::Save
                                | PressCommand::SaveAs
                                | PressCommand::Load
                                | PressCommand::Quit
                                | PressCommand::ToggleRecording
                                | PressCommand::LoadAndPlayRecordedInputs
                        ),
                        "Command {command:?} is unavailable in a background replay"
                    );
                }
                if matches!(
                    command,
                    PressCommand::Undo
                        | PressCommand::Redo
                        | PressCommand::RestoreHistory(_)
                        | PressCommand::Save
                        | PressCommand::SaveAs
                        | PressCommand::Load
                        | PressCommand::Quit
                ) {
                    if let Some(session) = selection_color.take() {
                        session.commit(&mut state);
                        color_picker_info = None;
                    }
                    if let Some(before) = background_before.take() {
                        state.drawing.commit_background_with_undo(before);
                        if state.mode == Mode::PickingBackgroundColor {
                            state.mode = Mode::default();
                        }
                    }
                }
                if matches!(command, PressCommand::RestoreHistory(_)) {
                    ui.history_restored();
                }
                match command.apply(&mut state, &mut brush) {
                    Some(Effect::ToggleDebugging) => tools.toggle_monitor(),
                    Some(Effect::ToggleBounds) => tools.bounds = !tools.bounds,
                    Some(Effect::FitAll) => {
                        navigation.fit(
                            state.drawing.things().filter_map(|(_, thing)| {
                                thing
                                    .bounding_box(&measure_text)
                                    .map(|bounds| bounds.rect())
                            }),
                            rvec2(screen_width, screen_height),
                        );
                        navigation.project(&mut state.camera);
                    }
                    Some(Effect::NextArea) => {
                        next_area(&mut state, screen_width as f32, &measure_text);
                        navigation.jump(state.camera.target);
                    }
                    Some(Effect::Save { choose_path }) => {
                        if let Some(save) = &mut autosave {
                            save.flush_project(&mut state);
                        }
                        if save_drawing(&mut state, choose_path) {
                            if let Some(save) = &mut autosave {
                                save.manual_saved(&mut state);
                            }
                        }
                    }
                    Some(Effect::Quit) => quit = true,
                    Some(Effect::Open) if workspace.running() => {
                        notice.show("Wait for Pi to finish before opening another drawing")
                    }
                    Some(Effect::Open) => {
                        if let Some(save) = &mut autosave {
                            save.flush_project(&mut state);
                        }
                        if !confirm_leave(&mut state, "opening another drawing") {
                            continue;
                        }
                        if let Some(path) =
                            rfd::FileDialog::new().set_title("Open drawing").pick_file()
                        {
                            match persistence::load(&path) {
                                Ok(drawing) => {
                                    if let Some(save) = &mut autosave {
                                        save.detach(&mut state);
                                    }
                                    workspace = Default::default();
                                    state.open(drawing, path);
                                    if let Some(board) = &mut live_board {
                                        board.replaced_drawing();
                                    }
                                    navigation = Navigation::from_camera(&state.camera);
                                    renderer = CanvasRenderer::default();
                                    history_preview = HistoryPreview::default();
                                    media.clear();
                                    canvas = Canvas::default();
                                    ui.drawing_changed();
                                    color_picker_info = None;
                                    middle_gesture.canvas_owned = false;
                                    opened = true;
                                    break; // Remaining actions target the previous drawing.
                                }
                                Err(err) => file_error("open", &path, err),
                            }
                        }
                    }
                    Some(Effect::ToggleKeymapWindow) => ui.toggle_help(),
                    Some(Effect::ToggleRecording) => {
                        toggle_recording(rl, &mut state, &automation_events_list);
                        if state.is_recording_inputs {
                            workspace.hide_pi();
                        }
                    }
                    Some(Effect::PlayRecording) if !state.is_recording_inputs => {
                        if load_replay(
                            Path::new(RECORDING_OUTPUT_PATH),
                            rl,
                            &mut automation_events_list,
                            &mut automation_events,
                        )
                        .is_some()
                        {
                            workspace.hide_pi();
                            media.clear();
                            play_replay(&mut state);
                            replay_input = RecordedInput::default();
                        }
                    }
                    Some(Effect::CopySelection { cut }) => {
                        if let Some(copy) = crate::canvas::ObjectCopy::from_selection(&state) {
                            match clipboard.copy(copy, test_options.is_some()) {
                                Ok(()) if cut => state.delete_selection(),
                                Ok(()) => notice.show("Selection copied"),
                                Err(message) => notice.show(message),
                            }
                        } else {
                            notice.show("Select objects to copy or cut");
                        }
                    }
                    Some(Effect::Paste) => match clipboard.read() {
                        Ok(batch) => {
                            if batch.skipped > 0 {
                                notice.show("Some files could not be imported");
                            }
                            color_picker_info = None;
                            canvas.paste_many(&mut state, mouse_drawing_pos, batch.items);
                        }
                        Err(message) => notice.show(message),
                    },
                    Some(Effect::OpenCard) => activate_card(
                        state.selected_card_target(),
                        test_options.is_some() || state.is_playing_inputs,
                        &mut notice,
                    ),
                    Some(Effect::ReloadHtml) => {
                        if media_live {
                            if let Err(message) = media.reload_html(&state) {
                                notice.show(message);
                            }
                        }
                    }
                    Some(Effect::ToggleDock) => ui.toggle_dock(),
                    Some(effect @ (Effect::AskPi | Effect::NameLocation)) => {
                        if normal_session
                            && !state.is_playing_inputs
                            && !state.is_recording_inputs
                            && (!picker_is_open
                                || matches!(effect, Effect::AskPi) && workspace.pi_visible())
                            && !left_down
                            && !middle_gesture.canvas_owned
                            && !right_gesture.canvas_owned
                        {
                            if matches!(effect, Effect::NameLocation) {
                                workspace.open_name(&state);
                            } else {
                                workspace.toggle_pi();
                            }
                        }
                    }
                    Some(Effect::LiveBoard)
                        if cfg!(any(unix, windows)) && normal_session && !state.is_playing_inputs =>
                    {
                        let dev_endpoint = dev_reload.as_ref().map(|reload| reload.board_endpoint());
                        crate::live_board_ui::show(
                            &mut live_board,
                            dev_endpoint.as_deref(),
                            &mut clipboard,
                            &mut notice,
                        );
                    }
                    Some(Effect::ResetChrome) => ui.reset_positions(),
                    Some(Effect::CycleUiScale) => ui.cycle_scale(),
                    Some(Effect::ToggleLocations) => ui.toggle_locations(),
                    Some(Effect::ToggleHistory) => ui.toggle_history(),
                    Some(Effect::ToggleClean) => {
                        ui.toggle_clean();
                        color_picker_info = None;
                        if state.mode == Mode::PickingBackgroundColor {
                            state.mode = Mode::default();
                        }
                    }
                    None | Some(Effect::PlayRecording | Effect::LiveBoard) => {}
                }
            }
            if input_active
                || left_down
                || middle_gesture.canvas_owned
                || right_gesture.canvas_owned
                || backspace_down
                || rl.is_window_resized()
                || simulated_mouse_pos != last_mouse_pos
                || rl.get_mouse_wheel_move() != 0.
            {
                last_activity = Instant::now();
            }
            if !opened && state.mode != Mode::TypingText {
                for command in keys.held {
                    if let Some(area) = command
                        .apply(&mut state, &mut brush, &mut navigation, delta_time)
                        .filter(|_| !canvas_left_down)
                    {
                        stress_seeds.push(spawn_benchmark_strokes(
                            &mut state,
                            rl,
                            screen_width,
                            screen_height,
                            area,
                        ));
                    }
                }
            }

            if rl.is_file_dropped()
                && !canvas_left_down
                && !state.is_playing_inputs
                && test_options.is_none()
            {
                let files = rl.load_dropped_files();
                let batch = ClipboardItems::files(files.paths().into_iter().map(PathBuf::from));
                if batch.skipped > 0 {
                    notice.show("Some files could not be imported");
                }
                if !batch.items.is_empty() {
                    color_picker_info = None;
                    canvas.paste_many(&mut state, mouse_drawing_pos, batch.items);
                }
            }
            if middle_gesture.canvas_owned {
                navigation.pan(pan_delta);
            }

            let wheel = if opened || workspace_pointer.over_panel {
                0.0
            } else {
                rl.get_mouse_wheel_move()
            };
            let resize_text = state.using_text_tool_or_typing() && !keys.control;
            let over_text_size = resize_text && layout.over_size_control(simulated_mouse_pos);
            let mouse_wheel_diff = if wheel != 0.0
                && !canvas_left_down
                && (picker_is_open
                    || (!over_text_size && ui.scroll(&layout, simulated_mouse_pos, wheel)))
            {
                0.0
            } else {
                wheel
            };
            if resize_text {
                apply_mouse_wheel_text_size(mouse_wheel_diff * 3., &mut state.text_size);
            } else if state.mode == Mode::UsingTool(Tool::Brush) && keys.control {
                apply_mouse_wheel_brush_size(mouse_wheel_diff, &mut brush);
            } else if mouse_wheel_diff != 0.0 {
                navigation.zoom(
                    f64::from(mouse_wheel_diff),
                    simulated_mouse_pos - state.camera.offset,
                );
            }

            match ui_action.filter(|_| !opened) {
                Some(UiAction::JumpLocation(index)) => {
                    if let Some(location) = state.drawing.locations.get(index) {
                        state.camera.target = rvec2(location.x, location.y);
                        state.camera.zoom = location.zoom;
                        navigation = Navigation::from_camera(&state.camera);
                    }
                }
                Some(UiAction::ToggleLocationFavourite(index)) => {
                    state.drawing.toggle_location_favourite(index);
                }
                Some(UiAction::TextFormat(format)) => canvas.format_text(format),
                Some(UiAction::EditSelectedText) => canvas.edit_selected_text(&mut state),
                Some(UiAction::FitSelection) => navigation.fit(
                    state.selected_things.iter().filter_map(|&key| state.drawing.thing(key)?.bounding_box(&measure_text).map(|bounds| bounds.rect())),
                    rvec2(screen_width, screen_height),
                ),
                Some(UiAction::EditSelectionColor) => {
                    selection_color = SelectionColor::from_selection(&state);
                    if selection_color.is_some() {
                        color_picker_info = Some(GuiColorPickerInfo::new(state.mouse_pos, screen_width, screen_height));
                    }
                }
                Some(UiAction::OpenToolColor) => {
                    if state.mode == Mode::UsingTool(Tool::Brush)
                        || state.using_text_tool_or_typing()
                    {
                        if color_picker_info.is_some() {
                            color_picker_info = None;
                        } else {
                            color_picker_info = Some(GuiColorPickerInfo::new(
                                state.mouse_pos,
                                screen_width,
                                screen_height,
                            ));
                        }
                    }
                }
                Some(UiAction::SetFont(font)) if state.using_text_tool_or_typing() => {
                    state.font = font;
                }
                Some(UiAction::AdjustToolSize(delta)) => {
                    if state.using_text_tool_or_typing() {
                        apply_mouse_wheel_text_size(delta, &mut state.text_size);
                    } else if state.mode == Mode::UsingTool(Tool::Brush) {
                        brush.brush_size += delta;
                    }
                }
                Some(UiAction::Zoom(delta)) => navigation.zoom(f64::from(delta), Vector2::zero()),
                Some(UiAction::ResetZoom) => navigation.reset_zoom(),
                _ => {}
            }
            if color_picker_info.is_none() && let Some(session) = selection_color.take() {
                session.commit(&mut state);
            }
            if state.mode == Mode::PickingBackgroundColor {
                background_before.get_or_insert(state.drawing.background_color.0);
                background_picker.get_or_insert_with(|| {
                    GuiColorPickerInfo::new(state.mouse_pos, screen_width, screen_height)
                });
            } else {
                if let Some(before) = background_before.take() {
                    state.drawing.commit_background_with_undo(before);
                }
                background_picker = None;
            }
            if let Some(picker) = background_picker.as_mut().or(color_picker_info.as_mut()) {
                if picker_owned && picker.drag_header(state.mouse_pos, left_pressed, left_down) {
                    picker_owned = false;
                }
                picker.fit(
                    screen_width,
                    screen_height,
                    ui.scale(screen_width, screen_height),
                );
            }

            if !state.using_text_tool_or_typing() {
                ui.dismiss_font_menu();
            }
            clamp_brush_size(&mut brush);
            navigation.project(&mut state.camera);

            last_mouse_pos = state.mouse_pos;
        }

        ui.save_positions();

        let busy = quit
            || canvas.pointer_down()
            || middle_gesture.canvas_owned
            || right_gesture.canvas_owned
            || canvas.text().is_some()
            || selection_color.is_some()
            || background_before.is_some()
            || state.is_playing_inputs
            || state.is_recording_inputs;
        let camera_before_agents = (state.camera.target, state.camera.zoom);
        if workspace.poll(&mut state, busy, &measure_text) && !workspace.pi_visible() {
            notice.show("Pi replied — open Ask Pi to read it");
        }
        if let Some(board) = &mut live_board {
            board.poll(&mut state, busy, &measure_text, &mut media);
            for key in board.take_web_views() {
                if normal_session && crate::media::HTML_PREVIEW_AVAILABLE {
                    if let Err(message) = media.activate(&state, key, rl) {
                        notice.show(message);
                    }
                }
            }
            if let Some(reload) = dev_reload.as_ref().filter(|_| !busy && !media.fullscreen()) {
                let mouse_held = [
                    MouseButton::MOUSE_BUTTON_LEFT,
                    MouseButton::MOUSE_BUTTON_MIDDLE,
                    MouseButton::MOUSE_BUTTON_RIGHT,
                ]
                .into_iter()
                .any(|button| rl.is_mouse_button_down(button));
                if !mouse_held {
                    match reload.checkpoint_if_requested(&state, &brush, board) {
                        Ok(true) => return true,
                        Ok(false) => {}
                        Err(error) => log::error!("Dev reload checkpoint failed: {error}"),
                    }
                }
            }
        }

        if camera_before_agents != (state.camera.target, state.camera.zoom) {
            navigation = Navigation::from_camera(&state.camera);
            last_activity = Instant::now();
        }

        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if let Some(menu) = &native_menu {
            menu.update(&state);
        }

        if let Some(save) = &mut autosave {
            let committed =
                !canvas.pointer_down() && background_before.is_none() && !state.is_playing_inputs;
            save.tick(&mut state, committed);
        }
        let dirty = state.drawing.unsaved() || canvas.text().is_some();
        let save_status = autosave
            .as_ref()
            .map_or(SaveStatus::Manual, |save| save.status(&state));
        let sharing = live_board.is_some();
        if title.as_ref().is_none_or(|(path, modified, status, shared)| {
            path != &state.output_path || *modified != dirty || *status != save_status || *shared != sharing
        }) {
            let suffix = match save_status {
                SaveStatus::Manual => "",
                SaveStatus::Saving => " · Saving…",
                SaveStatus::Saved => " · Saved",
                SaveStatus::Failed => " · Autosave failed",
            };
            rl.set_window_title(
                rl_thread,
                &format!(
                    "{}{}{suffix}{} — Draw",
                    if dirty { "* " } else { "" },
                    document_name(&state),
                    if sharing { " · Live Board" } else { "" },
                ),
            );
            title = Some((state.output_path.clone(), dirty, save_status, sharing));
        }

        // Camera input runs after the canvas update. Draw the cursor against
        // the final view, not the previous frame's world coordinates.
        let mouse_drawing_pos = rl.get_screen_to_world2D(simulated_mouse_pos, state.camera);
        ui.sync_history(&state.drawing);
        let indicator = live_board_indicator(sharing);
        let mut layout = ui.layout(screen_width, screen_height, &state, &brush, indicator);
        add_text_formatting(&mut layout, &ui, &canvas, &state, rl);
        let preview_id = if !workspace_pointer.over_panel
            && color_picker_info.is_none()
            && background_before.is_none()
            && !media.fullscreen()
            && !canvas.pointer_down()
            && canvas.text().is_none()
            && !state.is_playing_inputs
        {
            ui.hovered_history(&layout, simulated_mouse_pos)
                .filter(|&id| history_preview.prepare(&state, id, &font, rl, rl_thread))
        } else {
            None
        };
        if !layout.shows_history() {
            history_preview = HistoryPreview::default();
        }
        media.tick(
            &state,
            rl,
            rl_thread,
            workspace.visible()
                || preview_id.is_some()
                || ui.popup_open()
                || color_picker_info.is_some()
                || state.mode == Mode::PickingBackgroundColor
                || state.is_playing_inputs
                || state.is_recording_inputs,
            canvas.move_offset(),
        );
        if preview_borderless != media.fullscreen() && !rl.is_window_fullscreen() {
            rl.toggle_borderless_windowed();
            preview_borderless = media.fullscreen();
        }
        // EndDrawing paces before polling input. Sleeping after it would
        // leave fresh pointer events waiting for another frame.
        let idle = last_activity.elapsed() > IDLE_AFTER;
        let focused = rl.is_window_focused();
        let limit = frame_limit(
            background,
            test_options.is_some() || state.is_recording_inputs || state.is_playing_inputs,
            focused && !idle,
            focused && media.visible_preview(),
        );
        if last_limit != Some(limit) {
            rl.set_target_fps(limit);
            last_limit = Some(limit);
        }
        if media.fullscreen() {
            // Don't render the entire board behind an opaque browser.
            let mut drawing = rl.begin_drawing(rl_thread);
            drawing.disable_event_waiting();
            drawing.clear_background(crate::gui::SURFACE);
            drawing.draw_text_ex(
                &ui_font, "<   Back to board", rvec2(16., 10.), 18., 0., crate::gui::FOCUS,
            );
        } else {
            if preview_id.is_none() {
                renderer.prepare(&mut state, &canvas, &font, rl, rl_thread);
            }
            let mut drawing = rl.begin_drawing(rl_thread);
            // EndDrawing swaps buffers before blocking in GLFW. Never sleep
            // through a held command, recording, close request or replay step.
            if !quit
                && test_options.is_none()
                && !state.is_playing_inputs
                && !state.is_recording_inputs
                && !notice.active()
                && !media.needs_frames()
                && !workspace.running() // Pi's subprocess doesn't generate window events.
                && live_board.is_none()
                && !autosave
                    .as_ref()
                    .is_some_and(|save| save.needs_frames(&state))
                && idle
            {
                drawing.enable_event_waiting();
            } else {
                drawing.disable_event_waiting();
            }
            if let Some(id) = preview_id {
                history_preview.draw(&mut drawing, &font, &brush);
                let bounds = rrect(16., screen_height as f32 - 52., 188., 36.);
                surface(&mut drawing, bounds);
                drawing.draw_text_ex(
                    &ui_font,
                    &format!("Previewing state #{id}"),
                    rvec2(bounds.x + 10., bounds.y + 9.),
                    15.,
                    0.,
                    TEXT,
                );
            } else {
                renderer.draw(
                    &mut drawing,
                    &font,
                    &state,
                    &canvas,
                    &brush,
                    CanvasView {
                        position: mouse_drawing_pos,
                        media: media.view(),
                        show_brush: (!over_ui || canvas.pointer_down())
                            && color_picker_info.is_none(),
                        show_text: !over_ui,
                        show_bounds: tools.bounds && !ui.is_clean(),
                    },
                );
            }
            let mut ink_preview = None;
            if state.mode == Mode::UsingTool(Tool::ColorPicker)
                && !workspace_pointer.over_panel
                && !layout.contains(simulated_mouse_pos)
            {
                let color = sample_canvas_pixel(&drawing, rl_thread, simulated_mouse_pos);
                if pick_ink {
                    state.foreground_color.0 = color;
                    state.mode = Mode::default();
                    layout = ui.layout(screen_width, screen_height, &state, &brush, indicator);
                } else {
                    ink_preview = Some(color);
                }
            }
            ui.draw(
                &mut drawing,
                &ui_font,
                &layout,
                &state,
                &brush,
                simulated_mouse_pos,
            );

            if let Some(color) = ink_preview {
                draw_color_dropper_preview(&mut drawing, simulated_mouse_pos, screen_height, color);

                draw_color_dropper_icon(
                    &mut drawing,
                    simulated_mouse_pos,
                    color_dropper_scaled_width,
                    color_dropper_scaled_height,
                    &color_dropper_icon,
                    color_dropper_source_rect,
                );
            }

            if !did_simulate || !picker_owned {
                lock_widgets(&mut drawing, true);
            }
            if let Some(picker) = background_picker {
                state.drawing.background_color.0 = draw_color_picker(
                    &mut drawing,
                    &ui_font,
                    picker,
                    "Canvas color",
                    state.drawing.background_color.0,
                );
            } else if let Some(picker) = color_picker_info {
                if let Some(session) = &mut selection_color {
                    session.color = draw_color_picker(&mut drawing, &ui_font, picker, "Selection colour", session.color);
                } else if state.using_text_tool_or_typing() {
                    state.text_color.0 = draw_color_picker(
                        &mut drawing,
                        &ui_font,
                        picker,
                        "Text color",
                        state.text_color.0,
                    );
                } else if state.mode == Mode::UsingTool(Tool::Brush) && canvas.stroke().is_none() {
                    state.foreground_color.0 = draw_color_picker(
                        &mut drawing,
                        &ui_font,
                        picker,
                        "Brush color",
                        state.foreground_color.0,
                    );
                }
            }
            lock_widgets(&mut drawing, false);

            workspace.draw(&mut drawing, &ui_font, &emoji, &state);
            notice.draw(&mut drawing, &ui_font);
            if let Some(writer) = trace
                .as_mut()
                .filter(|_| did_simulate && state.is_playing_inputs)
            {
                // Normal playback has one initialization update before frame 0.
                // The debugger can split one frame into several event steps.
                let frame = match &replay_debugger {
                    Some(debugger) => debugger.scheduled_frame(),
                    None => state.play_frame_counter.checked_sub(1),
                };
                if let Some(frame) = frame {
                    let info =
                        FrameInfo::capture(&state, &brush, mouse_drawing_pos, renderer.stats());
                    writer
                        .record(
                            frame,
                            &automation_events[..state.current_play_frame],
                            &canvas,
                            &info,
                            &stress_seeds,
                        )
                        .expect("Could not write replay trace");
                }
            }
            if let Some(hud) = tools.monitor.as_mut().filter(|_| !ui.is_clean()) {
                // Paused redraws shouldn't bury the spike that prompted a stop.
                if did_simulate {
                    hud.sample(start_time.elapsed().as_secs_f32() * 1000.);
                }
                let info = FrameInfo::capture(&state, &brush, mouse_drawing_pos, renderer.stats());
                hud.draw(
                    &mut drawing,
                    &ui_font,
                    &info,
                    current_fps,
                    replay_debugger.is_some(),
                );
            }

            if let Some((debugger, keys)) = replay_debugger.as_mut().zip(replay_keys.as_ref()) {
                if did_simulate {
                    lock_widgets(&mut drawing, true);
                }
                draw_replay_debugger(
                    &mut drawing,
                    &ui_font,
                    debugger,
                    ReplayDebugView {
                        state: &state,
                        events: &automation_events,
                        mouse: live_mouse_pos,
                        keys,
                    },
                    &mut tools,
                );
                lock_widgets(&mut drawing, false);
            }
        }

        if quit && !canvas.pointer_down() {
            if let Some(session) = selection_color.take() {
                session.commit(&mut state);
                color_picker_info = None;
            }
            if let Some(before) = background_before.take() {
                state.drawing.commit_background_with_undo(before);
            }
            if test_options.is_some() {
                assert!(
                    !background,
                    "Background replay quit before consuming all events"
                );
                return false;
            }
            if canvas.text().is_some() {
                canvas.edit_text(&mut state, TextInput::Commit);
            }
            if let Some(save) = &mut autosave {
                save.flush_project(&mut state);
            }
            if confirm_leave(&mut state, "quitting") {
                if let Some(save) = &mut autosave {
                    save.detach(&mut state);
                }
                return false;
            }
            quit = false;
        }
        if let Some(debugger) = replay_debugger.as_mut() {
            if debug_replay_after_frame(
                debugger,
                did_simulate,
                !background && rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT),
                &mut state,
                &test_options,
                &automation_events,
            ) {
                return false;
            }
            if debugger.should_simulate() {
                if background {
                    debugger.restore_virtual_input();
                } else {
                    let (x, y) = debugger.mouse_position();
                    rl.set_mouse_position(rvec2(x, y));
                    debugger.restore_held_input();
                }
            } else if !background {
                if let Some((x, y)) = debugger.take_user_mouse_position_to_restore() {
                    rl.set_mouse_position(rvec2(x, y));
                }
            }
        } else if state.is_playing_inputs
            && replay_inputs(
                &mut state,
                &mut replay_input,
                &test_options,
                &automation_events,
            )
        {
            return false;
        }
    }
}

struct SelectionColor {
    targets: Vec<crate::document::ThingKey>,
    initial: Color,
    color: Color,
}

impl SelectionColor {
    fn from_selection(state: &State) -> Option<Self> {
        let mut colours = state.selected_things.iter().filter_map(|&key| {
            Some((key, state.drawing.thing(key)?.editable_color()?))
        });
        let (first, initial) = colours.next()?;
        let targets = std::iter::once(first).chain(colours.map(|(key, _)| key)).collect();
        Some(Self { targets, initial, color: initial })
    }

    fn commit(self, state: &mut State) {
        if self.color != self.initial {
            state.drawing.commit_batch(self.targets.into_iter().map(|key| crate::drawing::BoardEdit::SetColor(key, self.color)).collect());
        }
    }
}

fn adjust_picker_color(color: &mut Color, input: &TextInput, shift: bool) -> bool {
    let mut hsv = color.color_to_hsv();
    match input {
        TextInput::Left => hsv.x -= 5.0,
        TextInput::Right => hsv.x += 5.0,
        TextInput::Up if shift => hsv.y += 0.05,
        TextInput::Down if shift => hsv.y -= 0.05,
        TextInput::Up => hsv.z += 0.05,
        TextInput::Down => hsv.z -= 0.05,
        _ => return false,
    }
    let alpha = color.a;
    *color = Color::color_from_hsv(
        hsv.x.rem_euclid(360.0),
        hsv.y.clamp(0.0, 1.0),
        hsv.z.clamp(0.0, 1.0),
    );
    color.a = alpha;
    true
}

fn document_name(state: &State) -> &str {
    state
        .output_path
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled.draw")
}

fn activate_card(
    target: Option<&crate::card::CardTarget>,
    replaying: bool,
    notice: &mut crate::gui::Notice,
) {
    // Replays never open a browser, launch a file, or show a dialog.
    if replaying {
        return;
    }
    if let Err(message) = target
        .ok_or("Select one link or file card")
        .and_then(open_card)
    {
        notice.show(message);
    }
}

fn open_card(target: &crate::card::CardTarget) -> Result<(), &'static str> {
    use crate::card::CardTarget;

    let result = match target {
        CardTarget::Web(text) => {
            let url = CardTarget::web_url(text).ok_or("This card does not contain a web URL")?;
            open::that_detached(url.as_str())
        }
        CardTarget::File(path) => {
            if !path.is_absolute() || !path.exists() {
                return Err("Linked file could not be found");
            }
            let confirmed = rfd::MessageDialog::new()
                .set_title("Open linked file?")
                .set_description(format!("Open in your default app?\n\n{}", path.display()))
                .set_buttons(rfd::MessageButtons::OkCancel)
                .show();
            if confirmed != rfd::MessageDialogResult::Ok {
                return Ok(());
            }
            open::that_detached(path)
        }
    };
    result.map_err(|error| {
        log::warn!("Could not open card: {error}");
        "Could not open the linked item"
    })
}

fn file_error(action: &str, path: &Path, err: impl std::fmt::Display) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(format!("Could not {action} drawing"))
        .set_description(format!("{}\n{err}", path.display()))
        .show();
}

fn confirm_leave(state: &mut State, reason: &str) -> bool {
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult::*};
    if !state.drawing.unsaved() {
        return true;
    }
    match MessageDialog::new()
        .set_title("Unsaved changes")
        .set_description(format!(
            "Save changes to {} before {reason}?",
            document_name(state)
        ))
        .set_buttons(MessageButtons::YesNoCancelCustom(
            "Save".into(),
            "Discard".into(),
            "Cancel".into(),
        ))
        .show()
    {
        Yes => save_drawing(state, false),
        No => true,
        Custom(s) if s == "Save" => save_drawing(state, false),
        Custom(s) if s == "Discard" => true,
        _ => false,
    }
}

fn save_drawing(state: &mut State, choose_path: bool) -> bool {
    let current = state.output_path.clone().filter(|_| !choose_path);
    let Some(path) = current.or_else(|| {
        rfd::FileDialog::new()
            .set_title("Save drawing as")
            .set_file_name(document_name(state))
            .save_file()
    }) else {
        return false;
    };
    match persistence::save(state, &path) {
        Ok(()) => {
            state.output_path = Some(path);
            state.drawing.mark_saved();
            true
        }
        Err(err) => {
            file_error("save", &path, err);
            false
        }
    }
}

fn toggle_recording(rl: &mut RaylibHandle, state: &mut State, events: &AutomationEventList) {
    if state.is_playing_inputs {
        return;
    }
    if state.is_recording_inputs {
        rl.stop_automation_event_recording();
        state.is_recording_inputs = false;
        if events.export(RECORDING_OUTPUT_PATH) {
            println!("Recording saved to {RECORDING_OUTPUT_PATH}");
        } else {
            error!("Could not save recording to {RECORDING_OUTPUT_PATH}");
        }
    } else {
        state.is_recording_inputs = true;
        rl.set_automation_event_base_frame(0);
        rl.start_automation_event_recording();
    }
}

fn spawn_benchmark_strokes(
    state: &mut State,
    rl: &RaylibHandle,
    width: i32,
    height: i32,
    area: crate::commands::StressArea,
) -> u32 {
    // Fixed per-batch seed makes repeated fixtures comparable. Generate in
    // screen coordinates so the workload survives camera jumps and deep zoom.
    let initial_seed = state.drawing.history_depths().0 as u32;
    let mut seed = initial_seed;
    let mut sample = |span: i32| {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        16. + (seed as f32 / u32::MAX as f32) * (span - 32).max(0) as f32
    };
    let offset = if area == crate::commands::StressArea::Offscreen {
        2. * width as f32
    } else {
        0.
    };
    let scale = state.units_per_pixel();
    for _ in 0..50 {
        let start =
            rl.get_screen_to_world2D(rvec2(sample(width) + offset, sample(height)), state.camera);
        let mut stroke = Stroke::new(Color::SKYBLUE, 10.0 * scale);
        stroke.points.extend((1..10).map(|i| Point {
            x: start.x + i as f32 * scale,
            y: start.y + i as f32 * scale,
        }));
        state.drawing.add_thing_with_undo(Thing {
            kind: Renderable::Stroke(stroke),
        });
    }
    initial_seed
}

fn next_area(state: &mut State, width: f32, measure: &impl Fn(&Text) -> Vector2) {
    let current = state.camera.target;
    let half = width * 0.5 / state.camera.zoom;
    let right = state
        .drawing
        .things()
        .filter_map(|(_, thing)| {
            let b = thing.bounding_box(measure)?;
            let pad = match &thing.kind {
                Renderable::Stroke(s) => s.brush_size * 0.5,
                _ => 0.,
            };
            Some(b.max.x + pad)
        })
        .chain(state.drawing.locations.iter().map(|p| p.x + half))
        .fold(current.x + half, f32::max);
    let bookmark = crate::document::Location::new(current, state.camera.zoom);
    if !state
        .drawing
        .locations
        .iter()
        .any(|p| p.x == bookmark.x && p.y == bookmark.y && p.zoom == bookmark.zoom)
    {
        state.drawing.locations.push(bookmark);
    }
    state.camera.target.x = right + half * 1.15;
    state.selected_things.clear();
    if state.mode == Mode::UsingTool(Tool::Move) {
        state.mode = Mode::UsingTool(Tool::Selection);
    }
}

fn workspace_shortcuts(commands: &[PressCommand], quit: &mut bool) -> bool {
    *quit |= commands.contains(&PressCommand::Quit);
    commands.contains(&PressCommand::AskPi)
}

#[test]
fn quit_shortcut_reaches_the_app_while_workspace_has_focus() {
    use KeyboardKey::*;
    let mut keys = Shortcuts::default();
    let modifier = if cfg!(target_os = "macos") { KEY_LEFT_SUPER } else { KEY_LEFT_CONTROL };
    let keys = keys.resolve(|key| key == KEY_Q || key == modifier);
    let mut quit = false;
    assert!(!workspace_shortcuts(&keys.pressed, &mut quit));
    assert!(quit);
}

fn navigate_with_workspace_focus(
    navigation: &mut Navigation,
    camera: &mut Camera2D,
    pan_delta: Vector2,
    wheel: f32,
    canvas_cursor: Option<Vector2>,
) {
    let zoom_at = canvas_cursor.filter(|_| wheel != 0.);
    if pan_delta != Vector2::zero() {
        navigation.pan(pan_delta);
    }
    if let Some(cursor) = zoom_at {
        navigation.zoom(f64::from(wheel), cursor - camera.offset);
    }
    if pan_delta != Vector2::zero() || zoom_at.is_some() {
        navigation.project(camera);
    }
}

#[test]
fn workspace_focus_allows_cursor_anchored_zoom_only_over_canvas() {
    let mut camera = Camera2D {
        zoom: 1.,
        offset: rvec2(400, 300),
        ..Default::default()
    };
    let mut nav = Navigation::from_camera(&camera);
    // Scroll over the panel: no canvas pointer is available, so leave zoom alone.
    navigate_with_workspace_focus(&mut nav, &mut camera, Vector2::zero(), 5., None);
    assert_eq!(camera.zoom, 1.);
    let cursor = rvec2(200, 250);
    let anchor = cursor - camera.offset;
    let world_at_cursor = camera.target + anchor;
    navigate_with_workspace_focus(&mut nav, &mut camera, Vector2::zero(), 5., Some(cursor));
    assert_eq!(camera.zoom, 2.);
    assert_eq!(camera.target + anchor * camera.zoom.recip(), world_at_cursor);
}

fn apply_mouse_wheel_brush_size(mouse_wheel_diff: f32, brush: &mut Brush) {
    let mouse_wheel_amplifying = 3.50;
    brush.brush_size += mouse_wheel_diff * mouse_wheel_amplifying;
}

fn add_text_formatting(layout: &mut Layout, ui: &WhiteboardUi, canvas: &Canvas, state: &State, rl: &RaylibHandle) {
    if !ui.is_clean() && let Some(draft) = canvas.text() && let Some(at) = draft.text.position {
        let anchor = rl.get_world_to_screen2D(at, state.camera);
        let height = state.text_size.0 as f32 * draft.text.scale * state.camera.zoom;
        layout.add_text_formatting(anchor, height, draft.pending_format());
    }
}

fn apply_mouse_wheel_text_size(mouse_wheel_diff: f32, current_text_size: &mut TextSize) {
    if mouse_wheel_diff == 0. { return; }
    let step = (mouse_wheel_diff.abs().round() as u32).max(1);
    if mouse_wheel_diff > 0.0 {
        current_text_size.0 = current_text_size.0.saturating_add(step);
    } else if mouse_wheel_diff < 0.0 {
        current_text_size.0 = current_text_size.0.saturating_sub(step).max(10);
    }
}

fn clamp_brush_size(brush: &mut Brush) {
    if brush.brush_size < 1.0 {
        brush.brush_size = 1.0;
    }
}

#[derive(Default)]
struct CanvasGesture {
    was_down: bool,
    canvas_owned: bool,
}

impl CanvasGesture {
    fn start(&mut self, down: bool, permitted: bool) -> bool {
        let pressed = down && !self.was_down;
        self.was_down = down;
        if !down || pressed {
            self.canvas_owned = down && permitted;
        }
        pressed && self.canvas_owned
    }
}

#[derive(Default)]
struct OverlayKeys {
    held: HashMap<KeyboardKey, bool>,
    text_enter_down: bool,
}

impl OverlayKeys {
    fn pressed(&mut self, key_down: &impl Fn(KeyboardKey) -> bool, key: KeyboardKey) -> bool {
        let down = key_down(key);
        let was_down = self.held.insert(key, down).unwrap_or(false);
        down && !was_down
    }

    fn text_input(&mut self, key_down: &impl Fn(KeyboardKey) -> bool) -> Option<TextInput> {
        use KeyboardKey::*;
        let select_all = self.pressed(key_down, KEY_A)
            && [
                KEY_LEFT_CONTROL,
                KEY_RIGHT_CONTROL,
                KEY_LEFT_SUPER,
                KEY_RIGHT_SUPER,
            ]
            .into_iter()
            .any(key_down);
        let mut input = None;
        for (key, action) in [
            (KEY_LEFT, TextInput::Left),
            (KEY_RIGHT, TextInput::Right),
            (KEY_UP, TextInput::Up),
            (KEY_DOWN, TextInput::Down),
            (KEY_HOME, TextInput::Home),
            (KEY_END, TextInput::End),
            (KEY_DELETE, TextInput::Delete),
        ] {
            if self.pressed(key_down, key) {
                input = Some(action);
            }
        }
        let shift = key_down(KEY_LEFT_SHIFT) || key_down(KEY_RIGHT_SHIFT);
        let enter = key_down(KEY_ENTER);
        let enter_pressed = enter && !self.text_enter_down;
        self.text_enter_down = enter;
        if enter_pressed {
            Some(if shift { TextInput::Newline } else { TextInput::Commit })
        } else if select_all {
            Some(TextInput::SelectAll)
        } else if key_down(KEY_BACKSPACE) {
            Some(TextInput::Backspace)
        } else {
            input
        }
    }

    fn update(
        &mut self,
        key_down: &impl Fn(KeyboardKey) -> bool,
        ui: &mut WhiteboardUi,
        layout: &Layout,
        mode: Mode,
        picker_open: bool,
        escape: bool,
    ) -> Option<UiAction> {
        let tab = self.pressed(key_down, KeyboardKey::KEY_TAB);
        let enter = self.pressed(key_down, KeyboardKey::KEY_ENTER);
        let navigation = mode != Mode::TypingText && !picker_open;
        let backwards =
            key_down(KeyboardKey::KEY_LEFT_SHIFT) || key_down(KeyboardKey::KEY_RIGHT_SHIFT);
        ui.keyboard(
            layout,
            (navigation && tab).then_some(!backwards),
            navigation && enter,
            escape,
        )
    }
}

fn close_color_picker(
    color_picker_info: &mut Option<GuiColorPickerInfo>,
    color_picker_closed_this_frame: &mut bool,
) {
    // TODO: REFACTOR: This also feels like a gui state thing
    *color_picker_info = None;
    *color_picker_closed_this_frame = true;
}

struct ReplayDebugView<'a> {
    state: &'a State,
    events: &'a [AutomationEvent],
    mouse: Vector2,
    keys: &'a Shortcuts,
}

fn draw_replay_debugger(
    drawing: &mut RaylibDrawHandle,
    font: &Font,
    debugger: &mut ReplayDebugger,
    ReplayDebugView {
        state,
        events,
        mouse,
        keys,
    }: ReplayDebugView<'_>,
    tools: &mut DebugTools,
) {
    type ReplayControl = fn(&mut ReplayDebugger, (f32, f32));
    let panel = rrect(
        16,
        drawing.get_screen_height() - 132,
        (drawing.get_screen_width() - 32).min(600),
        116,
    );
    surface(drawing, panel);
    let inspect = debugger.is_paused() || debugger.is_finished();
    if inspect {
        let right = panel.x + panel.width - 12.;
        if gui_button(
            drawing,
            rrect(right - 152., panel.y + 5., 70., 23.),
            if tools.monitor.is_some() {
                "- Stats"
            } else {
                "+ Stats"
            },
        ) {
            tools.toggle_monitor();
        }
        if gui_button(
            drawing,
            rrect(right - 76., panel.y + 5., 76., 23.),
            if tools.bounds { "- Bounds" } else { "+ Bounds" },
        ) {
            tools.bounds = !tools.bounds;
        }
    }
    for (i, line) in debugger.status(state, events).into_iter().enumerate() {
        let width = panel.width - 24. - if inspect && i == 0 { 160. } else { 0. };
        let size = 14. * (width / font.measure_text(&line, 14., 0.).x.max(1.)).min(1.);
        drawing.draw_text_ex(
            font,
            &line,
            rvec2(panel.x + 12., panel.y + 8. + 18. * i as f32),
            size,
            0.,
            if i == 0 { TEXT } else { SECONDARY },
        );
    }
    let progress = if debugger.is_finished() {
        1.
    } else {
        debugger.scheduled_frame().map_or(0., |n| {
            (n as f32 + 1.) / (events.last().map_or(0, AutomationEvent::frame) as f32 + 1.)
        })
    };
    let track = rrect(panel.x + 12., panel.y + 64., panel.width - 24., 3.);
    drawing.draw_rectangle_rec(track, crate::gui::BORDER);
    drawing.draw_rectangle_rec(
        Rectangle {
            width: track.width * progress,
            ..track
        },
        crate::gui::FOCUS,
    );

    if debugger.is_paused() {
        let buttons: [(&str, ReplayCommand, ReplayControl); 4] = [
            (
                "Frame",
                ReplayCommand::StepFrame,
                ReplayDebugger::step_frame_from_ui,
            ),
            (
                "Event",
                ReplayCommand::StepEvent,
                ReplayDebugger::step_event_from_ui,
            ),
            (
                "Stroke",
                ReplayCommand::StepStroke,
                ReplayDebugger::step_mouse_stroke_from_ui,
            ),
            (
                "Continue",
                ReplayCommand::ToggleContinue,
                ReplayDebugger::toggle_continue_from_ui,
            ),
        ];
        let width = (panel.width - 48.0) / 4.0;
        for (index, (label, command, action)) in buttons.into_iter().enumerate() {
            let hint = keys.replay_label(command);
            let label = if hint == "Unbound" {
                label.to_string()
            } else {
                format!("{label} ({hint})")
            };
            let bounds = rrect(
                panel.x + 12.0 + index as f32 * (width + 8.0),
                panel.y + 74.0,
                width,
                34.0,
            );
            if gui_button(drawing, bounds, &label) {
                action(debugger, (mouse.x, mouse.y));
            }
        }
    } else {
        let hint = keys.replay_label(ReplayCommand::ToggleContinue);
        let message = if debugger.is_running() && hint != "Unbound" {
            format!("Running / {hint} to pause")
        } else if debugger.is_running() {
            "Running".into()
        } else if debugger.is_finished() {
            "Replay complete / close the window to exit".into()
        } else {
            "Completing step...".into()
        };
        drawing.draw_text_ex(
            font,
            &message,
            rvec2(panel.x + 12.0, panel.y + 84.0),
            14.0,
            0.0,
            TEXT,
        );
    }
}
