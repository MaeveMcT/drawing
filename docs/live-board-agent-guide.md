# Live board guide for agents

Use the live board when the user asks you to draw, annotate, or revise their **open** Draw-app canvas. Work in the user's existing window; use its socket rather than automating mouse clicks or rewriting the drawing file.

## Inspect → apply → verify

1. **Connect** to the socket the user provides. If they haven't opted in, ask them to start Draw-app with `cargo run --locked -- run --live-board` and open the intended drawing. Set `DRAW_APP_BOARD_SOCKET` to the printed path, or pass `--socket PATH` to `board`. The socket is local to the user's OS account and lasts for that window.
2. **Inspect** with `cargo run --locked --quiet -- board inspect`. Check `status: "board"`, the `revision`, and the selection and bounds before choosing coordinates or IDs. Coordinates are world units (`+x` right, `+y` down), not screen pixels. IDs identify objects in the current open document only.
3. **Apply** a JSON array on stdin with `cargo run --locked --quiet -- board apply --revision REV`. Use the revision from the inspection you planned against. Submit one batch per coherent edit; the user can undo the entire batch in one step. On `conflict` or timeout, inspect again and reconcile before retrying. On `busy`, wait for the active gesture or text draft to end. On `invalid`, correct the reported edit before resubmitting.
4. **Verify** `status: "applied"`, then inspect again to check the returned `created` IDs, labels, and bounds. Use `board watch` only when you need to respond to ongoing user changes; it streams JSON lines instead of editing the board.

Keep the same socket path for a dev session. [In-place reload](../README.md#in-place-development-reload-macos) keeps the listener open; the [restart runner](../README.md#checkpoint-and-restart-development-reload) briefly disconnects it. In both modes, inspect again before submitting edits after a reload because the revision advances. Start `board watch` again if it disconnected.

## Example: two boxes joined by an arrow

On a scratch board or with the user's approval to draw near the origin, apply [request-flow.json](examples/request-flow.json). On a populated board, check for free space and translate **all** example coordinates before applying. From the repository root, with `DRAW_APP_BOARD_SOCKET` set and `jq` installed:

```sh
revision=$(cargo run --locked --quiet -- board inspect |
  jq -er 'select(.status == "board") | .revision') &&
cargo run --locked --quiet -- board apply --revision "$revision" \
  < docs/examples/request-flow.json
```

The example closes each box by repeating its first point. The arrow uses a shaft and a three-point arrowhead; they don't anchor to the boxes or move with them. Put text inside using world coordinates and leave a gap between each box edge and the connector. Verify two labels (`Request`, `Response`) and four strokes (two boxes, the shaft, and the head).

## Example: annotate or revise existing objects

Ask the user to select the objects if the intended targets are unclear. Inspect `selection`, find those IDs in `objects`, and place new labels near their bounds (e.g. `x`, `y + height + 12` for a label below). To revise a label, send `set_text` with its actual text-object ID. `move` and `delete` affect the whole group when the target is grouped; check the object's `group` before applying either.

## Clipboard handoff

- **Text you already have:** send `add_text`. This doesn't touch the user's clipboard. It creates a text label even if its content is a URL.
- **Clipboard images, URLs as cards, or files:** ask the user to paste with **Ctrl/Cmd+V**, or drop files onto the live board. Inspect afterward to get the pasted IDs and work with them. Supported images embed; other files become linked cards. Pasting a URL into an active text draft keeps it as text. The `board` commands do not read or write the system clipboard.
- **Clipboard tests:** seed a background fixture with `clipboard.txt` or `clipboard.png` and run `./run-test.sh CASE`. This uses a private clipboard, not the user's live clipboard. See [Testing](../README.md#testing) for fixture layout.

## Edit reference

| `op` | Fields |
| --- | --- |
| `add_text` | `at: [x,y]`, `text`, optional `size`, optional `color: [r,g,b,a]` |
| `add_stroke` | `points: [[x,y],…]`, optional `width`, optional `color: [r,g,b,a]` |
| `set_text` | `id`, `text` |
| `move` | `id`, `by: [dx,dy]` |
| `delete` | `id` |

Use the app UI for clipboard actions, grouping, and playback. The live board accepts only drawing edits, not shell commands. Rejected batches make no changes.
