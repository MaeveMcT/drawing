# Draw app
"Infinite" canvas drawing app for quick free hand diagramming with a bit of text.

Made for personal use so expect things to change often.


[![Draw-app demo: zoom out from a rollout checklist, pan across the canvas, and zoom in on the webhook delivery diagram](examples/webhook-demo/preview.gif)](demo.mov?raw=true)

[Watch or download the full demo (.mov)](demo.mov?raw=true) · [Replay it in Draw-app](examples/webhook-demo/README.md)


## Whiteboard controls

The native Raylib canvas fills the window. The floating tool dock shows the active tool, current color and size; click the swatch to pick a color, or the size to open details and adjust it. In Text mode, the dock has a font dropdown and a separate size readout. The `…` menu holds file and background options.

- **F2** hides or restores the interface without moving the canvas. **F3** toggles scrollable Locations, **F4** toggles the tool dock, and **/** opens shortcut help.
- Drag a floating toolbar or panel by its dotted grip. With a control focused, **Alt/Option+Arrow** moves its panel; **View → Reset panel positions** (**F10** by default) restores the default positions. Panel positions are saved between launches in `~/.draw-app-layout.json`, not in the drawing. Command-line replays use the default layout.
- **F9** or **… → UI size** cycles the interface through 100%, 125%, and 150% without zooming the canvas. A small window can limit the scale; make it larger to use the full setting.
- In the color picker, **←/→** changes hue, **↑/↓** changes brightness, and **Shift+↑/↓** changes saturation. The current hex color appears below the palette.
- **Tab** and **Shift+Tab** move focus between controls. **Enter** activates the focused control; during text entry it still finishes typing. **Esc** dismisses the color popover or clears control focus before it can close the window.
- **T** selects Text. Use the dock’s font dropdown to choose IBM Plex Sans (the default for new boards), IBM Plex Serif, IBM Plex Mono, or Pixel. Existing labels keep their fonts. Scroll to change text size, including while editing a label; **Ctrl+scroll** zooms in Text mode. New labels reuse the font, size, and color from the last text edit you committed or the last single label you selected. Each label saves its own style. The bundled IBM Plex fonts are covered by the [SIL Open Font License](assets/ibm-plex-license.txt); Serif and Mono come from [IBM Plex v6.4.0](https://github.com/IBM/plex/tree/v6.4.0).
- **F** cycles line → arrow → box → oval → freehand. Or open brush details and click the next shape. Drag from start to end; an outline is one object, including for moves, erasing and undo. **Q** returns to freehand.
- Paste text, images, web URLs, or files with **Ctrl+V** or **Cmd+V**, or drop files onto the canvas. Supported images are embedded; other files become linked cards.
- **N** or **… → Next area** bookmarks the current center and moves to empty space beyond the rightmost drawing or bookmark. **U** marks a location without moving. Open **F3** to jump back. Wheel zoom keeps the point under the cursor fixed.

### Ticket workspaces and Pi

- **Shift+U** or **View → Name this location…** saves a named view. If there’s already a bookmark at this center and zoom, it renames it. Otherwise the nearest visible text label is suggested, e.g. `PROD-1234`. Edit the name and press **Enter**. Open **Locations** with **F3** to jump back. Type in **Search locations** to filter by name, or click a row’s star to show that location first with your other favourites. Favourites are saved in the drawing and can be undone. These are bookmarks on one shared canvas, not separate documents.
- On macOS or Windows, paste a Jira or PR URL, switch to **G**, then double-click the compact link card to toggle a live browser below it. Leave space under the card. Multiple panels can stay open; panning away or zooming far out hides them. Click back on the board to use canvas shortcuts. Pages are loaded only on activation, not when opening a drawing. They are independent of your browser tabs and may need a separate login. Only the original URL and card geometry are saved. Use **Edit → Open Link or File…** for your regular browser.
- With a configured `pi` on `PATH` (`pi.cmd` on Windows), select objects or point at an area and press **Cmd/Ctrl+K** to toggle the floating **Ask Pi** panel. Type a request such as “Draw the retry path below this note,” then press **Enter** or click **Send**. Sending does not enable Live Board. Drag the panel by its header and scroll to read earlier replies. Select prompt or reply text by dragging, then use **Cmd/Ctrl+C** to copy the original text, including characters the app can’t render. Middle-drag the canvas to pan or scroll over it to zoom without leaving the prompt. Click the board to draw with the panel open. A spinner shows when Pi is working, even if the panel is hidden. The latest chat entry, **Pi · In progress**, shows temporary activity such as reading a file or waiting for a board gesture to end. It is replaced by the final reply. Click **New reply** in the Ask Pi header to jump to the start of the reply. Your messages are on the right in blue; Pi's replies are on the left in gray. **Esc** while focused or **×** hides the panel without stopping Pi or clearing your draft. The configured Quit shortcut works with Ask Pi focused. The same conversation follows you until you open another drawing or close the window.
- Ask Pi sends your request and a snapshot (selection, pointer, viewport, visible bookmarks and HTML card IDs, up to 40 object summaries including label excerpts, and the project directory for a project board) to your configured model provider. Pi uses your normal tools and configuration, subject to Pi's project trust settings. For a project board it runs in the linked directory, so you can ask it to read the code and draw an architecture diagram in one turn. Ask Pi does not enable or receive a Live Board connection. Draw-app validates the returned whiteboard edits locally and applies them as one undo step. Ask Pi can also focus its last change, center the camera, and take you to a saved location on request. You can keep working while Pi runs. The app applies Pi's edits as soon as any active gesture or text draft finishes. Unrelated changes don't block the reply; if you changed something Pi was editing, the whole batch is rejected. Send again to retry against the current board. Board undo does not undo filesystem changes made with Pi's tools.

### Selecting and pasting

- Press **G** to click or drag the frontmost object. Drag from empty space to select multiple objects, and drag any selected member to move the selection. Click empty space or press **Esc** to deselect.
- Use **Edit → Bring Forward / Send Backward** (**Ctrl+] / Ctrl+[**) to step past the next object or group. **Bring to Front / Send to Back** (add **Shift**) moves to either end. All canvas object types share one stack; new objects start in front. Reordering moves selected groups together and keeps their internal order. Grouping itself does not change the stack. Layer edits save with the drawing and support undo. Ask Pi can also put a selection above or below a specific object. Open native browser and playback controls are overlays, not canvas layers.
- **Ctrl/Cmd+G** groups the selection into one bounding box. Drag a member or empty space inside the box to move the whole group. **Ctrl/Cmd+Shift+G** restores the individual boxes without moving anything. Groups are saved with the drawing, and both commands support undo and redo. Grouping existing groups merges them into a single group, not a nested one.
- Drag the bottom-right handle to resize any selection proportionally, including mixed groups. Brush strokes and shapes scale in both size and line thickness.
- **Ctrl/Cmd+V** pastes at the pointer and selects the result immediately. Use **T** and click a label to edit it. While typing, paste inserts text into the draft instead.
- A standalone `http://` or `https://` URL becomes a link card. Pasting into a text draft keeps the URL as text. Double-click a card in Select/Move mode to activate it. To open it outside Draw-app, select it and use **Edit → Open Link or File…** (Ctrl/Cmd+Shift+O).
- Paste or drop multiple files at once. Linked file cards keep the original paths, not copies of the files, so moving or deleting the source can break the link. On macOS, local audio and video cards supported by AVFoundation play inline with play/pause and a seek bar. Double-click the card or click **Play**; only one card plays at a time. Other platforms and unsupported media can use **Open Link or File…**. Playback does not embed the media bytes in the drawing.
- On macOS and Windows, drop an `.html` or `.htm` file to create an **HTML File** card. Press **G**, double-click the header, and confirm to run the page inside the card. Keep CSS, JavaScript, and images in the same dedicated folder or a subfolder. Windows uses Microsoft Edge WebView2 Runtime and previews local assets without CDN resources. Only preview files you trust.
- After editing the source, select the card and use **Edit → Reload HTML Preview** (Ctrl/Cmd+Shift+R). Double-click the card again to close the preview. Dropping, pasting, reopening a drawing, or redoing an edit never runs the page. The card still links to the original file; **Edit → Open Link or File…** opens it outside the board.
- **Ctrl/Cmd+C** copies, **Ctrl/Cmd+X** cuts, **Ctrl/Cmd+D** duplicates with a small offset, and **Delete** or **Backspace** removes the selection. Group edits undo in one step. The running app keeps object styles and relative positions. Other apps receive a single image, plain label text, or a description for selections without labels or a standalone image.

### Menus and shortcuts

**File**, **Edit**, and **View** appear in the macOS menu bar and the Windows window menu. The dock’s **…** button opens the same menus in the canvas window on all platforms, including Linux.

Click **?** or press **/**. Scroll the list or drag its scrollbar to find an action, then click its row and press the new combination, e.g. **Ctrl+Shift+D**. Use letters, digits, punctuation, or F1–F12 with any combination of Ctrl, Alt, Cmd/Super and Shift. Grouping, debug overlays, and the replay debugger’s pause and step controls are configurable here too. Conflicts identify the existing action; **Esc** cancels capture. Scroll to the bottom to reset all shortcuts. Press and hold actions share the same editor. Shortcuts are stored per user in `~/.draw-app-keys.json`. Sharing a drawing does not share your shortcuts. Command-line replays simulate with defaults and never overwrite personal shortcuts. The interactive replay debugger uses your saved bindings for its live controls only.

## Limitations
#### Selection Tool
- TODO: Allow changing the colour of selected things. A group colour change should apply to all
  supported selected types even when their current colours differ; images may remain unaffected.

### Exploring the canvas

- Outside Text mode, wheel zoom follows the pointer. Five wheel steps double or halve the view; fractional trackpad deltas work too. **K / L** and the dock’s **+ / −** zoom around the center. Click the zoom readout to return to **100%** without moving the center.
- **0** or **… → Fit all content** frames the drawing. On an empty canvas it returns to the origin at 100%. **U** and **Next area** remember both the center and zoom, so **F3** can take you back to a detail.
- New strokes, labels and images start at their usual screen size wherever you place them. Zoom into a box, draw a smaller diagram inside it, then zoom out to see both scales. Existing objects keep their world dimensions, including when you edit a label.
- The range is **1/4096× to 4096×**, not literally infinite. Navigation uses double precision, but Raylib and saved geometry still use single precision. At high magnification far from the origin, nearby points may round to the same coordinate.

#### Text Tool
- The eraser removes strokes and shape outlines, not text or images. To remove text, edit it and commit an empty label.
- Ask Pi and canvas labels use [Noto Emoji](https://github.com/google/fonts/tree/731277002495d04cd9790f1ae3eddd88ec55a887/ofl/notoemoji) as a monochrome fallback ([license](assets/noto-emoji-license.txt)). The bundled fonts still have limited coverage; unsupported characters may use a code-point placeholder. Saved and copied text stays unchanged.

### Save file
Use **File → Save** (Cmd+S / Ctrl+S) to choose a file the first time, then save to that path. **Save as…** (Cmd+Shift+S / Ctrl+Alt+S) always asks for a path and switches to it only after a successful write. **Open…** (Cmd+O / Ctrl+O) reads versioned JSON drawings and supported older saves. Saves use atomic replacement. A `*` in the window title indicates unsaved edits or an active text draft. Opening another drawing or quitting with edits offers **Save**, **Discard** and **Cancel**. Canceling a save or encountering a write error stops the operation. Panning, zooming and changing tool defaults alone do not trigger a save prompt.

### Default Keys

Two types of key inputs:
- Press keys are actions that will trigger once and stop. Undo/Redo for example.
- Hold keys are actions that will repeatedly trigger whilst the key is held. Camera pan for example.

#### Press keys
| Key | Action |
|-----|--------|
| M | Performance and document statistics |
| Shift+M | Viewport bounds and center axes |
| KEY_S + Left Control | Save |
| KEY_S + Left Control + Left Alt | Save As |
| KEY_O + Left Control | Load |
| KEY_Z | Undo |
| KEY_R | Redo |
| KEY_E | ChangeBrushType to deleting |
| KEY_Q | ChangeBrushType to drawing |
| KEY_T | Change to Text Tool |
| KEY_G | Select and move |
| Ctrl/Cmd+C, X, V, D | Copy, cut, paste, duplicate |
| Delete / Backspace | Remove selection |
| KEY_F | Cycle shape outlines |
| KEY_N | Bookmark and move to the next area |
| KEY_B | Change background color |
| KEY_C | Change to Color Picker Tool |
| KEY_U | Record the current camera location |

#### Hold keys
| Key | Action |
|-----|--------|
| KEY_A | PanCameraHorizontal left |
| KEY_D | PanCameraHorizontal right |
| KEY_W | PanCameraVertical up |
| KEY_S | PanCameraVertical down |
| KEY_L | CameraZoom out |
| KEY_K | CameraZoom in |
| KEY_LEFT_BRACKET | ChangeBrushSize smaller in brush mode |
| KEY_RIGHT_BRACKET | ChangeBrushSize larger in brush mode |
| KEY_LEFT_BRACKET | ChangeTextSize smaller in text mode |
| KEY_RIGHT_BRACKET | ChangeTextSize larger in text mode |
| H / Shift+H | Add benchmark strokes in view / offscreen (use a disposable drawing) |

#### Mouse inputs
| Input | Action |
|-----|--------|
| Left click | Draw |
| Right click | Brush tool Color palette |
| Right click | Text tool Color palette |
| Middle click | Pan |
| Mouse wheel | Zoom, or change text size in Text mode |
| Ctrl + Mouse wheel | Change brush size in Brush mode, or zoom in Text mode |

### Text Tool
Select the Text tool (**T**). Click empty space to create text, or click an existing text object to edit it in place. **Alt/Option-click** cycles through overlapping text objects. Drag across the draft or use **Shift+arrows** to select part of it. The toolbar next to the draft applies bold, italics, headings, bulleted or numbered lists, and inline code; formatting stays visible while you type. Without a selection, inline buttons style what you type next and heading/list buttons affect the current line. Existing plain text stays plain until you use formatting. In Text mode, the wheel changes text size by three points per notch. **Shift+Enter** starts a line, **Enter** commits one undoable edit, and **Esc** cancels. Committing an empty edit removes the object.

Right-click with objects selected to fit the selection, cut/copy, or change its stacking order. A single text object offers **Edit text**. **Change colour…** targets selected text, strokes, and shapes, leaving images and cards alone. Pick a colour and click outside the picker to apply it as one undo step; **Esc** cancels.

### Build and run

Install [rustup](https://rustup.rs/), CMake, and a C toolchain with Clang/libclang for the native Raylib build. Rustup selects the Rust version pinned in [`rust-toolchain.toml`](rust-toolchain.toml). From the repository root:

```sh
cargo build --locked
cargo run --locked
```

### Debugging a live canvas

- Focused canvas interaction runs without an app frame cap. After 250 ms of inactivity the editor resumes idle pacing or waits for events. Recording and interactive replay stay at 60 Hz; background tests run uncapped.
- **M** toggles statistics independently of **Shift+M**, which outlines and labels visible object bounds and draws center axes. Clean mode hides both. Both bindings are editable in **/**.
- **View** shows visible vs. indexed objects. The inventory breaks the drawing down by type. **Textures** counts uploaded image textures. **Scene** shows whether the renderer drew directly, rebuilt its dense-scene texture or reused it.
- The chart shows up to 90 simulation updates. **Work** and **Peak** are the mean and maximum elapsed milliseconds from frame processing through drawing commands, before the overlay, buffer swap, native event wait and frame cap. Red bars exceed the 6.94 ms work budget for 144 Hz. This is not GPU execution time. Paused replay redraws don't advance the chart.
- Camera center and pointer coordinates are in world units, with more precision as you zoom in. **Screen** is the pointer in window pixels, useful for authoring scenarios.
- **Generate a large disposable drawing:** `python3 tools/make-stress-board.py .draw-app/performance-stress.draw`. Open it via **File → Open…**. The default has 512 bookmarks, 72,704 strokes and shapes, and 16,640 labels across 256 tiles. Try the Overview and Detail bookmarks, zoom out to fit all content, and drag a large selection to exercise previews. Use `--side 8` for a lighter board or `--side 32` to quadruple the default load. The generator does not overwrite existing files. For a build without layering, choose a new filename and add `--version 6`.
- **Use a disposable drawing for stress tests.** Holding **H** adds 50 undoable strokes per update inside the current viewport. **Shift+H** puts the same load two viewport widths to the right. These are real edits. For a reproducible comparison run `./run-test.sh debug_tools`; it compares normal and debugger traces and snapshots using `tests/debug_tools.steps`.

### Iterate on an interactive prototype

1. Drag a trusted local HTML file onto the board. Leave room for feedback.
2. Press **G**, double-click the new card's header and check the folder before approving scripts. Click inside to interact. Drag the header in Select mode to move it, or use the selection resize handle to scale it. The page follows the board as you pan and zoom.
3. Click back on the canvas. Use **T** and **Enter** to leave notes beside the page and draw arrows toward it. Native pages sit above the canvas, so keep annotations outside the page. To review one of several prototypes, select its header with **G**.
4. Edit the source in your editor, select the card and use **Edit → Reload HTML Preview**. Refresh resets page state. Your annotations and card stay in place. Board undo does **not** undo file edits; use version control for those.

Click **Fullscreen** in a preview header to temporarily show just that page on your display. Press **Esc** or click **Back to board** in the strip at the top to return. This uses the same browser without reloading or changing the saved card. Other previews hide until you return. On the board, **Esc** dismisses the current picker or menu, cancels a text draft, or clears the selection; it never quits Draw-app.

Local HTML is measured on load and reload. The card tries to fit the entire page, shrinking to 40% at normal zoom if necessary. Long pages still scroll rather than getting clipped or becoming unreadable. For best results, use a responsive layout that works at **632 × 400 CSS pixels** and expands in fullscreen. External websites retain their own scrolling behavior. With a visible preview the focused editor pumps events at up to 120 Hz. WebKit/WebView2 and the display determine the page's actual animation rate.

The page may hide while the prompt is open or at extreme zoom. Opening a drawing or redoing the card never executes HTML. Reapprove by double-clicking the header. While a page is open, a connected Live Board client can request a reload, including updated scripts. Approval is not a sandbox: trust the folder and the agent. No page DOM or screenshot is sent to Pi by the board.

On macOS, check local JS loading, scaling and refresh without contacting a website:

```sh
clang -fobjc-arc -framework AppKit -framework WebKit examples/inline_html_smoke.m src/media/browser.m -o target/inline-html-smoke && target/inline-html-smoke
```

### Live board (macOS, Windows with Unix-domain sockets, and Linux)

Click the **LIVE** button next to the zoom controls, or open **View → Live Board…**. Confirm **Enable**, then choose **Copy socket** for a trusted local client. This separate interface has broader permissions than Ask Pi, including web views and file imports. Leave it off for Ask Pi.

A filled blue dot on **LIVE** and the window title show when sharing is on. Click **LIVE** again to copy the path or **Stop sharing**. Closing the window also stops sharing. To opt in at launch instead, `cargo run --locked -- run --live-board` prints the socket path in the terminal.

To connect manually from a second terminal, set `DRAW_APP_BOARD_SOCKET` to the copied socket path and use:

```sh
cargo run --locked -- board inspect
cargo run --locked -- board watch
```

`inspect` shows board context (title, purpose, links, named regions, viewport), selected IDs, and a bounded page of objects. Use `inspect --selection`, `inspect --region NAME`, `inspect --near ID`, `inspect --id ID`, or `inspect --details` for geometry and styles. `watch` streams updated overviews as JSON lines. Apply edits from stdin against the revision you inspected (replace `0` if the board has changed):

```sh
printf '%s\n' '[{"op":"add_text","at":[-100,20],"text":"Agent note"}]' \
  | cargo run --locked -- board apply --revision 0
```

An agent can add text or strokes, edit text, move objects, and delete them. The whole batch is undoable in one step. Stale batches are rejected, and editing waits until the user's gesture or text draft is finished. This works from an existing terminal; Draw-app does not embed a terminal or run commands from board content. See the [live board guide for agents](docs/live-board-agent-guide.md) for the edit reference and clipboard workflows, or the [recipes](docs/live-board-examples.md) for diagrams, brush marks, charts, grouped edits, and metadata.

### Project boards and recovery

A normal launch opens or creates an autosaved board at `.draw-app/boards/default.draw` in the launch directory, even if it isn't a Git checkout. Draw-app doesn't search parent directories. **Save** writes to that board without prompting for a filename; **Open** still shows a file picker. Explicit `run --project` and `run --recover` take precedence; replay launches don't create or reopen the default board.

To open a board in another directory or pick a named board explicitly:

```sh
cargo run --locked -- run --project /path/to/project
cargo run --locked -- run --project /path/to/project --board PROJ-123
```

The first command opens or creates `/path/to/project/.draw-app/boards/default.draw`; the second uses `PROJ-123.draw`. Use **View → Live Board…** to share either board with an agent. Project boards are local by default: Draw-app creates a `.draw-app/.gitignore` if one doesn't exist. If you want to share a board in Git, explicitly add its `.draw` file. Only one Draw-app window can open a given board at a time in project mode. **Open** or **Save As** to a different file leaves project mode in that window.

Project boards autosave committed edits, agent batches, undo/redo and history jumps. The first unsaved change starts a two-second batch; subsequent edits don't restart the timer. Writes run in the background, appending only changes between occasional atomic checkpoints. The title shows **Saving…**, **Saved**, or **Autosave failed**. Wait for **Saved** before forcibly terminating the process. Geometry previews and text drafts aren't saved. Draw-app waits for the latest project save on a normal close.

Ordinary drawings keep a separate recovery snapshot after committed changes; this never overwrites a manually saved file. To recover after a crash:

```sh
cargo run --locked -- recovery
cargo run --locked -- run --recover /path/printed/by/recovery/recovery.draw
```

Recovery opens a copy as an unsaved, untitled drawing. Save it wherever you want and remove the old snapshot when you no longer need it. Recovery files are stored in the user's application state directory, not the system temp directory; `DRAW_APP_RECOVERY_DIR` overrides that location.

### History

Open **Edit → History** (default **Ctrl+Shift+H**) to see the current path, newest edits first. Hover a row to preview that state on the canvas; click to restore it. Use the numbered marker at a fork to see its branches, and **Browse** to preview a branch's later states without switching to it. Drag the scrollbar to move quickly through long histories.

Editing after Undo makes a new branch rather than deleting the old future. Undo goes to the parent state; Redo follows the last-used branch. Saves keep all branches and the current position, with no fixed edit-count limit. Older drawings open with their existing undo and redo steps on one path. Use **Save As** for a standalone copy of a journaled project board; the copy keeps the same history.

### In-place development reload (macOS)

Save your existing board and start a resident dev window from the checkout:

```sh
./run-hot-reload.sh --open /path/to/board.draw
```

Omit `--open` to start with a blank board. This mode requires Python 3, CMake, and the normal Rust and macOS build tools. Changes to editor source and assets rebuild the full editor library (input, tools, commands, overlays, rendering, and replay). The host swaps it at a safe frame boundary without closing the window or replacing the live-board socket. A failed build or incompatible library leaves the running editor in place.

Reload preserves the drawing, undo/redo, selection, camera, and unsaved status. Inspect again before applying edits because the board revision advances. Transient panels, media playback, and the in-app clipboard cache reset. The resident host, native menu definitions, and native libraries still require a normal restart to pick up changes. Retired libraries stay mapped until this development window closes.

### Checkpoint-and-restart development reload

On macOS or Linux with Python 3, save your existing board and start a dev window from the checkout:

```sh
python3 dev-reload.py --open /path/to/board.draw
```

Omit `--open` to start with a blank board. The runner prints one private socket path; set `DRAW_APP_BOARD_SOCKET` to that path for the whole session. Source, asset, or Cargo file changes trigger a locked debug build. If it succeeds, the app waits for active gestures, text drafts, and replay or recording to finish, then checkpoints the drawing and restarts the window. A failed build leaves the old window open.

Reload keeps undo/redo, the viewport and selection, the original save path and unsaved status, and the live-board object IDs. The socket briefly disconnects and the revision advances: inspect again before applying edits and restart any `board watch`. This is a process restart, not in-place code replacement; transient UI and media playback reset. Close the window normally to stop the runner. Reload checkpoints do not replace your saved drawing.

### Testing

Prefer Rust unit tests for tool rules. For end-to-end cases, write `tests/NAME/NAME.steps` instead of hand-editing numeric events. `./run-test.sh` compiles these with Python 3 and uses the same player and golden snapshots as raw recordings. See `tests/text_edit/text_edit.steps`. Commands: `key Ctrl+V`, `hold K 15` (frames), `click 500 350`, `move 600 300`, `wheel -5` (halve zoom), `drag 100 200 150 220 200 250` (one or more destinations), `type "Hello"`, `wait 3` (frames). Coordinates are screen pixels; `#` starts a comment. To debug, redirect `python3 tests/replay.py tests/text_edit/text_edit.steps` to a temporary `.rae`. Keep raw recordings for exact timing and unusual input.

Run all unit tests and the input replay regression test with:

```sh
./run-test.sh
./run-test.sh --list
./run-test.sh persistent_groups debug_tools --keep-artifacts
./run-test.sh --jobs 1   # Run replays serially
```

The Rust runner prints progress, per-case timings, Rust test counts, and a final summary. Terminal output is styled by default; redirected output is plain. Use `--color always` to force styling or `--color never` to disable it. On failure it prints a rerun command and keeps the run directory with logs, any generated replay input, actual snapshots, and frame traces. Snapshot mismatches include a diff excerpt and `snapshot.diff`; debugger mismatches name the first divergent frame and its fields. Stress replays report the actual per-batch seeds and the frames where they were used. The replay timeout is 90 seconds per process; override it with `--timeout SECONDS`. **Traces include typed characters**; check them before sharing artifacts.

After the Rust unit tests and a single replay build, the runner executes replay cases in parallel (up to four workers by default, limited by available CPUs). Set `-j N` or `--jobs N` to adjust concurrency. Results print as cases finish; each case gets a separate artifact directory.

The runner uses `test --quit-after-replay --background`: Raylib renders in a hidden window, replay inputs stay inside the app, and the system clipboard is untouched. A graphical session is still required. For a visible interactive debugger, omit `--background`.

Each replay test lives in `tests/<name>/`, with `<name>.steps` or `<name>.rae` as its input and `expected-state.json` as its expected observable drawing state. `run-test.sh` discovers all such directories. A fixture’s `clipboard.png` or `clipboard.txt` seeds the replay’s private clipboard, which otherwise starts empty. Replay tests intentionally do not compare application save files, so unrelated persistence-format changes do not invalidate them.

For the CPU visibility benchmark, run `cargo test --locked --release viewport_cost -- --ignored --nocapture`. This measures querying 50,000 cached object bounds, not drawing frames or GPU time. For interactive load testing hold **H** in a disposable document. Dense views cache the committed drawing separately from live previews. Outside recording and replay the app waits for native events after 250 ms of inactivity.

Raylib does not record typed characters. Replay files can use draw-app event type `24`, with a
Unicode code point in the first parameter, to replay text input deterministically.

To inspect a replay interactively, run it in debug mode:

```sh
cargo run -- test --replay-path tests/draw_with_color_change/draw_with_color_change.rae --debug-replay
```

Playback uses recorded mouse positions, buttons, and scrolling without moving your system cursor. You can use the mouse for debugger controls while paused.

The panel shows the last and next decoded events, held inputs, recorded pointer, and frame progress. **Stats** and **Bounds** can be toggled while paused or finished without advancing the replay. To run through a particular zero-based frame and pause after its update:

```sh
work=$(mktemp -d)
python3 tests/replay.py tests/text_edit/text_edit.steps > "$work/edit.rae"
cargo run --locked -- test --replay-path "$work/edit.rae" --debug-replay \
  --pause-at-frame 9 --trace-path "$work/trace.jsonl"
```

`--trace-path` also works without `--debug-replay`. It requires a new file and writes one JSON line per simulated update, including empty input frames but excluding paused redraws and startup. Each row includes the frame, cumulative event count, newly consumed events, gesture and draft state, active tool, camera, pointer, history, selection count and renderer statistics. Timing is omitted so you can compare runs with `diff`. Event stepping can produce multiple updates with the same frame number. **Traces include typed characters**; check them before sharing.

The drawing window remains responsive and provides buttons for stepping one recorded frame, one
event, or one complete left-mouse stroke, and for continuing playback. The same controls are
bound by default to `F6`, `F7`, `F8`, and `F5`; press the pause/continue shortcut again to pause continuous playback. A stroke
step also completes a stroke that was partially advanced with frame or event steps. While paused,
rendering continues but application input simulation and regular app controls do not mutate state.

Saving and loading are covered separately by a Rust round-trip unit test in
`src/persistence.rs`.
