# Architecture review

The prototype has a useful foundation: one world-space canvas, a screen-space overlay with shared drawing and hit-testing geometry, and replay fixtures that exercise both without tying their snapshots to the save format. Keep these distinctions as the editor grows.

## Where a new tool goes

- `app.rs` runs the desktop frame loop. It routes input between overlays and the canvas, converts coordinates, and keeps replay timing and operating-system effects out of the tool logic.
- `canvas.rs` owns gesture previews and commits brush, text, paste, selection, move, and resize interactions. It accepts canvas-owned pointer input and a text measurement function, so tool tests do not open a window. Keep the actual font measurement in `render.rs` so drawing, hit-testing, and resize handles agree.
- `document.rs` defines the drawing objects and history payloads. `state.rs` still holds both the drawing and session state; committed edits go through its undo-aware methods. The extraction does not change the serialized drawing format.
- `render.rs` owns world-space drawing and the texture cache. `whiteboard_ui.rs` owns overlay layout, focus, and pointer routing. Buttons and shortcuts share command execution in `input.rs`.

## Follow-up priorities

1. **Stabilize object identity across undo and redo.** Removing and restoring assigns a new key, but older actions still refer to the original key. A sequence such as add, move, erase, undo erase, undo move can silently leave the restored object at its moved position. Test complete edit histories, including after save/load. Preserve the current redo-after-divergence behavior unless deliberately changing it.
2. **Separate saved documents from session state.** `State` directly defines the unversioned format, including history and the graveyard. Introduce a versioned save representation when changing history identity, with a compatibility test for existing saves. Replace files atomically so an interrupted write cannot truncate the only copy.
3. **Make replay completion deterministic.** Normal replay can snapshot before the last injected event is consumed; the debugger waits for simulation. Verify a fixture whose final event commits an edit, then give both paths the same completion and timestep rules.
4. **Resolve shortcut precedence before adding rebinding.** Ctrl+Alt+S can match both save shortcuts, and the same S key can pan the camera. Resolve conflicting bindings once before dispatch; keep buttons and shortcuts on the shared command path.
