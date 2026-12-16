# Live Board editing parity

Agents should be able to inspect, edit, and verify the same board content a person can edit. Expose board operations with stable object IDs, not simulated clicks or arbitrary UI commands. The UI and Live Board should share validation and mutation logic. Submit revision-checked batches, validate before mutating, and record each applied batch as one undo step. Do not change the user's selection or view as a side effect of a content edit.

| Surface | Available now | Remaining work |
| --- | --- | --- |
| Text | Add, change content, style (font, size, RGBA), move, delete | Resize groups and duplicate existing labels with their styles |
| Strokes and shapes | Add point paths with width and color; inspect, move and delete | Expose the geometry and styles the UI can create or change, including shape tools and resizing |
| Groups and duplication | Inspect membership; move or delete an existing group | Group, ungroup, duplicate and resize via the same drawing operations as the UI. Specify ordered batch semantics so, for example, ungroup-then-move affects only the intended member. |
| Saved locations and board appearance | Inspect background and metadata; Ask Pi captures the active and visible saved locations | Inspect and edit saved locations independently of the camera. Add explicit background edits. Route both through undo and persistence before exposing writes. |
| Images and cards | Inspect, move and delete; add web or HTML preview cards and reload approved HTML | Add images from an explicitly supplied source without reading the global clipboard. Expose verified geometry edits and the card types users can create. |

**Keep desktop actions separate.** Clipboard access, native file dialogs, consent to run local scripts, and fullscreen playback remain user-controlled. Camera or selection changes, if exposed, should be explicit session actions, not side effects of editing. Do not use a generic “execute UI command” escape hatch.

**Next slice:** grouping, duplication, and resizing. Exercise agent inspect → apply → inspect → undo for each, including existing groups, mixed edits, stale revisions, and failed batches that leave the board unchanged.
