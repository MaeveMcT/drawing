# Draw app
"Infinite" canvas drawing app for quick free hand diagramming with a bit of text.

Made for personal use so expect things to change often.


https://github.com/RMcTn/drawing/assets/18317099/b1c4285c-d16c-4665-9e13-d72e929d1f5f


## Whiteboard controls

The native Raylib canvas fills the window. The floating tool dock shows the active tool, current color and size; click the swatch to pick a color, or the size to open details and adjust it. Text details show the current canvas font. The `…` menu holds file and background options.

- **F2** hides or restores the interface without moving the canvas. **F3** toggles scrollable Locations, **F4** toggles the tool dock, and **/** opens shortcut help.
- Drag a floating toolbar or panel by its dotted grip. With a control focused, **Alt/Option+Arrow** moves its panel; **F10** restores the default positions.
- **F9** or **… → UI size** cycles the interface through 100%, 125%, and 150% without zooming the canvas. A small window can limit the scale; make it larger to use the full setting.
- In the color picker, **←/→** changes hue, **↑/↓** changes brightness, and **Shift+↑/↓** changes saturation. The current hex color appears below the palette.
- **Tab** and **Shift+Tab** move focus between controls. **Enter** activates the focused control; during text entry it still finishes typing. **Esc** dismisses the color popover or clears control focus before it can close the window.
- The interface uses IBM Plex Sans under the [SIL Open Font License](assets/ibm-plex-license.txt). Canvas text still uses the Raylib default font.

## Limitations
#### Key bindings
Keys cannot be rebound yet until an interface is built for that.
#### Selection Tool
- Text and images can be resized using the handle at the bottom-right of a selection.
- TODO: Decide how a click selects one `Thing` when several overlap at that point.
- TODO: Allow editing an existing text element after selecting it.
- TODO: Allow changing the colour of selected things. A group colour change should apply to all
  supported selected types even when their current colours differ; images may remain unaffected.
- TODO: Decide how resizing should affect brush strokes (point scaling, brush-width scaling, or both).

#### Canvas and zoom
- TODO: Expand the zoom range in both directions so more canvas is usable. Verify coordinate
  precision, brush sizes, hit testing, selection handles, culling, and rendering at the new limits.

#### Text Tool
- The eraser only removes brush strokes.
- Canvas text uses the Raylib default font. You can change size and color before committing text, but you cannot edit existing text.

### Save file
There is no stable save versioning at the moment. Save files can and will break with changes to the program until a stable save versioning system is implemented.

### Default Keys

Two types of key inputs:
- Press keys are actions that will trigger once and stop. Undo/Redo for example.
- Hold keys are actions that will repeatedly trigger whilst the key is held. Camera pan for example.

#### Press keys
| Key | Action |
|-----|--------|
| KEY_M | ToggleDebugging |
| KEY_S + Left Control | Save |
| KEY_S + Left Control + Left Alt | Save As |
| KEY_O + Left Control | Load |
| KEY_Z | Undo |
| KEY_R | Redo |
| KEY_E | ChangeBrushType to deleting |
| KEY_Q | ChangeBrushType to drawing |
| KEY_T | Change to Text Tool |
| KEY_B | Change background color |
| KEY_C | Change to Color Picker Tool |
| KEY_U | Record the current camera location |

#### Hold keys
| Key | Action |
|-----|--------|
| KEY_A | PanCameraHorizontal left |
| KEY_D | PanCameraHorizontal right |
| KEY_W | PanCameraVertical up |
| KEY_S | PanCameraVertical down |
| KEY_L | CameraZoom out |
| KEY_K | CameraZoom in |
| KEY_LEFT_BRACKET | ChangeBrushSize smaller in brush mode |
| KEY_RIGHT_BRACKET | ChangeBrushSize larger in brush mode |
| KEY_LEFT_BRACKET | ChangeTextSize smaller in text mode |
| KEY_RIGHT_BRACKET | ChangeTextSize larger in text mode |
| KEY_H | SpawnBrushStrokes |

#### Mouse inputs
| Input | Action |
|-----|--------|
| Left click | Draw |
| Right click | Brush tool Color palette |
| Right click | Text tool Color palette |
| Middle click | Pan |
| Mouse wheel | Zoom in/Zoom out |
| Ctrl + Mouse wheel | Change brush size in brush mode|
| Ctrl + Mouse wheel | Change text size in text or typing mode|

### Text Tool
Select the Text tool (**T**). Click empty space to create text, or click an existing text object to edit it in place. A click selects the topmost text; **Alt/Option-click** cycles through text objects that overlap at that point. Use the **arrow keys**, **Home/End**, **Backspace/Delete**, or **Ctrl/Cmd+A** to edit the draft. The dock’s swatch and size controls still apply while typing. **Enter** commits one undoable edit; **Esc** cancels. Committing an empty edit removes the object.

### Build and run

Install a Rust toolchain, CMake, and a C toolchain with Clang/libclang for the native Raylib build. From the repository root:

```sh
cargo build --locked
cargo run --locked
```

### Testing

Prefer Rust unit tests for tool rules. For end-to-end cases, write `tests/NAME/NAME.steps` instead of hand-editing numeric events. `./run-test.sh` compiles these with Python 3 and uses the same player and golden snapshots as raw recordings. See `tests/text_edit/text_edit.steps`. Commands: `key Ctrl+V`, `click 500 350`, `move 600 300`, `drag 100 200 150 220 200 250` (one or more destinations), `type "Hello"`, `wait 3` (frames). Coordinates are screen pixels; `#` starts a comment. To debug, redirect `python3 tests/replay.py tests/text_edit/text_edit.steps` to a temporary `.rae`. Keep raw recordings for exact timing and unusual input.

Run all unit tests and the input replay regression test with:

```sh
./run-test.sh
```

Each replay test lives in `tests/<name>/`, with `<name>.rae` as its input recording and
`expected-state.json` as its expected observable drawing state. `run-test.sh` discovers all such
directories. If the directory contains `clipboard.png` or `clipboard.txt`, the runner places that
image or text on the system clipboard for the replay and restores the user's previous clipboard
contents afterward. Replay tests intentionally do not compare application save files, so unrelated
persistence-format changes do not invalidate them.

Raylib does not record typed characters. Replay files can use draw-app event type `24`, with a
Unicode code point in the first parameter, to replay text input deterministically.

To inspect a replay interactively, run it in debug mode:

```sh
cargo run -- test --replay-path tests/draw_with_color_change/draw_with_color_change.rae --debug-replay
```

The drawing window remains responsive and provides buttons for stepping one recorded frame, one
event, or one complete left-mouse stroke, and for continuing playback. The same controls are
available as `F6`, `F7`, `F8`, and `F5`; press `F5` again to pause continuous playback. A stroke
step also completes a stroke that was partially advanced with frame or event steps. While paused,
rendering continues but application input simulation and regular app controls do not mutate state.

Saving and loading are covered separately by a Rust round-trip unit test in
`src/persistence.rs`.
