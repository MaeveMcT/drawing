# Architecture review

The prototype has a useful foundation: one world-space canvas, a screen-space overlay with shared drawing and hit-testing geometry, and replay fixtures that exercise both without tying their snapshots to the save format. Keep these distinctions as the editor grows.

## Where a new tool goes

- `app.rs` runs the desktop frame loop. It routes input between overlays and the canvas, converts coordinates, and keeps replay timing and operating-system effects out of the tool logic.
- `canvas.rs` owns gesture previews and commits brush, text, paste, selection, move, and resize interactions. It accepts canvas-owned pointer input and a text measurement function, so tool tests do not open a window. Keep the actual font measurement in `render.rs` so drawing, hit-testing, and resize handles agree.
- `document.rs` defines the drawing objects and history payloads. `state.rs` separates `Drawing` (objects and edit history) from the running editor session. `persistence.rs` reads and writes the drawing and saved view/style defaults, without replacing live input or replay state on Open.
- `render.rs` owns world-space drawing and the texture cache. `whiteboard_ui.rs` owns overlay layout, focus, and pointer routing. Buttons and shortcuts share command execution in `commands.rs`. `input.rs` resolves keyboard chords before dispatch and supplies shortcut labels to the chrome.

## Follow-up priorities

**Version saves and stabilize identity.** Undo retargets older actions when an object is restored, using optional metadata that older saves lack. Use stable object IDs in a versioned format to remove the need for retargeting, and cover compatibility and complete edit histories after load. Replace files atomically so an interrupted write cannot truncate the only copy.
