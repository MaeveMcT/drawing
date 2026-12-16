# Interactive cards and agent collaboration

## Inline media

The first player runs local audio and video through AVFoundation on macOS. The Raylib canvas uploads the latest video frame while AVPlayer owns the audio and clock. Run `cargo run --locked --example media_smoke` for a silent, hidden-window decode and seek check. Media still uses linked source paths.

A media card should play on the board, not just link out. Start with a local video file, a single active player, play/pause, and a seek bar with elapsed time and duration. Keep pressing on the player controls separate from moving or resizing the card: controls own their pointer gesture from press through release. Double-click should enter playback when the format is supported; keep “Open externally” as a fallback. Do not fetch remote URLs or start playback just because a drawing opens.

Keep the saved source and card geometry separate from runtime player state. The decoder, audio output, playback position, and GPU texture belong to the session. Reuse the transport controls for audio cards. The player should compose into the canvas without invalidating its entire static render cache on every video frame. Verify pause, seek, end of file, deleting a playing card, opening another drawing, and replay without touching native audio or launching an external app.

Distinguish *inline* (where the media plays) from *embedded* (whether the project contains its bytes). The current linked paths are a useful first source. For portable media, add an explicit import into a project asset store rather than putting potentially large videos in base64 JSON. Pick a playback backend after testing one with the actual Raylib render loop and packaging targets; don't tie the save format to the backend.

## Editing a live board with an agent

**View → Live Board…** lets the user enable a private Unix-domain socket and copy its path for a trusted local client. Ask Pi does not use this socket. Use the copied path with `board --socket PATH inspect`, `apply --revision N`, or `watch`; `DRAW_APP_BOARD_SOCKET` is equivalent to `--socket`. There is no TCP listener or shell execution. Other programs running as the same OS user can use the endpoint while it is enabled. Stopping sharing or closing the window removes it. `watch` emits a JSON line for the initial inspection and subsequent revision changes.

See the [live board guide for agents](live-board-agent-guide.md) for the edit reference, a diagram example, and the clipboard handoff. Accepted batches remain a single undo step after save and reopen.

An embedded PTY panel can come later as a place to talk to the agent. The agent still uses the same board interface whether it runs in that panel or a separate terminal. Keep terminal output separate from trusted drawing operations; printed text must never turn into board edits by itself.
