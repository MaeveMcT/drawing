# Live Board editing parity

Agents should be able to inspect, edit, and verify board content without simulating clicks. Use stable object IDs, the same drawing operations as the UI, and revision-checked, atomic batches. Each applied batch is one undo step. New objects can be targeted after the batch returns their IDs. Content edits do not pan the board or select the created objects; selection membership can expand or shrink if the objects already selected are grouped or deleted.

| Surface | Supported through Live Board |
| --- | --- |
| Text | Add plain or Markdown text, change source and style, move, resize, duplicate, group, delete. The active draft and its formatting toolbar are local UI. |
| Strokes and shapes | Add freehand and straight paths; draw line, arrow, box, and oval; inspect, recolour, and transform them like other objects |
| Groups | Group, merge groups, ungroup, move, resize, duplicate, reorder, delete, with membership resolved in batch order |
| Stacking | Inspect `z`; move objects or whole groups to the front, back, above, or below another object or group |
| Images and cards | Embed a supplied image; add inert links and file cards, or explicit web and HTML previews. Inspect, transform, and duplicate cards without opening the copies. Reload an already approved HTML preview. |
| Board appearance and saved locations | Inspect and change the background. List, add, rename, and favourite saved locations without moving the current view. The panel search and favourites-first display do not change the API order. Background and saved-location edits are undoable. |
| Camera | Center at world coordinates, fit objects or the last agent change, and jump to a saved location. Send one camera action alone or last in an edit batch. Only content changes affect revision and history. |
| History | Inspect the current revision and explicitly undo or redo against it. The history is shared with the user, so agents should not treat it as private to their session. |

See the [agent guide](live-board-agent-guide.md) for operation fields, limits, and verification.

**User-controlled:** system clipboard, file dialogs, UI panel focus, native playback and fullscreen, and approving local script execution. Prefer explicit supplied paths and object IDs. Do not expose a generic “execute UI command” operation. If a future feature edits board content, add a typed, verifiable Live Board operation alongside the UI.
