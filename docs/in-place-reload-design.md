# In-place editor reload

In the opt-in macOS runner (`python3 hot-reload.py`), input handling, commands, tools, overlays, rendering, and replay all run from a reloadable editor library. The normal build stays statically linked. `dev-reload.py` is a separate checkpoint-and-restart runner.

## Ownership

- The resident executable owns the main-thread Raylib window, native menu, board socket listener, and library loader. `src/reload_host.rs` exposes their services through the narrow interface in `src/reload_abi.rs`. JSON passes commands and board requests between builds without sharing Rust container layouts or allocators. The only borrowed Raylib values are its two zero-sized tokens from the locked crate; the library does not construct or drop its own window handle.
- The editor generation owns the drawing, camera, UI, frame processing, and editor GPU resources. It drops those resources when returning to the host. It detaches Raylib's automation list before freeing it. Transient state such as media playback and UI panels is rebuilt on entry.
- Both use the same shared Raylib instance; static copies would have separate window, input, and graphics globals. The native media adapter and raygui are also shared libraries, and native menu classes are installed only by the host. The runner builds raygui from the locked `raylib-sys` source because raylib-rs 6’s `nobuild` mode omits it. Compatible editor libraries stay mapped until process exit to avoid invalidating native or thread-local callbacks that might outlive a generation. Changes to host code or resident native libraries require a restart.

## Reload transaction

1. `hot-reload.py` builds a uniquely named candidate. It only publishes the candidate after a successful build. At a safe frame boundary with no active canvas gesture, text draft, replay, or recording, the editor asks the host to validate it.
2. If the library and its versioned C interface can be loaded, the running editor checkpoints the drawing and session. This does not save over the user's drawing. It then returns to the host without dropping the native window or listener.
3. The candidate validates the checkpoint and restores the session. A candidate that rejects the session or fails during startup falls back to the previous editor. Once a generation has started, a failure is reported instead of silently restoring a potentially stale checkpoint.
4. The board retains its object IDs, document identity, and socket; its revision advances so outstanding edits from the old generation fail safely. Closing the window stops the runner.

## Verification

On a macOS graphical session:

- `python3 examples/reload_probe/check.py` builds shared Raylib from the locked source. Two editor libraries draw different colors into the same hidden host window and GPU texture, with a deliberately incompatible library rejected between them.
- `python3 examples/reload_probe/editor_smoke.py` runs the full watcher and editor from a disposable checkout. It rejects an invalid library and a broken Rust build, rolls back a startup failure, and verifies a real source change takes effect with the same process, socket inode, object IDs, and undo history on a private board. The host checks that its native window handle is unchanged during the swap.
