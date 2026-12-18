# Webhook delivery demo

A 37-second replay of a design review on a blank board. It sketches a delivery flow, marquee-selects and groups the retry queue's box and label, and places them with one drag. A second area holds a formatted rollout checklist. To finish, the replay zooms out from the checklist to 50%, pans across the shared canvas, and zooms back to 100% on the delivery flow. The UI then hides for a clean end shot.

From the repository root:

```sh
cargo build --locked
cargo run --locked -- test --replay-path examples/webhook-demo/webhook-demo.rae
```

Start recording before launching the replay: it starts automatically and leaves the finished board on screen. Keep the window at its default 1280 × 720 logical size during playback. No starter drawing, clipboard contents, or network access is needed for the replay itself.

To change the timing or content, edit `webhook-demo.steps` and regenerate the recording:

```sh
python3 tests/replay.py examples/webhook-demo/webhook-demo.steps > examples/webhook-demo/webhook-demo.rae
```
