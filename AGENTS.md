# Working on draw-app

## Build and run

Draw-app is a single Rust desktop binary for freehand diagramming on a Raylib canvas. Run commands from the repository root.

| Task | Command |
| --- | --- |
| Build with the checked-in lockfile | `cargo build --locked` |
| Open the canvas | `cargo run` |
| Run unit tests without opening a window | `cargo test --locked` |
| Run unit tests and all replay regressions | `./run-test.sh` |
| Check formatting and lint | `cargo fmt --check`; `cargo clippy --locked --all-targets` |

Native builds use CMake, a C toolchain, and bindgen/libclang through `raylib-sys`. Cargo warns that `[source.*]` in `Cargo.toml` is unused: normal builds resolve dependencies from crates.io and its cache, not `vendor/`. The vendored Raylib is 3.7; the lockfile uses 5.5.1. When checking Raylib APIs or automation behavior, read the locked version's source.

## Working on an open board

**Live board:** For drawing diagrams, editing a user's selection, or working with pasted content, follow the [agent guide](docs/live-board-agent-guide.md).

## Agent support for new features

Ship agent support alongside every new or changed whiteboard feature. Through Live Board (`src/live_board.rs`), agents should be able to inspect relevant state, perform the action, and verify the result. Reuse the UI’s validation and undo behavior. Add regression tests for the agent workflow and update both the [agent guide](docs/live-board-agent-guide.md) and Pi’s built-in instructions (`src/workspace.rs`). If a step requires human interaction or permission, document the handoff and explain why.

## Where changes belong

- **Frame loop and input:** `src/app.rs::run` routes screen-space input and converts canvas input to world coordinates. `src/input.rs` resolves shortcuts and supplies their chrome labels. `src/commands.rs` applies shared button and keyboard commands; edits wait for active canvas gestures to finish. Clipboard access lives in `src/clipboard.rs`. Raylib automation does not reliably reproduce `is_mouse_button_pressed`; derive gesture edges from polled held state.
- **Shortcuts:** Register every command hotkey in `src/input.rs` so it appears in the configurable Keyboard Shortcuts menu. This includes debug and replay controls and native menu commands. Use the registered binding for shortcut hints; keep text-entry and focus-navigation keys separate.
- **Native overlays:** `src/whiteboard_ui.rs` shares one screen-space layout for hit-testing and drawing. The gesture owner is fixed from press through release, even if a panel closes. Keep the viewport and canvas font independent from the overlays and their IBM Plex font. For theme and layout decisions, see the [Carbon design notes](docs/carbon-ui-research.md).
- **Canvas tools:** `src/canvas.rs` owns gesture previews and commits edits through `Drawing`. Pass it world coordinates, canvas-owned held input, and text measurements; keep window polling, clipboard access, and picker layout in the desktop adapters. Selection and rendering share `Thing::bounding_box` in `src/document.rs` and the zoom-scaled resize handle in `src/canvas.rs`.
- **Drawing:** `CanvasRenderer` in `src/render.rs` owns the world-space pass and GPU texture cache. The screen-space GUI renders afterward. When changing draw order or object geometry, check both normal drawing and move previews; both layer images, text, then strokes from back to front.
- **Undo and selection:** `Thing` wraps a `Renderable` (stroke, text, or image). `src/drawing.rs` owns history and keeps one stable `ThingKey` per object; undo/redo changes visibility without changing the key or stacking order. Commit through `*_with_undo`. Move previews an offset and applies it on release; resize previews from the captured geometry and commits one before/after action.
- **Persistence and images:** `src/persistence.rs` writes versioned JSON by atomic replacement and migrates supported unversioned saves. Opening a drawing clears selection and previews without replacing live input or replay state. Treat changes to serialized types as save-format changes. Pasted images store embedded base64 PNG data; GPU textures are a runtime cache. `CanvasRenderer::sync_textures` checks PNG allocation identity as well as `ThingKey` because loading a different drawing can reuse keys.

## Regression tests

Use colocated Rust tests in `canvas.rs` for tool interactions, `state.rs` for undoable edits, `replay.rs` for debugger scheduling, and `persistence.rs` for save/load round trips. Use replay fixtures for interactions that cross input, frame processing, and drawing state. See [README: Testing](README.md#testing) for fixture layout and debugger controls.

To run one fixture and inspect its snapshot without touching the golden file:

```sh
actual=$(mktemp)
cargo run --locked -- test --replay-path tests/locations/locations.rae --snapshot-path "$actual" --quit-after-replay --background
diff -u tests/locations/expected-state.json "$actual"
rm -f "$actual"
```

- **Record:** `V` starts/stops recording and exports `recording.rae` in the working directory, so preserve any existing recording first. For fixture text entry, add event type `24` with the Unicode code point in the first parameter; Raylib records key states, not characters.
- **Finish:** Replay snapshots after simulation consumes the final recorded frame. For frame scheduling or paused-input bugs, check both `replay_inputs` and `debug_replay_after_frame` in `src/replay.rs`; debug replay separates rendering from simulation and restores recorded held input when stepping.
- **Compare:** Review observable changes in `expected-state.json`; it comes from `src/test_snapshot.rs`, not the drawing save serializer. It records live objects and history counts, not internal keys or action payloads. For clipboard fixtures, pass `--clipboard-image-path` or `--clipboard-text-path` as appropriate (the runner does this automatically). Use disposable output paths: snapshot and save outputs overwrite the supplied file.
