# Interactive cards and agent collaboration

## Inline media

The first player runs local audio and video through AVFoundation on macOS. The Raylib canvas uploads the latest video frame while AVPlayer owns the audio and clock. Run `cargo run --locked --example media_smoke` for a silent, hidden-window decode and seek check. Media still uses linked source paths.

A media card should play on the board, not just link out. Start with a local video file, a single active player, play/pause, and a seek bar with elapsed time and duration. Keep pressing on the player controls separate from moving or resizing the card: controls own their pointer gesture from press through release. Double-click should enter playback when the format is supported; keep “Open externally” as a fallback. Do not fetch remote URLs or start playback just because a drawing opens.

Keep the saved source and card geometry separate from runtime player state. The decoder, audio output, playback position, and GPU texture belong to the session. Reuse the transport controls for audio cards. The player should compose into the canvas without invalidating its entire static render cache on every video frame. Verify pause, seek, end of file, deleting a playing card, opening another drawing, and replay without touching native audio or launching an external app.

Distinguish *inline* (where the media plays) from *embedded* (whether the project contains its bytes). The current linked paths are a useful first source. For portable media, add an explicit import into a project asset store rather than putting potentially large videos in base64 JSON. Pick a playback backend after testing one with the actual Raylib render loop and packaging targets; don't tie the save format to the backend.

## Editing a live board with an agent

Start with a local command interface to the **open drawing**, before embedding a terminal. The agent should be able to read the board's object IDs, current selection and revision, then submit a small batch of edits against a known revision. The app validates the batch and applies it through its normal drawing commands on the UI thread, as one undoable edit. Reject stale edits with the current revision rather than silently overwriting what the user just did. Add a change feed when the agent needs to react to human edits continuously; it should not poll or rewrite the save file.

A first useful workflow: select two objects, ask the agent in an existing terminal to label them, and see both labels appear without reloading the drawing. A user edit made while the agent is working is preserved; the agent can read the current revision and retry. The whole agent batch can be undone. Limit the first interface to an explicitly enabled local session and narrow drawing commands; it does not accept arbitrary shell commands.

An embedded PTY panel can come later as a place to talk to the agent. The agent still uses the same board interface whether it runs in that panel or a separate terminal. Keep terminal output separate from trusted drawing operations; printed text must never turn into board edits by itself.
