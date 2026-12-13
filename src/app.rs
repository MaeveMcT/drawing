use crate::gui::{
    debug_draw_center_crosshair, draw_color_dropper_icon, draw_color_dropper_preview,
    draw_color_picker, style_widgets, surface, SECONDARY, TEXT,
};
use crate::replay::{
    debug_replay_after_frame, load_replay, play_replay, replay_inputs, ReplayDebugger,
};
use crate::whiteboard_ui::{Layout, UiAction, WhiteboardUi};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use log::{debug, error};
use raylib::{
    automation::AutomationEvent,
    prelude::{Vector2, *},
};
use serde::{Deserialize, Serialize};
use slotmap::{new_key_type, SlotMap};
use std::{
    cmp,
    collections::HashMap,
    fmt::Display,
    path::PathBuf,
    thread,
    time::{self, Duration, Instant},
};

use crate::input::{
    execute_press_command, get_char_pressed, paste_clipboard, process_key_down_events,
    process_key_pressed_events,
};
use crate::render::{
    draw_bounding_boxes, draw_brush_marker, draw_stroke, draw_thing, draw_thing_at_offset,
};
use crate::state::{ForegroundColor, State, TextColor, TextSize};
use crate::{gui::debug_draw_info, input::append_input_to_working_text};

pub const RECORDING_OUTPUT_PATH: &str = "recording.rae";

#[derive(Debug)]
pub struct TestSettings {
    pub save_after_replay: bool,
    pub save_path: Option<PathBuf>,
    pub snapshot_path: Option<PathBuf>,
    pub debug_replay: bool,
    pub quit_after_replay: bool,
}

pub fn run(replay_path: Option<PathBuf>, test_options: Option<TestSettings>) {
    let keymap = default_keymap();
    let mut debugging = false;

    let mut screen_width = 1280;
    let mut screen_height = 720;

    let (mut rl, rl_thread) = raylib::init()
        .size(screen_width, screen_height)
        .resizable()
        .title("Draw app")
        .build();
    rl.set_window_min_size(480, 360);
    rl.set_exit_key(None);
    let ui_font = rl
        .load_font_from_memory(
            &rl_thread,
            ".ttf",
            include_bytes!("../assets/ibm-plex-sans-regular.ttf"),
            28,
            None,
        )
        .expect("Could not load IBM Plex Sans");
    style_widgets(&mut rl, &ui_font);

    let mut replay_debugger = test_options
        .as_ref()
        .filter(|options| options.debug_replay)
        .map(|_| ReplayDebugger::new());

    let mut automation_events_list = rl.load_automation_event_list(None);
    rl.set_automation_event_list(&mut automation_events_list);
    let mut automation_events = automation_events_list.events();

    let color_picker_scaling_factor = 4; // TODO: Make other GUI things scalable.
                                         // TODO: Configurable scaling

    let color_dropper_icon_bytes = include_bytes!("../assets/color-dropper.png").to_vec();
    let color_dropper_icon_image = Image::load_image_from_mem(".png", &color_dropper_icon_bytes)
        .expect("Couldn't create color dropper icon from packaged color dropper image");
    let color_dropper_icon = rl
        .load_texture_from_image(&rl_thread, &color_dropper_icon_image)
        .expect("Couldn't find color dropper icon file");
    let color_dropper_width = color_dropper_icon.width(); // REFACTOR: Will want something similar
                                                          // for other tool icons
    let color_dropper_height = color_dropper_icon.height();
    let color_dropper_scaled_width = color_dropper_width * color_picker_scaling_factor;
    let color_dropper_scaled_height = color_dropper_height * color_picker_scaling_factor;
    let color_dropper_source_rect = rrect(0, 0, color_dropper_width, color_dropper_height);

    let target_fps = 60;
    let seconds_per_frame = 1.0 / target_fps as f32;
    let duration_per_frame = time::Duration::from_secs_f32(seconds_per_frame);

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
        things: SlotMap::with_key(),
        undo_actions: Vec::new(),
        redo_actions: Vec::new(),
        things_graveyard: SlotMap::with_key(),
        output_path: None,
        camera,
        background_color: Default::default(),
        foreground_color: Default::default(),
        mode: Mode::UsingTool(Tool::Brush),
        mouse_pos: rvec2(0, 0),
        text_size: TextSize(50),
        text_color: Default::default(),
        is_recording_inputs: false,
        is_playing_inputs: false,
        current_play_frame: 0,
        play_frame_counter: 0,
        selected_things: vec![],
        mouse_drag_box: None,
        replay_text_input: vec![],
        locations: Vec::new(),
    };

    state.locations.push(rvec2(500, 500));
    state.locations.push(rvec2(1500, 500));
    state.locations.push(rvec2(3500, 500));

    let mut ui = WhiteboardUi::default();

    if let Some(replay_path) = replay_path {
        if let Some(()) = load_replay(
            &replay_path,
            &rl,
            &mut automation_events_list,
            &mut automation_events,
        ) {
            play_replay(&mut state);
        } else {
            error!("Could not load replay")
        }
    }

    let mut is_drawing = false;
    let mut working_stroke = Stroke::new(ForegroundColor::default().0, brush.brush_size);
    let mut working_text: Option<Text> = None;
    let mut working_move: Option<(Vector2, Vector2)> = None;
    let mut working_resize: Option<WorkingResize> = None;
    let mut image_textures: HashMap<ThingKey, (usize, Texture2D)> = HashMap::new();
    let mut last_mouse_pos = if replay_debugger.is_some() {
        state.mouse_pos
    } else {
        rl.get_mouse_position()
    };

    let mut color_picker_info: Option<GuiColorPickerInfo> = None;

    let font = rl.get_font_default();

    let mut time_since_last_text_deletion = Duration::ZERO;
    let delay_between_text_deletions = Duration::from_millis(100); // TODO: Make user configurable

    let mut processed_press_commands: HashMap<PressCommand, bool> = keymap
        .on_press
        .iter()
        .map(|entry| (entry.1, false))
        .collect();
    let mut paste_was_processed = false;

    let mut canvas_left_was_down = false;
    let mut left_was_down = false;
    let mut middle_gesture = CanvasGesture::default();
    let mut right_gesture = CanvasGesture::default();
    let mut overlay_keys = OverlayKeys::default();
    while !rl.window_should_close() {
        let delta_time = rl.get_frame_time();
        let current_fps = rl.get_fps();

        if let Some(debugger) = replay_debugger.as_mut() {
            if rl.is_key_pressed(KeyboardKey::KEY_F5) {
                debugger.toggle_continue();
            } else if rl.is_key_pressed(KeyboardKey::KEY_F6) {
                debugger.step_frame();
            } else if rl.is_key_pressed(KeyboardKey::KEY_F7) {
                debugger.step_event();
            } else if rl.is_key_pressed(KeyboardKey::KEY_F8) {
                debugger.step_mouse_stroke();
            }
        }
        let did_simulate = replay_debugger
            .as_ref()
            .is_none_or(ReplayDebugger::should_simulate);
        // TODO: Hotkey configuration
        // TODO(reece): Have zoom follow the cursor i.e zoom into where the cursor is rather than
        // "top left corner"
        // TODO(reece): Improve how the lines look. Make a line renderer or something?
        // TODO(reece): BUG: Brush marker looks like it's a bit off centre from the mouse cursor
        // TODO(reece): Use shaders for line drawing?
        //
        // TODO(reece): Installable so it's searchable as a program
        // TODO(reece): Optimize this so we're not smashing the cpu/gpu whilst doing nothing (only
        // update on user input?)

        let start_time = Instant::now();
        screen_width = rl.get_screen_width();
        screen_height = rl.get_screen_height();
        state.camera.offset = rvec2(screen_width / 2, screen_height / 2);

        let live_mouse_pos = rl.get_mouse_position();
        let replay_mouse_pos = replay_debugger.as_ref().map(|debugger| {
            let (x, y) = debugger.mouse_position();
            rvec2(x, y)
        });
        let simulated_mouse_pos = replay_mouse_pos.unwrap_or(live_mouse_pos);
        let mouse_drawing_pos = rl.get_screen_to_world2D(simulated_mouse_pos, state.camera);

        let layout = ui.layout(screen_width, screen_height, &state, &brush);
        let over_ui = layout.contains(simulated_mouse_pos);
        let mut picker_owned = false;

        let pixel_color_at_mouse_pos =
            if state.mode == Mode::UsingTool(Tool::ColorPicker) && !over_ui {
                rl.load_image_from_screen(&rl_thread).get_color(
                    simulated_mouse_pos.x.clamp(0.0, (screen_width - 1) as f32) as i32,
                    simulated_mouse_pos.y.clamp(0.0, (screen_height - 1) as f32) as i32,
                )
            } else {
                state.foreground_color.0
            };

        if did_simulate {
            time_since_last_text_deletion += Duration::from_secs_f32(delta_time);
            state.mouse_pos = simulated_mouse_pos;

            let mut color_picker_closed_this_frame = false;
            let picker_is_open = color_picker_info.is_some()
                || matches!(state.mode, Mode::PickingBackgroundColor(_));
            let left_down = rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT);
            let left_pressed = left_down && !left_was_down;
            left_was_down = left_down;
            let pointer = ui.pointer(&layout, simulated_mouse_pos, left_down, picker_is_open);
            picker_owned = pointer.picker_owned;
            let canvas_left_down = pointer.canvas_down;
            let canvas_left_released = canvas_left_was_down && !canvas_left_down;
            canvas_left_was_down = canvas_left_down;
            let right_pressed = right_gesture.start(
                rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_RIGHT),
                !over_ui,
            );
            middle_gesture.start(
                rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_MIDDLE),
                !over_ui && !picker_is_open,
            );
            let escape_pressed = overlay_keys.pressed(&rl, KeyboardKey::KEY_ESCAPE);
            if escape_pressed && picker_is_open {
                color_picker_info = None;
                if matches!(state.mode, Mode::PickingBackgroundColor(_)) {
                    state.mode = Mode::default();
                }
            } else if escape_pressed && !ui.has_focus() {
                return;
            }
            if !state.using_text_tool_or_typing() && state.mode != Mode::UsingTool(Tool::Brush) {
                color_picker_info = None;
            }
            let keyboard_action = overlay_keys.update(
                &rl,
                &mut ui,
                &layout,
                state.mode,
                picker_is_open,
                escape_pressed,
            );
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

            if right_pressed
                && !canvas_left_down
                && (state.mode == Mode::UsingTool(Tool::Brush) || state.using_text_tool_or_typing())
            {
                color_picker_info = Some(GuiColorPickerInfo::new(
                    state.mouse_pos,
                    screen_width,
                    screen_height,
                ));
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

            let paste_is_down = rl.is_key_down(KeyboardKey::KEY_V)
                && (rl.is_key_down(KeyboardKey::KEY_LEFT_CONTROL)
                    || rl.is_key_down(KeyboardKey::KEY_RIGHT_CONTROL)
                    || rl.is_key_down(KeyboardKey::KEY_LEFT_SUPER)
                    || rl.is_key_down(KeyboardKey::KEY_RIGHT_SUPER));
            let paste_pressed = paste_is_down && !paste_was_processed;
            paste_was_processed = paste_is_down;
            if paste_pressed {
                let text_target = if state.mode == Mode::TypingText {
                    working_text.as_mut()
                } else {
                    None
                };
                paste_clipboard(&mut state, mouse_drawing_pos, text_target);
            }

            match state.mode {
                Mode::UsingTool(tool) => match tool {
                    Tool::Brush => {
                        // TODO: FIXME: Quite easy to accidentally draw when coming out of background
                        // color picker - Maybe a little delay before drawing after clicking off the
                        // picker?

                        if canvas_left_down && color_picker_info.is_none() {
                            if brush.brush_type == BrushType::Deleting {
                                let strokes_to_delete =
                                    state.strokes_within_point(mouse_drawing_pos, brush.brush_size);
                                state.delete_strokes(strokes_to_delete);
                            } else {
                                // Drawing
                                if !is_drawing {
                                    working_stroke =
                                        Stroke::new(state.foreground_color.0, brush.brush_size);
                                    is_drawing = true;
                                }

                                let point = Point {
                                    x: mouse_drawing_pos.x,
                                    y: mouse_drawing_pos.y,
                                };
                                working_stroke.points.push(point);
                            }
                        }
                        if canvas_left_released {
                            dbg!("Left mouse release");
                            // Finished drawing
                            // TODO: FIXME: Do not allow text tool if currently drawing, otherwise we won't be able to end
                            // the brush stroke unless we change back to brush mode
                            if is_drawing {
                                let thing = Thing {
                                    kind: Renderable::Stroke(working_stroke),
                                };
                                state.add_thing_with_undo(thing);
                                working_stroke =
                                    Stroke::new(state.foreground_color.0, brush.brush_size);
                            }
                            is_drawing = false;
                        }
                    }
                    Tool::Text => {
                        if canvas_left_down
                            && color_picker_info.is_none()
                            && !color_picker_closed_this_frame
                        {
                            debug!("Hit left click on text tool");
                            // Start text
                            if working_text.is_none() {
                                working_text = Some(Text {
                                    content: "".to_string(),
                                    position: Some(mouse_drawing_pos),
                                    size: state.text_size,
                                    color: state.text_color,
                                });
                            }
                            state.mode = Mode::TypingText;
                        }
                    }
                    Tool::ColorPicker => {
                        if canvas_left_down {
                            // NOTE: This literally is whatever color is at the screen. This includes
                            // GUI elements! If it gets annoying enough, it can be changed, but this
                            // was simpler
                            state.foreground_color.0 = pixel_color_at_mouse_pos;

                            // TODO: Text colour picking as well
                            state.mode = Mode::UsingTool(Tool::Brush);
                        }
                    }
                    Tool::Selection => {
                        if canvas_left_down {
                            if let Some(drag_box) = state.mouse_drag_box {
                                let drag_box = BoundingBox2D {
                                    min: drag_box.min,
                                    max: rvec2(mouse_drawing_pos.x, mouse_drawing_pos.y),
                                };
                                state.mouse_drag_box = Some(drag_box);
                            } else {
                                let drag_box = BoundingBox2D {
                                    min: rvec2(mouse_drawing_pos.x, mouse_drawing_pos.y),
                                    max: rvec2(mouse_drawing_pos.x, mouse_drawing_pos.y),
                                };
                                state.mouse_drag_box = Some(drag_box);
                            }
                        } else {
                            let mut things_in_selection = vec![];
                            // Gather everything that was in the drag box
                            if let Some(drag_box) = state.mouse_drag_box {
                                for (thing_key, thing) in &state.things {
                                    if let Some(bounding_box) = thing.bounding_box(&font) {
                                        if bounding_box
                                            .rect()
                                            .check_collision_recs(&drag_box.rect())
                                        {
                                            things_in_selection.push(thing_key);
                                        }
                                    }
                                }
                                if !things_in_selection.is_empty() {
                                    state.mode = Mode::UsingTool(Tool::Move);
                                    state.selected_things = things_in_selection;
                                } else {
                                    state.selected_things.clear();
                                };
                            }
                            state.mouse_drag_box = None;
                        }
                    }
                    Tool::Move => {
                        if canvas_left_down {
                            if let Some(resize) = working_resize.as_mut() {
                                let scale = resize_scale(resize, mouse_drawing_pos);
                                state.preview_resize(&mut resize.changes, resize.anchor, scale);
                            } else if let Some(working_move) = working_move.as_mut() {
                                working_move.1 = mouse_drawing_pos;
                            } else {
                                let resize_bounds = resizable_selection_bounds(&state, &font)
                                    .map(|bounds| resize_handle(bounds, state.camera.zoom));
                                if resize_bounds.is_some_and(|handle| {
                                    handle.check_collision_point_rec(mouse_drawing_pos)
                                }) {
                                    if let Some(bounds) = resizable_selection_bounds(&state, &font)
                                    {
                                        working_resize = Some(WorkingResize {
                                            anchor: bounds.min,
                                            diagonal: mouse_drawing_pos - bounds.min,
                                            changes: state
                                                .capture_resize_changes(&state.selected_things),
                                        });
                                    }
                                } else {
                                    working_move = Some((mouse_drawing_pos, mouse_drawing_pos));
                                }
                            }
                        }

                        if canvas_left_released {
                            if let Some(mut resize) = working_resize.take() {
                                let scale = resize_scale(&resize, mouse_drawing_pos);
                                state.preview_resize(&mut resize.changes, resize.anchor, scale);
                                state.commit_resize_with_undo(resize.changes);
                            } else if let Some(working_move) = working_move {
                                let move_diff = working_move.1 - working_move.0;

                                if move_diff.x.abs() > 0.0 || move_diff.y.abs() > 0.0 {
                                    state.move_things_with_undo(
                                        &state.selected_things.clone(),
                                        move_diff,
                                    );
                                }
                            }
                            working_move = None;
                            state.selected_things.clear();
                            state.mode = Mode::UsingTool(Tool::Brush);
                        }
                    }
                },
                Mode::PickingBackgroundColor(color_picker) => {
                    if picker_owned
                        && left_pressed
                        && !color_picker
                            .frame()
                            .check_collision_point_rec(state.mouse_pos)
                    {
                        state.mode = Mode::UsingTool(Tool::Brush);
                    }
                }
                Mode::TypingText => {
                    if rl.is_key_down(KeyboardKey::KEY_BACKSPACE)
                        && time_since_last_text_deletion >= delay_between_text_deletions
                    {
                        if let Some(text) = working_text.as_mut() {
                            let _removed_char = text.content.pop();
                        }
                        time_since_last_text_deletion = Duration::ZERO;
                    }

                    if rl.is_key_down(KeyboardKey::KEY_ENTER) {
                        dbg!("Exiting text tool");
                        if let Some(mut text) = working_text {
                            if !text.content.is_empty() {
                                text.color = state.text_color;
                                text.size = state.text_size;
                                let thing = Thing {
                                    kind: Renderable::Text(text),
                                };
                                state.add_thing_with_undo(thing);
                            }
                        }

                        working_text = None;
                        state.mode = Mode::UsingTool(Tool::Brush);
                        close_color_picker(
                            &mut color_picker_info,
                            &mut color_picker_closed_this_frame,
                        );
                    }

                    let char_pressed = if paste_pressed {
                        None
                    } else if state.is_playing_inputs && !state.replay_text_input.is_empty() {
                        Some(state.replay_text_input.remove(0))
                    } else {
                        get_char_pressed()
                    };

                    // TODO: FIXME: BUG: Raylib's event automation doesn't track chars pressed (probably due to
                    // platform differences). If we relied on key pressed instead, then:
                    //      - We wouldn't be able to differ between uppercase and lowercase (KEY_A
                    //      doesn't tell you if it's lower or uppercase)
                    //      - We'd need to make our own "repeat key" logic, as holding a key looks like
                    //      it only gets 1 key pressed raylib event fired off (makes sense)

                    if let Some(ch) = char_pressed {
                        append_input_to_working_text(
                            ch,
                            &mut working_text,
                            state.text_size,
                            state.text_color,
                        )
                    }
                }
            }

            if state.mode != Mode::TypingText {
                // TODO: FIXME: If these keymaps share keys (like S to move the camera, and ctrl + S to
                // save), then both will actions be triggered. Haven't thought about how to handle
                // that yet
                // Ctrl/Cmd+V must not also trigger the plain-V recording shortcut.
                if !paste_pressed {
                    let toggle_help = process_key_pressed_events(
                        &keymap,
                        &mut debugging,
                        &mut rl,
                        &mut brush,
                        &mut state,
                        &mut processed_press_commands,
                        &mut automation_events_list,
                        &mut automation_events,
                    );
                    if toggle_help {
                        ui.toggle_help();
                    }
                }
                process_key_down_events(
                    &keymap,
                    screen_width,
                    screen_height,
                    &mut rl,
                    &mut brush,
                    &mut state,
                    delta_time,
                );
            }

            if middle_gesture.canvas_owned {
                apply_mouse_drag_to_camera(state.mouse_pos, last_mouse_pos, &mut state.camera);
            }

            let wheel = rl.get_mouse_wheel_move();
            let mouse_wheel_diff = if wheel != 0.0
                && !canvas_left_down
                && (picker_is_open || ui.scroll(&layout, simulated_mouse_pos, wheel))
            {
                0.0
            } else {
                wheel
            };
            if rl.is_key_up(KeyboardKey::KEY_LEFT_CONTROL) {
                apply_mouse_wheel_zoom(mouse_wheel_diff, &mut state.camera);
            }

            if rl.is_key_down(KeyboardKey::KEY_LEFT_CONTROL) {
                if state.mode == Mode::UsingTool(Tool::Brush) {
                    apply_mouse_wheel_brush_size(mouse_wheel_diff, &mut brush);
                }

                if state.mode == Mode::UsingTool(Tool::Text) || state.mode == Mode::TypingText {
                    apply_mouse_wheel_text_size(mouse_wheel_diff, &mut state.text_size);
                }
            }

            match ui_action {
                Some(UiAction::Command(PressCommand::ToggleKeymapWindow)) => ui.toggle_help(),
                Some(UiAction::Command(command)) if state.mode != Mode::TypingText => {
                    color_picker_info = None;
                    execute_press_command(
                        command,
                        &mut debugging,
                        &mut rl,
                        &mut brush,
                        &mut state,
                        &mut automation_events_list,
                        &mut automation_events,
                    );
                }
                Some(UiAction::ToggleDock) => ui.toggle_dock(),
                Some(UiAction::ToggleLocations) => ui.toggle_locations(),
                Some(UiAction::ToggleClean) => {
                    ui.toggle_clean();
                    color_picker_info = None;
                    if matches!(state.mode, Mode::PickingBackgroundColor(_)) {
                        state.mode = Mode::default();
                    }
                }
                Some(UiAction::JumpLocation(index)) => {
                    if let Some(location) = state.locations.get(index) {
                        state.camera.target = *location;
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
                Some(UiAction::AdjustToolSize(delta)) => {
                    if state.using_text_tool_or_typing() {
                        apply_mouse_wheel_text_size(delta, &mut state.text_size);
                        state.text_size.0 = state.text_size.0.max(1);
                    } else if state.mode == Mode::UsingTool(Tool::Brush) {
                        brush.brush_size += delta;
                    }
                }
                Some(UiAction::Zoom(delta)) => apply_mouse_wheel_zoom(delta, &mut state.camera),
                Some(UiAction::ResetZoom) => state.camera.zoom = 1.0,
                _ => {}
            }
            if let Mode::PickingBackgroundColor(picker) = &mut state.mode {
                picker.fit(screen_width, screen_height);
            }
            if let Some(picker) = &mut color_picker_info {
                picker.fit(screen_width, screen_height);
            }

            clamp_brush_size(&mut brush);
            clamp_camera_zoom(&mut state.camera);

            last_mouse_pos = state.mouse_pos;
        }

        let camera_view_boundary = rrect(
            state.camera.offset.x / state.camera.zoom + state.camera.target.x
                - screen_width as f32 / state.camera.zoom,
            state.camera.offset.y / state.camera.zoom + state.camera.target.y
                - (screen_height as f32 / state.camera.zoom),
            screen_width as f32 / state.camera.zoom,
            screen_height as f32 / state.camera.zoom,
        );

        sync_image_textures(&mut image_textures, &state.things, &mut rl, &rl_thread);

        {
            let mut drawing = rl.begin_drawing(&rl_thread);
            {
                let mut drawing_camera = drawing.begin_mode2D(state.camera);

                drawing_camera.clear_background(state.background_color.0);

                // Render from back to front. Each pass preserves insertion order within its layer
                // and avoids allocating or sorting a render list every frame.
                for layer in RENDER_LAYERS {
                    for (thing_key, thing) in &state.things {
                        if thing.kind.render_layer() != layer {
                            continue;
                        }

                        let is_dragging_selected = state.mode == Mode::UsingTool(Tool::Move)
                            && working_move.is_some()
                            && state.selected_things.contains(&thing_key);
                        if !is_dragging_selected
                            && is_thing_in_camera_view(&camera_view_boundary, thing)
                        {
                            draw_thing(
                                &mut drawing_camera,
                                thing,
                                image_textures.get(&thing_key).map(|(_, texture)| texture),
                            );
                        }
                    }
                }

                // Debug and selection decoration are overlays and should not be covered by content.
                if debugging && !ui.is_clean() {
                    draw_bounding_boxes(&state.things, &mut drawing_camera, &font);
                }
                if working_move.is_none() {
                    for selected_key in &state.selected_things {
                        if let Some(thing) = state.things.get(*selected_key) {
                            if let Some(bounds) = thing.bounding_box(&font) {
                                drawing_camera.draw_rectangle_lines_ex(
                                    bounds.rect(),
                                    1.0,
                                    Color::DARKRED,
                                );
                            }
                        }
                    }
                }

                if let Some(drag_box) = state.mouse_drag_box {
                    drawing_camera.draw_rectangle_lines_ex(drag_box.rect(), 1.0, Color::TEAL);
                }

                // Draw move preview when dragging selected items
                if state.mode == Mode::UsingTool(Tool::Move) {
                    if let Some(working_move) = working_move {
                        let move_diff = working_move.1 - working_move.0;

                        // Keep the same back-to-front ordering in the move preview.
                        for layer in RENDER_LAYERS {
                            for selected_key in &state.selected_things {
                                if let Some(thing) = state.things.get(*selected_key) {
                                    if thing.kind.render_layer() == layer {
                                        draw_thing_at_offset(
                                            &mut drawing_camera,
                                            thing,
                                            move_diff,
                                            image_textures
                                                .get(selected_key)
                                                .map(|(_, texture)| texture),
                                        );
                                    }
                                }
                            }
                        }

                        // Draw bounding boxes for the preview
                        for selected_key in &state.selected_things {
                            if let Some(thing) = state.things.get(*selected_key) {
                                if let Some(mut bbox) = thing.bounding_box(&font) {
                                    // Offset the bounding box to show preview position
                                    bbox.min.x += move_diff.x;
                                    bbox.min.y += move_diff.y;
                                    bbox.max.x += move_diff.x;
                                    bbox.max.y += move_diff.y;
                                    drawing_camera.draw_rectangle_lines_ex(
                                        bbox.rect(),
                                        1.0,
                                        Color::LIME,
                                    );
                                }
                            }
                        }
                    }

                    if working_move.is_none() {
                        if let Some(bounds) = resizable_selection_bounds(&state, &font) {
                            drawing_camera.draw_rectangle_rec(
                                resize_handle(bounds, state.camera.zoom),
                                Color::DARKRED,
                            );
                        }
                    }
                }

                // TODO: Do we want to treat the working_stroke as a special case to draw?
                draw_stroke(
                    &mut drawing_camera,
                    &working_stroke,
                    working_stroke.brush_size,
                );

                // Draw "world space" GUI elements for the current mode
                if state.mode == Mode::UsingTool(Tool::Brush)
                    && (!over_ui || canvas_left_was_down)
                    && color_picker_info.is_none()
                {
                    draw_brush_marker(&mut drawing_camera, mouse_drawing_pos, &brush);
                }

                if state.mode == Mode::UsingTool(Tool::Text) && !over_ui {
                    drawing_camera.draw_text(
                        "Your text here",
                        mouse_drawing_pos.x as i32,
                        mouse_drawing_pos.y as i32,
                        state.text_size.0 as i32,
                        state.text_color.0,
                    );
                }

                if let Some(working_text) = &working_text {
                    if let Some(pos) = working_text.position {
                        drawing_camera.draw_text(
                            &working_text.content,
                            pos.x as i32,
                            pos.y as i32,
                            state.text_size.0 as i32,
                            state.text_color.0,
                        );
                    }
                }

                if debugging && !ui.is_clean() {
                    debug_draw_center_crosshair(
                        &mut drawing_camera,
                        &state,
                        screen_width,
                        screen_height,
                    );
                }
            }

            let layout = ui.layout(screen_width, screen_height, &state, &brush);
            ui.draw(
                &mut drawing,
                &ui_font,
                &layout,
                &state,
                &brush,
                simulated_mouse_pos,
            );

            if state.mode == Mode::UsingTool(Tool::ColorPicker) && !over_ui {
                draw_color_dropper_preview(
                    &mut drawing,
                    state.mouse_pos,
                    screen_height,
                    pixel_color_at_mouse_pos,
                );

                draw_color_dropper_icon(
                    &mut drawing,
                    state.mouse_pos,
                    color_dropper_scaled_width,
                    color_dropper_scaled_height,
                    &color_dropper_icon,
                    color_dropper_source_rect,
                );
            }

            if !did_simulate || !picker_owned {
                drawing.gui_lock();
            }
            if let Mode::PickingBackgroundColor(picker) = state.mode {
                state.background_color.0 = draw_color_picker(
                    &mut drawing,
                    &ui_font,
                    picker,
                    "Canvas color",
                    state.background_color.0,
                );
            } else if let Some(picker) = color_picker_info {
                if state.using_text_tool_or_typing() {
                    state.text_color.0 = draw_color_picker(
                        &mut drawing,
                        &ui_font,
                        picker,
                        "Text color",
                        state.text_color.0,
                    );
                    if let Some(ref mut text) = working_text {
                        text.color = state.text_color;
                    }
                } else if state.mode == Mode::UsingTool(Tool::Brush) && !is_drawing {
                    state.foreground_color.0 = draw_color_picker(
                        &mut drawing,
                        &ui_font,
                        picker,
                        "Brush color",
                        state.foreground_color.0,
                    );
                }
            }
            drawing.gui_unlock();

            if debugging && !ui.is_clean() {
                debug_draw_info(
                    &mut drawing,
                    &ui_font,
                    &state,
                    mouse_drawing_pos,
                    current_fps,
                );
            }

            if let Some(debugger) = replay_debugger.as_mut() {
                if did_simulate {
                    drawing.gui_lock();
                }
                draw_replay_debugger(
                    &mut drawing,
                    &ui_font,
                    debugger,
                    &state,
                    &automation_events,
                    live_mouse_pos,
                );
                drawing.gui_unlock();
            }
        }

        let elapsed = start_time.elapsed();
        if elapsed < duration_per_frame {
            let time_to_sleep = duration_per_frame - elapsed;
            thread::sleep(time_to_sleep);
        }

        if let Some(debugger) = replay_debugger.as_mut() {
            if debug_replay_after_frame(
                debugger,
                did_simulate,
                rl.is_mouse_button_down(MouseButton::MOUSE_BUTTON_LEFT),
                &mut state,
                &test_options,
                &automation_events,
            ) {
                return;
            }
            if debugger.should_simulate() {
                let (x, y) = debugger.mouse_position();
                rl.set_mouse_position(rvec2(x, y));
                debugger.restore_held_input();
            } else if let Some((x, y)) = debugger.take_user_mouse_position_to_restore() {
                rl.set_mouse_position(rvec2(x, y));
            }
        } else if state.is_playing_inputs
            && replay_inputs(&mut state, &test_options, &automation_events)
        {
            return;
        }
    }
}

const RESIZE_HANDLE_SCREEN_SIZE: f32 = 14.0;

struct WorkingResize {
    anchor: Vector2,
    diagonal: Vector2,
    changes: Vec<ResizeChange>,
}

fn resizable_selection_bounds(state: &State, font: &WeakFont) -> Option<BoundingBox2D> {
    state
        .selected_things
        .iter()
        .filter_map(|key| state.things.get(*key))
        .filter(|thing| matches!(thing.kind, Renderable::Text(_) | Renderable::Image(_)))
        .filter_map(|thing| thing.bounding_box(font))
        .fold(None::<BoundingBox2D>, |combined, bounds| {
            Some(match combined {
                None => bounds,
                Some(combined) => BoundingBox2D {
                    min: rvec2(
                        combined.min.x.min(bounds.min.x),
                        combined.min.y.min(bounds.min.y),
                    ),
                    max: rvec2(
                        combined.max.x.max(bounds.max.x),
                        combined.max.y.max(bounds.max.y),
                    ),
                },
            })
        })
}

fn resize_handle(bounds: BoundingBox2D, zoom: f32) -> Rectangle {
    let size = RESIZE_HANDLE_SCREEN_SIZE / zoom;
    rrect(
        bounds.max.x - size / 2.0,
        bounds.max.y - size / 2.0,
        size,
        size,
    )
}

fn resize_scale(resize: &WorkingResize, mouse_position: Vector2) -> f32 {
    let current_diagonal = mouse_position - resize.anchor;
    let denominator = resize.diagonal.x.powi(2) + resize.diagonal.y.powi(2);
    if denominator <= f32::EPSILON {
        return 1.0;
    }

    ((current_diagonal.x * resize.diagonal.x + current_diagonal.y * resize.diagonal.y)
        / denominator)
        .max(0.05)
}

fn sync_image_textures(
    textures: &mut HashMap<ThingKey, (usize, Texture2D)>,
    things: &Things,
    rl: &mut RaylibHandle,
    thread: &RaylibThread,
) {
    textures.retain(|key, _| {
        matches!(
            things.get(*key).map(|thing| &thing.kind),
            Some(Renderable::Image(_))
        )
    });

    for (key, thing) in things {
        let Renderable::Image(canvas_image) = &thing.kind else {
            continue;
        };
        // SlotMap keys can be reused when a different drawing is loaded. The allocation identity
        // lets us invalidate that key without hashing every embedded image on every frame.
        let data_identity = canvas_image.png_data.as_ptr() as usize;
        if textures
            .get(&key)
            .is_some_and(|(cached_identity, _)| *cached_identity == data_identity)
        {
            continue;
        }

        let image = match Image::load_image_from_mem(".png", &canvas_image.png_data) {
            Ok(image) => image,
            Err(err) => {
                error!("Could not decode pasted image: {err}");
                continue;
            }
        };
        match rl.load_texture_from_image(thread, &image) {
            Ok(texture) => {
                textures.insert(key, (data_identity, texture));
            }
            Err(err) => error!("Could not upload pasted image to the GPU: {err}"),
        }
    }
}

fn apply_mouse_drag_to_camera(mouse_pos: Vector2, last_mouse_pos: Vector2, camera: &mut Camera2D) {
    // TODO(reece): Dragging and drawing can be done together at the moment, but it's very jaggy
    let mouse_diff = mouse_pos - last_mouse_pos;
    camera.target.x -= mouse_diff.x / camera.zoom;
    camera.target.y -= mouse_diff.y / camera.zoom;
}

fn apply_mouse_wheel_zoom(mouse_wheel_diff: f32, camera: &mut Camera2D) {
    let mouse_wheel_zoom_dampening = 0.065;
    // TODO: FIXME: This stuff "works" but it's an awful experience. Seems way worse when the window is a
    // smaller portion of the overall screen size due to scaling
    camera.zoom += mouse_wheel_diff * mouse_wheel_zoom_dampening;
}

fn apply_mouse_wheel_brush_size(mouse_wheel_diff: f32, brush: &mut Brush) {
    let mouse_wheel_amplifying = 3.50;
    brush.brush_size += mouse_wheel_diff * mouse_wheel_amplifying;
}

fn apply_mouse_wheel_text_size(mouse_wheel_diff: f32, current_text_size: &mut TextSize) {
    // TODO: FIXME: Decreasing text size can be different from increasing text size due to text
    // size being a float. It might be easier if we treat text size as a float, then cast down when
    // we need it to draw. Idk if that 'makes sense' as a float, but it would make working with it
    // easier

    // TODO: FIXME: Scrolling to change text size feels really shitty as the text size gets larger
    let new_size_diff = cmp::max(mouse_wheel_diff as u32, 1);

    if mouse_wheel_diff == 0.0 {
        return;
    }

    if mouse_wheel_diff > 0.0 {
        current_text_size.0 = current_text_size.0.saturating_add(new_size_diff)
    } else {
        current_text_size.0 = current_text_size.0.saturating_sub(new_size_diff)
    }
}

fn clamp_camera_zoom(camera: &mut Camera2D) {
    camera.zoom = camera.zoom.clamp(0.1, 10.0);
}

fn clamp_brush_size(brush: &mut Brush) {
    if brush.brush_size < 1.0 {
        brush.brush_size = 1.0;
    }
}

fn is_thing_in_camera_view(camera_boundary: &Rectangle, thing: &Thing) -> bool {
    match &thing.kind {
        Renderable::Image(image) => camera_boundary.check_collision_recs(&image.rect),
        Renderable::Text(text) => text.position.is_some_and(|position| {
            let approximate_bounds = rrect(
                position.x,
                position.y,
                (text.size.0 as usize * text.content.len()) as f32,
                text.size.0 as f32,
            );
            camera_boundary.check_collision_recs(&approximate_bounds)
        }),
        Renderable::Stroke(stroke) => is_stroke_in_camera_view(camera_boundary, stroke),
    }
}

fn is_stroke_in_camera_view(camera_boundary: &Rectangle, stroke: &Stroke) -> bool {
    for point in &stroke.points {
        if camera_boundary.check_collision_point_rec(point) {
            return true;
        }
    }
    return false;
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Point {
    pub x: f32,
    pub y: f32,
}

impl From<&Point> for ffi::Vector2 {
    fn from(val: &Point) -> Self {
        ffi::Vector2 { x: val.x, y: val.y }
    }
}

impl Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let display_str = format!("{},{}", self.x, self.y);
        f.write_str(&display_str)
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Stroke {
    pub points: Vec<Point>,
    pub color: Color,
    pub brush_size: f32,
    // TODO(reece): Could store the brush used in the stroke so we know the parameters of each
    // stroke
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub enum Renderable {
    Stroke(Stroke),
    Text(Text),
    Image(CanvasImage),
}

#[derive(Clone, Copy, PartialEq)]
enum RenderLayer {
    Image,
    Text,
    Stroke,
}

const RENDER_LAYERS: [RenderLayer; 3] =
    [RenderLayer::Image, RenderLayer::Text, RenderLayer::Stroke];

impl Renderable {
    fn render_layer(&self) -> RenderLayer {
        match self {
            Self::Image(_) => RenderLayer::Image,
            Self::Text(_) => RenderLayer::Text,
            Self::Stroke(_) => RenderLayer::Stroke,
        }
    }
}

/// A pasted image is positioned and selected like every other renderable. The compressed PNG is
/// embedded in the drawing so a save remains a single portable file; only the GPU texture is kept
/// outside serialized state.
#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct CanvasImage {
    pub rect: Rectangle,
    #[serde(with = "base64_bytes")]
    pub png_data: Vec<u8>,
}

mod base64_bytes {
    use super::*;
    use serde::de::Error as _;

    pub fn serialize<S>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&BASE64.encode(bytes))
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Vec<u8>, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let encoded = String::deserialize(deserializer)?;
        BASE64.decode(encoded).map_err(D::Error::custom)
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Thing {
    pub kind: Renderable,
}

#[derive(Debug, Copy, Clone)]
pub struct BoundingBox2D {
    // Looks like Raylib doesn't like negative widths or heights for rectangle
    // drawing https://github.com/raysan5/raylib/issues/671, so we just keep track of the points
    // that we can convert to a rectangle later
    pub min: Vector2,
    pub max: Vector2,
}

impl BoundingBox2D {
    pub fn rect(&self) -> Rectangle {
        let x = self.min.x.min(self.max.x);
        let y = self.min.y.min(self.max.y);
        let width = (self.min.x - self.max.x).abs();
        let height = (self.min.y - self.max.y).abs();

        Rectangle {
            x,
            y,
            width,
            height,
        }
    }
}

impl Thing {
    pub fn bounding_box(&self, font: &raylib::text::WeakFont) -> Option<BoundingBox2D> {
        match &self.kind {
            Renderable::Stroke(stroke) => {
                let (min_x, max_x, min_y, max_y) = stroke.points.iter().fold(
                    (
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                    ),
                    |(min_x, max_x, min_y, max_y), point| {
                        (
                            min_x.min(point.x),
                            max_x.max(point.x),
                            min_y.min(point.y),
                            max_y.max(point.y),
                        )
                    },
                );

                return Some(BoundingBox2D {
                    min: rvec2(min_x, min_y),
                    max: rvec2(max_x, max_y),
                });
            }
            Renderable::Text(text) => {
                if let Some(position) = text.position {
                    let c_text = std::ffi::CString::new(text.content.as_str()).unwrap();
                    let ffi_font: &raylib::ffi::Font = font.as_ref();
                    let text_dimensions = unsafe {
                        raylib::ffi::MeasureTextEx(
                            *ffi_font,
                            c_text.as_ptr(),
                            text.size.0 as f32,
                            0.0,
                        )
                    };

                    // Add a proportional buffer to the measured dimensions. Bounding box is too
                    // small in longer strings otherwise.
                    // This scales with the actual text size, not a fixed amount
                    let width_buffer = text_dimensions.x * 0.25;

                    return Some(BoundingBox2D {
                        min: position,
                        max: rvec2(
                            position.x + text_dimensions.x + width_buffer,
                            position.y + text_dimensions.y,
                        ),
                    });
                }
                None
            }
            Renderable::Image(image) => Some(BoundingBox2D {
                min: rvec2(image.rect.x, image.rect.y),
                max: rvec2(
                    image.rect.x + image.rect.width,
                    image.rect.y + image.rect.height,
                ),
            }),
        }
    }
}

impl Stroke {
    pub fn new(color: Color, brush_size: f32) -> Self {
        let default_num_of_points = 30;
        Stroke {
            points: Vec::with_capacity(default_num_of_points),
            color,
            brush_size,
        }
    }
}

// TODO: things and things_graveyard should have different key types probably
new_key_type! { pub(crate) struct ThingKey; }
pub(crate) type Things = SlotMap<ThingKey, Thing>;

new_key_type! { pub(crate) struct TextKey; }
#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
pub(crate) enum ResizeGeometry {
    Text { position: Vector2, size: TextSize },
    Image { rect: Rectangle },
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
pub(crate) struct ResizeChange {
    pub key: ThingKey,
    pub before: ResizeGeometry,
    pub after: ResizeGeometry,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) enum Action {
    AddThing(ThingKey),
    RemoveThing(ThingKey),
    MoveThings(Vec<ThingKey>, Vector2),
    ResizeThings(Vec<ResizeChange>),
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
pub(crate) struct Text {
    pub content: String,
    pub position: Option<Vector2>,
    #[serde(default)]
    pub size: TextSize,
    #[serde(default)]
    pub color: TextColor,
    // TODO: Add support for different fonts per text
}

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

fn default_keymap() -> Keymap {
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

pub(crate) struct Brush {
    pub brush_type: BrushType,
    pub brush_size: f32,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy)]
pub(crate) enum BrushType {
    Drawing,
    Deleting,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy)]
pub(crate) enum Tool {
    Brush,
    Text,
    ColorPicker,
    Selection,
    Move,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(crate) enum Mode {
    UsingTool(Tool),
    PickingBackgroundColor(GuiColorPickerInfo),
    TypingText,
}

impl Default for Mode {
    fn default() -> Self {
        Self::UsingTool(Tool::Brush)
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub(crate) struct GuiColorPickerInfo {
    pub bounds: Rectangle,
}

impl GuiColorPickerInfo {
    pub(crate) fn new(position: Vector2, width: i32, height: i32) -> Self {
        let mut picker = Self {
            bounds: rrect(position.x - 50.0, position.y - 50.0, 100.0, 100.0),
        };
        picker.fit(width, height);
        picker
    }

    fn fit(&mut self, width: i32, height: i32) {
        let frame = self.frame();
        self.bounds.x += frame
            .x
            .clamp(8.0, (width as f32 - frame.width - 8.0).max(8.0))
            - frame.x;
        self.bounds.y += frame
            .y
            .clamp(8.0, (height as f32 - frame.height - 8.0).max(8.0))
            - frame.y;
    }

    pub(crate) fn frame(&self) -> Rectangle {
        rrect(self.bounds.x - 12.0, self.bounds.y - 36.0, 156.0, 148.0)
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
}

impl OverlayKeys {
    fn pressed(&mut self, rl: &RaylibHandle, key: KeyboardKey) -> bool {
        let down = rl.is_key_down(key);
        let was_down = self.held.insert(key, down).unwrap_or(false);
        down && !was_down
    }

    fn update(
        &mut self,
        rl: &RaylibHandle,
        ui: &mut WhiteboardUi,
        layout: &Layout,
        mode: Mode,
        picker_open: bool,
        escape: bool,
    ) -> Option<UiAction> {
        let tab = self.pressed(rl, KeyboardKey::KEY_TAB);
        let enter = self.pressed(rl, KeyboardKey::KEY_ENTER);
        let clean = self.pressed(rl, KeyboardKey::KEY_F2);
        let locations = self.pressed(rl, KeyboardKey::KEY_F3);
        let dock = self.pressed(rl, KeyboardKey::KEY_F4);
        if clean {
            return Some(UiAction::ToggleClean);
        }
        if locations {
            return Some(UiAction::ToggleLocations);
        }
        if dock {
            return Some(UiAction::ToggleDock);
        }
        let navigation = mode != Mode::TypingText && !picker_open;
        let backwards = rl.is_key_down(KeyboardKey::KEY_LEFT_SHIFT)
            || rl.is_key_down(KeyboardKey::KEY_RIGHT_SHIFT);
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

fn draw_replay_debugger(
    drawing: &mut RaylibDrawHandle,
    font: &Font,
    debugger: &mut ReplayDebugger,
    state: &State,
    events: &[AutomationEvent],
    mouse: Vector2,
) {
    type ReplayControl = fn(&mut ReplayDebugger, (f32, f32));
    let panel = rrect(
        16,
        drawing.get_screen_height() - 112,
        (drawing.get_screen_width() - 32).min(560),
        96,
    );
    surface(drawing, panel);
    drawing.draw_text_ex(
        font,
        "Replay debugger",
        rvec2(panel.x + 12.0, panel.y + 8.0),
        14.0,
        0.0,
        TEXT,
    );
    let mut status = debugger.status(state, events);
    while font.measure_text(&status, 13.0, 0.0).x > panel.width - 24.0 {
        status.pop();
    }
    drawing.draw_text_ex(
        font,
        &status,
        rvec2(panel.x + 12.0, panel.y + 27.0),
        13.0,
        0.0,
        SECONDARY,
    );

    if debugger.is_paused() {
        let buttons: [(&str, ReplayControl); 4] = [
            ("Frame (F6)", ReplayDebugger::step_frame_from_ui),
            ("Event (F7)", ReplayDebugger::step_event_from_ui),
            ("Stroke (F8)", ReplayDebugger::step_mouse_stroke_from_ui),
            ("Continue (F5)", ReplayDebugger::toggle_continue_from_ui),
        ];
        let width = (panel.width - 48.0) / 4.0;
        for (index, (label, action)) in buttons.into_iter().enumerate() {
            let bounds = rrect(
                panel.x + 12.0 + index as f32 * (width + 8.0),
                panel.y + 50.0,
                width,
                34.0,
            );
            if drawing.gui_button(bounds, label) {
                action(debugger, (mouse.x, mouse.y));
            }
        }
    } else {
        let message = if debugger.is_running() {
            "Running / F5 to pause"
        } else if debugger.is_finished() {
            "Replay complete / close the window to exit"
        } else {
            "Completing step..."
        };
        drawing.draw_text_ex(
            font,
            message,
            rvec2(panel.x + 12.0, panel.y + 61.0),
            14.0,
            0.0,
            TEXT,
        );
    }
}
