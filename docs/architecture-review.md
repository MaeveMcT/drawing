# Architecture review

The prototype has a useful foundation: one world-space canvas, a screen-space overlay with shared drawing and hit-testing geometry, and replay fixtures that exercise both without tying their snapshots to the save format. Keep these distinctions as the editor grows.

## Where a new tool goes

- `app.rs` runs the desktop frame loop. It routes input between overlays and the canvas, converts coordinates, and keeps replay timing and operating-system effects out of the tool logic.
- `canvas.rs` owns gesture previews and commits brush, text, paste, selection, move, and resize interactions. It accepts canvas-owned pointer input and a text measurement function, so tool tests do not open a window. Keep the actual font measurement in `render.rs` so drawing, hit-testing, and resize handles agree.
- `document.rs` defines the drawing objects and history payloads. `state.rs` separates `Drawing` (objects and edit history) from the running editor session. `persistence.rs` reads and writes the drawing and saved view/style defaults, without replacing live input or replay state on Open.
- `render.rs` owns world-space drawing and the texture cache. `whiteboard_ui.rs` owns overlay layout, focus, and pointer routing. Buttons and shortcuts share command execution in `commands.rs`. `input.rs` resolves keyboard chords before dispatch and supplies shortcut labels to the chrome. `menus.rs` shares File, Edit, and View commands between native menus and the dock’s in-window menu; native events enter the same command queue.

## Saving and rendering

`Drawing` keeps stable slots for hidden objects. Persistent groups refer to these slots; hiding an object does not erase its membership. Selection expands to visible group members without changing object order or geometry. Its save checkpoint tracks undo depth, background and the count of append-only locations. A new edit below the saved depth invalidates that checkpoint. If locations become editable, track replacements as well as insertions. The checkpoint and changed-key queue are runtime-only; `persistence.rs` writes versioned JSON by atomic replacement.

`CanvasRenderer::prepare` consumes changed keys from `Drawing` to maintain the grid in `spatial.rs`. Update the queue for any new geometry or visibility mutation, including previews that mutate objects in place. Opening a drawing replaces the renderer because object keys are scoped to a single drawing. Sparse queries deduplicate candidate keys; dense queries scan the slot-ordered bounds instead. The renderer sorts the resulting paint list by the drawing's stacking ranks. Oversized objects bypass grid expansion.

For stationary strokes at least 128 framebuffer pixels wide on an unrotated canvas, `render/ink/wide.rs` clips triangles to the viewport plus a 256-pixel pan margin. Changed keys invalidate cached meshes. The renderer walks the paint list front to back to find an opaque strip that provably covers the padded view, then draws the remaining objects in normal stacking order. Moving previews use the uncached path; the visibility index and hit-testing still include obscured objects.

Only visible and moving images need GPU textures. For opaque views with at least 128 visible objects and no more than 16 megapixels, a render target holds the committed scene. Camera, geometry, stacking and background changes invalidate it. While moving objects or editing existing text, render directly to preserve their positions in the stack. Canvas controls and native media overlays stay separate. Native event waiting is disabled for recording, replay and held input. The manual `viewport_cost` benchmark measures only visibility queries. It excludes geometry updates, text layout, PNG decoding, texture uploads and rendering.
