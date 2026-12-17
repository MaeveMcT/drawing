use std::path::Path;

use log::{debug, error, info};
use raylib::{
    automation::{AutomationEvent, AutomationEventList},
    ffi, RaylibHandle,
};

use crate::{app::TestSettings, persistence, state::State, test_snapshot};

/// App-specific automation event. `params[0]` contains a Unicode code point.
/// Raylib recordings only capture key states and cannot reproduce text character input.
const INPUT_KEY_UP: u32 = 1;
const INPUT_KEY_DOWN: u32 = 2;
const INPUT_TEXT_CODEPOINT: u32 = 24;
const INPUT_MOUSE_BUTTON_UP: u32 = 5;
const INPUT_MOUSE_BUTTON_DOWN: u32 = 6;
const INPUT_MOUSE_POSITION: u32 = 7;
const INPUT_MOUSE_WHEEL: u32 = 8;
const MOUSE_BUTTON_LEFT: i32 = 0;

fn key_name(code: i32) -> String {
    raylib::core::input::key_from_i32(code)
        .map(|k| format!("{k:?}").trim_start_matches("KEY_").to_string())
        .unwrap_or_else(|| code.to_string())
}
fn button_name(code: i32) -> String {
    match code {
        0 => "Left".into(),
        1 => "Right".into(),
        2 => "Middle".into(),
        _ => format!("Button {code}"),
    }
}

pub(crate) fn describe(event: &AutomationEvent) -> String {
    let [a, b, _, _] = event.params();
    match event.get_type() {
        0 => "No-op".into(),
        INPUT_KEY_DOWN => format!("Key {} down", key_name(a)),
        INPUT_KEY_UP => format!("Key {} up", key_name(a)),
        INPUT_MOUSE_BUTTON_DOWN => format!("{} mouse down", button_name(a)),
        INPUT_MOUSE_BUTTON_UP => format!("{} mouse up", button_name(a)),
        INPUT_MOUSE_POSITION => format!("Move to {a}, {b}"),
        INPUT_MOUSE_WHEEL => format!("Wheel {a}, {b}"),
        INPUT_TEXT_CODEPOINT => match char::from_u32(a as u32) {
            Some(ch) => format!("Type {ch:?}"),
            None => format!("Invalid character {a}"),
        },
        kind => format!("Event {kind}: {:?}", event.params()),
    }
}

pub fn load_replay(
    replay_path: &Path,
    rl: &RaylibHandle,
    automation_events_list: &mut AutomationEventList,
    automation_events: &mut Vec<AutomationEvent>,
) -> Option<()> {
    debug!("Trying to load replay from {:?}", replay_path);
    let loaded_automated_events = rl.load_automation_event_list(Some(replay_path.into()));
    if loaded_automated_events.count() == 0 {
        error!(
            "Couldn't load automated event list from {}, or it was empty",
            replay_path.display()
        );
        return None;
    }

    *automation_events_list = loaded_automated_events;
    rl.set_automation_event_list(automation_events_list);
    rl.set_automation_event_base_frame(0);
    *automation_events = automation_events_list.events();

    info!(
        "Successfully loaded automated event list from {}",
        replay_path.display(),
    );
    Some(())
}

/// Background fixtures may update in-process input, but must not invoke Raylib's
/// window or screenshot automation events.
pub(crate) fn validate_background_events(events: &[AutomationEvent]) -> Result<(), String> {
    let mut previous_frame = 0;
    for event in events {
        let [input, ..] = event.params();
        let valid = match event.get_type() {
            0 | INPUT_MOUSE_POSITION | INPUT_MOUSE_WHEEL | INPUT_TEXT_CODEPOINT => true,
            INPUT_KEY_UP | INPUT_KEY_DOWN => (0..512).contains(&input),
            INPUT_MOUSE_BUTTON_UP | INPUT_MOUSE_BUTTON_DOWN => (0..8).contains(&input),
            _ => false,
        };
        if !valid {
            return Err(format!(
                "Unsupported replay input at frame {}: {}",
                event.frame(),
                describe(event)
            ));
        }
        if event.frame() < previous_frame {
            return Err(format!(
                "Out-of-order replay event at frame {}",
                event.frame()
            ));
        }
        previous_frame = event.frame();
    }
    Ok(())
}

pub fn play_replay(state: &mut State) {
    state.is_playing_inputs = true;
    state.replay_text_input.clear();
    state.current_play_frame = 0;
    state.play_frame_counter = 0;
}

pub fn stop_replay(state: &mut State) {
    state.is_playing_inputs = false;
    state.replay_text_input.clear();
    state.current_play_frame = 0;
    state.play_frame_counter = 0;
}

fn play_event(state: &mut State, event: &AutomationEvent) {
    debug!(
        "Event {:?}: type {:?}",
        state.current_play_frame,
        event.get_type()
    );
    if event.get_type() == INPUT_TEXT_CODEPOINT {
        state.replay_text_input.push(event.params()[0] as u32);
    } else if !matches!(
        event.get_type(),
        INPUT_MOUSE_BUTTON_DOWN | INPUT_MOUSE_BUTTON_UP | INPUT_MOUSE_POSITION | INPUT_MOUSE_WHEEL
    ) {
        // Mouse events are applied together at simulation time, not while
        // scheduling. Leave the polled pointer available to the debugger.
        event.play();
    }
    state.current_play_frame += 1;
}

fn finish_replay(state: &mut State, test_options: &Option<TestSettings>) -> bool {
    stop_replay(state);
    info!("Finished playing replay");

    if let Some(test_options) = test_options {
        if test_options.save_after_replay {
            let save_path = test_options
                .save_path
                .as_deref()
                .expect("clap requires --save-path with --save-after-replay");
            match persistence::save(state, save_path) {
                Ok(_) => info!("Successfully saved to {}", save_path.display()),
                Err(e) => error!("Failed to save to {}: {}", save_path.display(), e),
            }
        }

        if let Some(snapshot_path) = &test_options.snapshot_path {
            if let Err(e) = test_snapshot::save(state, snapshot_path) {
                error!(
                    "Failed to write replay state snapshot to {}: {}",
                    snapshot_path.display(),
                    e
                );
            }
        }

        if test_options.quit_after_replay {
            return true;
        }
    }
    false
}

/// Runs replay at its recorded frame boundaries. Returns true if the program should exit.
pub fn replay_inputs(
    state: &mut State,
    input: &mut RecordedInput,
    test_options: &Option<TestSettings>,
    automation_events: &[AutomationEvent],
) -> bool {
    // This runs after simulation. Events injected below won't be consumed until
    // the next update, so only finish if the queue was already exhausted.
    if state.current_play_frame == automation_events.len() {
        *input = RecordedInput::default();
        input.restore_keys(true);
        input.mouse.apply_buttons();
        return finish_replay(state, test_options);
    }
    input.begin_frame();
    while state.current_play_frame < automation_events.len()
        && state.play_frame_counter == automation_events[state.current_play_frame].frame() as usize
    {
        let event = &automation_events[state.current_play_frame];
        input.observe_event(event);
        play_event(state, event);
    }
    state.play_frame_counter += 1;
    false
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum DebugStep {
    Frame,
    Event,
    MouseStroke,
    Continue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReplayCommand {
    ToggleContinue,
    StepFrame,
    StepEvent,
    StepStroke,
}

impl ReplayCommand {
    pub fn apply(self, debugger: &mut ReplayDebugger) {
        match self {
            Self::ToggleContinue => debugger.toggle_continue(),
            Self::StepFrame => debugger.step_frame(),
            Self::StepEvent => debugger.step_event(),
            Self::StepStroke => debugger.step_mouse_stroke(),
        }
    }
}

/// Replay scheduling state for the in-window debugger. Rendering continues while this is paused;
/// `simulation_needed` permits exactly one application update for each scheduled replay frame.
pub struct ReplayDebugger {
    step: Option<DebugStep>,
    pause_at: Option<usize>,
    scheduled_frame: Option<usize>,
    simulation_needed: bool,
    pause_after_simulation: bool,
    mouse_stroke_started: bool,
    input: RecordedInput,
    pending_finish: bool,
    waiting_for_ui_mouse_release: bool,
    finished: bool,
}

impl ReplayDebugger {
    pub fn new() -> Self {
        Self {
            step: None,
            pause_at: None,
            scheduled_frame: None,
            simulation_needed: false,
            pause_after_simulation: false,
            mouse_stroke_started: false,
            input: RecordedInput::default(),
            pending_finish: false,
            waiting_for_ui_mouse_release: false,
            finished: false,
        }
    }

    pub fn run_to(&mut self, frame: usize) {
        self.pause_at = Some(frame);
        self.step = Some(DebugStep::Continue);
    }

    pub fn scheduled_frame(&self) -> Option<usize> {
        self.scheduled_frame
    }

    pub fn should_simulate(&self) -> bool {
        self.simulation_needed
    }

    pub fn is_running(&self) -> bool {
        self.step == Some(DebugStep::Continue)
    }

    pub fn is_paused(&self) -> bool {
        self.step.is_none() && !self.finished
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    pub fn mouse_position(&self) -> (f32, f32) {
        (
            self.input.mouse.position.0 as f32,
            self.input.mouse.position.1 as f32,
        )
    }

    pub(crate) fn key_down(&self, key: raylib::consts::KeyboardKey) -> bool {
        self.input
            .held_keys
            .get(key as usize)
            .copied()
            .unwrap_or(false)
    }

    pub fn restore_virtual_input(&self, background: bool) {
        // Preserve live debugger shortcuts such as F5 in interactive mode.
        self.input.restore_for_playback(background);
    }

    pub fn step_frame(&mut self) {
        if !self.finished && self.step.is_none() {
            self.step = Some(DebugStep::Frame);
        }
    }

    pub fn step_event(&mut self) {
        if !self.finished && self.step.is_none() {
            self.step = Some(DebugStep::Event);
        }
    }

    pub fn step_mouse_stroke(&mut self) {
        if !self.finished && self.step.is_none() {
            self.step = Some(DebugStep::MouseStroke);
            self.mouse_stroke_started = self.input.mouse.buttons[MOUSE_BUTTON_LEFT as usize];
        }
    }

    pub fn toggle_continue(&mut self) {
        if self.finished {
            return;
        }
        if self.step == Some(DebugStep::Continue) {
            self.step = None;
        } else if self.step.is_none() {
            self.step = Some(DebugStep::Continue);
        }
    }

    pub fn command_from_ui(&mut self, command: ReplayCommand) {
        command.apply(self);
        self.waiting_for_ui_mouse_release = self.step.is_some();
    }

    pub fn status(&self, state: &State, events: &[AutomationEvent]) -> [String; 3] {
        let consumed = if self.finished {
            events.len()
        } else {
            state.current_play_frame
        };
        let mode = match self.step {
            None => "Paused",
            Some(DebugStep::Frame) => "Stepping frame",
            Some(DebugStep::Event) => "Stepping event",
            Some(DebugStep::MouseStroke) => "Stepping mouse stroke",
            Some(DebugStep::Continue) => "Running",
        };
        let mode = if self.finished { "Finished" } else { mode };
        let frame = self
            .scheduled_frame
            .map_or_else(|| "start".into(), |n| n.to_string());
        let end = events.last().map_or(0, AutomationEvent::frame);
        let event_label = |event: Option<&AutomationEvent>| {
            event.map_or_else(
                || "-".into(),
                |event| format!("{}: {}", event.frame(), describe(event)),
            )
        };
        let last = event_label(consumed.checked_sub(1).and_then(|i| events.get(i)));
        let next = event_label(events.get(consumed));
        let held = self.input.held_labels();
        let (x, y) = self.input.mouse.position;
        let stop = self
            .pause_at
            .map(|n| format!("    Break at {n}"))
            .unwrap_or_default();
        [
            format!(
                "{mode}    Frame {frame}/{end}    Events {consumed}/{}{stop}",
                events.len()
            ),
            format!("Last {last}     Next {next}"),
            format!(
                "Pointer {x}, {y}    Held: {}",
                if held.is_empty() {
                    "none".into()
                } else {
                    held.join(" + ")
                }
            ),
        ]
    }
}

/// Recorded input remains held across frames without events. Raylib polls the
/// physical devices when rendering ends, so normal replay reinstates this
/// state before the editor or Raygui reads input for the next simulation.
pub(crate) struct RecordedInput {
    held_keys: [bool; 512],
    mouse: ReplayMouse,
}

impl Default for RecordedInput {
    fn default() -> Self {
        Self {
            held_keys: [false; 512],
            mouse: ReplayMouse::default(),
        }
    }
}

impl RecordedInput {
    fn held_labels(&self) -> Vec<String> {
        self.held_keys
            .iter()
            .enumerate()
            .filter(|(_, held)| **held)
            .map(|(code, _)| key_name(code as i32))
            .chain(
                self.mouse
                    .buttons
                    .iter()
                    .enumerate()
                    .filter(|(_, held)| **held)
                    .map(|(code, _)| format!("{} mouse", button_name(code as i32))),
            )
            .collect()
    }

    fn begin_frame(&mut self) {
        // Unlike buttons and position, scroll deltas never carry over.
        self.mouse.wheel = [0; 4];
    }

    pub(crate) fn restore_for_playback(&self, release_unrecorded_keys: bool) {
        self.mouse.apply();
        self.restore_keys(release_unrecorded_keys);
    }

    fn restore_keys(&self, release_unrecorded_keys: bool) {
        for (key, &held) in self.held_keys.iter().enumerate() {
            let key = key as i32;
            let current = unsafe { ffi::IsKeyDown(key) };
            if held != current && (held || release_unrecorded_keys) {
                play_raw_event(
                    if held { INPUT_KEY_DOWN } else { INPUT_KEY_UP },
                    [key, 0, 0, 0],
                );
            }
        }
    }

    fn observe_event(&mut self, event: &AutomationEvent) {
        self.observe_input(event.get_type(), event.params());
    }

    fn observe_input(&mut self, event_type: u32, params: [i32; 4]) {
        let input = params[0];
        match event_type {
            INPUT_KEY_UP | INPUT_KEY_DOWN if input >= 0 => {
                if let Some(held) = self.held_keys.get_mut(input as usize) {
                    *held = event_type == INPUT_KEY_DOWN;
                }
            }
            INPUT_MOUSE_BUTTON_UP | INPUT_MOUSE_BUTTON_DOWN if input >= 0 => {
                if let Some(held) = self.mouse.buttons.get_mut(input as usize) {
                    *held = event_type == INPUT_MOUSE_BUTTON_DOWN;
                }
            }
            INPUT_MOUSE_WHEEL => self.mouse.wheel = params,
            INPUT_MOUSE_POSITION => {
                self.mouse.position = (input, params[1]);
            }
            _ => {}
        }
    }
}

/// Swap Raylib's local pointer state without warping the OS cursor.
#[derive(Default)]
pub(crate) struct ReplayMouse {
    buttons: [bool; 8],
    position: (i32, i32),
    wheel: [i32; 4],
}

impl ReplayMouse {
    pub fn capture_live() -> Self {
        let p = unsafe { ffi::GetMousePosition() };
        Self {
            buttons: std::array::from_fn(|i| unsafe { ffi::IsMouseButtonDown(i as i32) }),
            position: (p.x.round() as i32, p.y.round() as i32),
            // Discard live scroll rather than deferring it until a pause.
            wheel: [0; 4],
        }
    }

    pub fn apply(&self) {
        self.apply_buttons();
        play_raw_event(
            INPUT_MOUSE_POSITION,
            [self.position.0, self.position.1, 0, 0],
        );
        play_raw_event(INPUT_MOUSE_WHEEL, self.wheel);
    }

    fn apply_buttons(&self) {
        for (button, &held) in self.buttons.iter().enumerate() {
            let button = button as i32;
            if held != unsafe { ffi::IsMouseButtonDown(button) } {
                play_raw_event(
                    if held {
                        INPUT_MOUSE_BUTTON_DOWN
                    } else {
                        INPUT_MOUSE_BUTTON_UP
                    },
                    [button, 0, 0, 0],
                );
            }
        }
    }
}

fn play_raw_event(event_type: u32, params: [i32; 4]) {
    let event = ffi::AutomationEvent {
        frame: 0,
        type_: event_type,
        params,
    };
    unsafe { ffi::PlayAutomationEvent(event) };
}

/// Schedule debugger events after rendering. They are consumed by exactly one application update
/// on the next window frame. `did_simulate` distinguishes that update from paused render-only frames.
pub fn debug_replay_after_frame(
    debugger: &mut ReplayDebugger,
    did_simulate: bool,
    ui_mouse_button_down: bool,
    state: &mut State,
    test_options: &Option<TestSettings>,
    events: &[AutomationEvent],
) -> bool {
    if did_simulate {
        debugger.simulation_needed = false;
        if debugger.pause_after_simulation {
            debugger.pause_after_simulation = false;
            debugger.step = None;
        }
        if debugger.pending_finish {
            debugger.pending_finish = false;
            debugger.finished = true;
            if finish_replay(state, test_options) {
                return true;
            }
        }
    }

    if debugger.finished || debugger.simulation_needed {
        return false;
    }

    if debugger.waiting_for_ui_mouse_release {
        if !ui_mouse_button_down {
            // Do not schedule on the release frame. Waiting for the next render-only frame keeps
            // the UI click out of Raylib's input state when replay simulation resumes.
            debugger.waiting_for_ui_mouse_release = false;
        }
        return false;
    }

    let Some(step) = debugger.step else {
        return false;
    };

    // Remember the actual simulated frame even when F7 consumes just one
    // of several events sharing that frame, or finish_replay resets State.
    debugger.input.begin_frame();
    debugger.scheduled_frame = Some(state.play_frame_counter);
    match step {
        DebugStep::Frame => {
            while state.current_play_frame < events.len()
                && events[state.current_play_frame].frame() as usize == state.play_frame_counter
            {
                let event = &events[state.current_play_frame];
                debugger.input.observe_event(event);
                play_event(state, event);
            }
            state.play_frame_counter += 1;
            debugger.pause_after_simulation = true;
        }
        DebugStep::Event => {
            if let Some(event) = events.get(state.current_play_frame) {
                let event_frame = event.frame() as usize;
                debugger.scheduled_frame = Some(event_frame);
                state.play_frame_counter = event_frame;
                debugger.input.observe_event(event);
                play_event(state, event);
                if events
                    .get(state.current_play_frame)
                    .is_none_or(|next| next.frame() as usize > event_frame)
                {
                    state.play_frame_counter += 1;
                }
                debugger.pause_after_simulation = true;
            }
        }
        DebugStep::MouseStroke | DebugStep::Continue => {
            while state.current_play_frame < events.len()
                && events[state.current_play_frame].frame() as usize == state.play_frame_counter
            {
                let event = &events[state.current_play_frame];
                if step == DebugStep::MouseStroke
                    && event.get_type() == INPUT_MOUSE_BUTTON_DOWN
                    && event.params()[0] == MOUSE_BUTTON_LEFT
                {
                    debugger.mouse_stroke_started = true;
                }
                let stroke_ended = step == DebugStep::MouseStroke
                    && debugger.mouse_stroke_started
                    && event.get_type() == INPUT_MOUSE_BUTTON_UP
                    && event.params()[0] == MOUSE_BUTTON_LEFT;
                debugger.input.observe_event(event);
                play_event(state, event);
                if stroke_ended {
                    debugger.pause_after_simulation = true;
                }
            }
            state.play_frame_counter += 1;
        }
    }

    // Even an empty recorded frame needs one simulation update: held inputs are meaningful.
    if debugger.pause_at.is_some_and(|target| {
        debugger
            .scheduled_frame
            .is_some_and(|frame| frame >= target)
    }) {
        debugger.pause_at = None;
        debugger.pause_after_simulation = true;
    }
    debugger.simulation_needed = true;
    if state.current_play_frame == events.len() {
        debugger.pending_finish = true;
        debugger.pause_after_simulation = true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{
        debug_replay_after_frame, ReplayDebugger, INPUT_KEY_DOWN, INPUT_KEY_UP,
        INPUT_MOUSE_BUTTON_DOWN, INPUT_MOUSE_BUTTON_UP, INPUT_MOUSE_POSITION,
    };
    use crate::state::State;

    fn event(frame: u32, kind: u32, code: i32) -> super::AutomationEvent {
        // AutomationEvent is a by-value Raylib record with no owned buffers.
        unsafe {
            super::AutomationEvent::from_raw(raylib::ffi::AutomationEvent {
                frame,
                type_: kind,
                params: [code, 0, 0, 0],
            })
        }
    }

    #[test]
    fn background_replay_accepts_local_input_but_rejects_window_events() {
        let validate = super::validate_background_events;
        assert!(validate(&[event(0, INPUT_KEY_DOWN, 65), event(3, INPUT_KEY_UP, 65)]).is_ok());
        assert!(validate(&[event(0, 20, 0)]).is_err()); // Raylib WINDOW_MAXIMIZE
        assert!(validate(&[event(0, INPUT_KEY_DOWN, 512)]).is_err());
        assert!(validate(&[event(3, INPUT_KEY_DOWN, 65), event(0, INPUT_KEY_UP, 65)]).is_err());
    }

    #[test]
    fn breakpoint_waits_for_simulation_and_resumes_without_repeating_events() {
        let events = [event(1, 24, 65), event(1, 24, 66), event(3, 24, 67)];
        let mut debugger = ReplayDebugger::new();
        let mut state = State::default();
        debugger.run_to(1);
        debug_replay_after_frame(&mut debugger, false, false, &mut state, &None, &events);
        assert_eq!(debugger.scheduled_frame(), Some(0));
        debug_replay_after_frame(&mut debugger, true, false, &mut state, &None, &events);
        assert!(debugger.should_simulate());
        assert_eq!(state.replay_text_input, [65, 66]);
        debug_replay_after_frame(&mut debugger, true, false, &mut state, &None, &events);
        assert!(debugger.is_paused());
        assert!(!debugger.should_simulate());
        assert_eq!(debugger.scheduled_frame(), Some(1));
        let lines = debugger.status(&state, &events);
        assert!(lines[1].contains("Last 1: Type 'B'"));
        assert!(lines[1].contains("Next 3: Type 'C'"));
        debugger.toggle_continue();
        debug_replay_after_frame(&mut debugger, false, false, &mut state, &None, &events);
        assert_eq!(debugger.scheduled_frame(), Some(2));
        assert_eq!(state.current_play_frame, 2);
    }

    #[test]
    fn status_translates_keys_and_pointer_events() {
        assert_eq!(super::describe(&event(0, INPUT_KEY_DOWN, 84)), "Key T down");
        assert_eq!(
            super::describe(&event(0, INPUT_MOUSE_BUTTON_UP, 0)),
            "Left mouse up"
        );
    }

    #[test]
    fn ui_steps_wait_for_mouse_release_and_a_clear_frame() {
        let mut debugger = ReplayDebugger::new();
        let mut state = State::default();
        let events = vec![];

        debugger.command_from_ui(super::ReplayCommand::StepFrame);
        debug_replay_after_frame(&mut debugger, false, true, &mut state, &None, &events);
        assert!(!debugger.should_simulate());

        debug_replay_after_frame(&mut debugger, false, false, &mut state, &None, &events);
        assert!(!debugger.should_simulate());

        debug_replay_after_frame(&mut debugger, false, false, &mut state, &None, &events);
        assert!(debugger.should_simulate());

        debug_replay_after_frame(&mut debugger, true, false, &mut state, &None, &events);
        assert!(!debugger.should_simulate());
    }

    #[test]
    fn recorded_input_state_survives_paused_render_frames() {
        let mut input = super::RecordedInput::default();

        input.observe_input(INPUT_MOUSE_POSITION, [123, 456, 0, 0]);
        input.observe_input(INPUT_MOUSE_BUTTON_DOWN, [0, 0, 0, 0]);
        input.observe_input(INPUT_KEY_DOWN, [65, 0, 0, 0]);

        assert_eq!(input.mouse.position, (123, 456));
        assert!(input.mouse.buttons[0]);
        assert!(input.held_keys[65]);

        input.observe_input(INPUT_MOUSE_BUTTON_UP, [0, 0, 0, 0]);
        input.observe_input(INPUT_KEY_UP, [65, 0, 0, 0]);

        assert!(!input.mouse.buttons[0]);
        assert!(!input.held_keys[65]);
    }

    #[test]
    fn normal_playback_replaces_input_polled_between_recorded_frames() {
        use super::{play_raw_event, RecordedInput};
        use raylib::{
            consts::KeyboardKey::{KEY_A, KEY_W},
            ffi,
        };

        // The locked Raylib automation inputs update its input state without
        // needing a window. Make the getter use logical coordinates as it does
        // after window initialization.
        unsafe { ffi::SetMouseScale(1.0, 1.0) };
        let mut input = RecordedInput::default();
        input.observe_input(INPUT_KEY_DOWN, [KEY_A as i32, 0, 0, 0]);
        input.observe_input(INPUT_MOUSE_POSITION, [123, 456, 0, 0]);
        input.observe_input(INPUT_MOUSE_BUTTON_DOWN, [0; 4]);
        play_raw_event(INPUT_KEY_DOWN, [KEY_W as i32, 0, 0, 0]);
        play_raw_event(INPUT_MOUSE_POSITION, [90, 90, 0, 0]);
        play_raw_event(super::INPUT_MOUSE_WHEEL, [0, 3, 0, 0]);
        play_raw_event(INPUT_MOUSE_BUTTON_DOWN, [1, 0, 0, 0]);
        let live = super::ReplayMouse::capture_live();
        input.restore_for_playback(true);
        let position = unsafe { ffi::GetMousePosition() };
        assert_eq!((position.x, position.y), (123.0, 456.0));
        assert!(unsafe { ffi::IsKeyDown(KEY_A as i32) });
        assert!(!unsafe { ffi::IsKeyDown(KEY_W as i32) });
        assert!(unsafe { ffi::IsMouseButtonDown(0) });
        assert!(!unsafe { ffi::IsMouseButtonDown(1) });
        assert_eq!(unsafe { ffi::GetMouseWheelMove() }, 0.0);
        live.apply();
        let position = unsafe { ffi::GetMousePosition() };
        assert_eq!((position.x, position.y), (90.0, 90.0));
        assert!(!unsafe { ffi::IsMouseButtonDown(0) });
        assert!(unsafe { ffi::IsMouseButtonDown(1) });

        // Scheduling a debugger step must not replace the paused UI pointer.
        // The following empty frame must keep the recorded press but not scroll.
        let mut debugger = ReplayDebugger::new();
        let mut state = State::default();
        let events = [
            event(0, INPUT_MOUSE_POSITION, 123),
            event(0, INPUT_MOUSE_BUTTON_DOWN, 0),
            event(0, super::INPUT_MOUSE_WHEEL, -2),
            event(2, INPUT_MOUSE_BUTTON_UP, 0),
        ];
        debugger.toggle_continue();
        for (did_simulate, wheel) in [(false, -2.0), (true, 0.0)] {
            debug_replay_after_frame(&mut debugger, did_simulate, false, &mut state, &None, &events);
            assert_eq!(unsafe { ffi::GetMousePosition() }.x, 90.0);
            play_raw_event(super::INPUT_MOUSE_WHEEL, [0, 3, 0, 0]);
            debugger.restore_virtual_input(false);
            assert_eq!(unsafe { ffi::GetMousePosition() }.x, 123.0);
            assert!(unsafe { ffi::IsMouseButtonDown(0) });
            assert!(!unsafe { ffi::IsMouseButtonDown(1) });
            assert_eq!(unsafe { ffi::GetMouseWheelMove() }, wheel);
            live.apply();
        }
        RecordedInput::default().restore_for_playback(true);
    }

    #[test]
    fn keyboard_steps_schedule_without_ui_mouse_delay() {
        let mut debugger = ReplayDebugger::new();
        let mut state = State::default();
        let events = vec![];

        debugger.step_frame();
        debug_replay_after_frame(&mut debugger, false, false, &mut state, &None, &events);

        assert!(debugger.should_simulate());
    }
}
