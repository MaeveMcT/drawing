#!/usr/bin/env python3
"""Exercise the real watcher, failed builds, and editor swaps in a disposable checkout."""
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]


def until(check, description, limit=90):
    deadline = time.monotonic() + limit
    while time.monotonic() < deadline:
        if value := check():
            return value
        time.sleep(0.1)
    raise AssertionError(description)


def board(path, command, **fields):
    with socket.socket(socket.AF_UNIX) as stream:
        stream.settimeout(5)
        stream.connect(str(path))
        stream.sendall(json.dumps(dict(command=command, **fields)).encode() + b'\n')
        with stream.makefile('rb') as reply:
            return json.loads(reply.readline())


def check(checkout, log_path):
    log = log_path.read_text
    match = until(lambda: re.search(r'Live board socket: (.+)', log()), 'host never started')
    path = Path(match[1])
    inode = path.stat().st_ino
    pid = int(until(lambda: re.search(r'resident Draw-app PID: (\d+)', log()), 'no host PID')[1])
    initial = board(path, 'inspect')
    text = 'before swap ' * 10
    edits = [dict(op='add_text', at=[12, 20 * i], text=text) for i in range(70)]
    applied = board(path, 'apply', revision=initial['revision'], edits=edits)
    assert applied['status'] == 'applied', applied
    before = board(path, 'inspect')
    assert len(before['objects']) == 70  # Also exercises snapshots above Darwin's socket buffer size.

    candidate = path.parent / 'editor-invalid.dylib'
    candidate.write_bytes(b'not a dylib')
    staging = path.parent / 'smoke-candidate'
    staging.write_text(candidate.name + '\n')
    staging.replace(path.parent / 'candidate')
    until(lambda: 'Reload candidate rejected' in log(), 'invalid library not rejected')
    assert board(path, 'inspect') == before

    source = checkout / 'src/live_board.rs'
    original = source.read_text()
    source.write_text(original + '\nfn broken_build( {\n')
    until(lambda: 'Build failed; keeping the current editor.' in log(), 'compile failure not reported')
    assert board(path, 'inspect') == before
    assert board(path, 'apply', revision=before['revision'], edits=edits[:1])['status'] == 'applied'
    before = board(path, 'inspect')

    entry = checkout / 'examples/hot_editor.rs'
    original_entry = entry.read_text()
    startup = 'let _ = env_logger::try_init();'
    assert original_entry.count(startup) == 1
    entry.write_text(original_entry.replace(startup, 'assert_eq!(launch.resume, 0, "startup probe");'))
    source.write_text(original)
    until(lambda: 'Candidate could not start; restoring the previous editor.' in log(),
          'startup failure did not roll back')
    rolled_back = board(path, 'inspect')
    assert rolled_back['objects'] == before['objects']
    assert rolled_back['revision'] > before['revision']
    before = rolled_back
    entry.write_text(original_entry)

    # Change the actual editor's inspect behavior, not a special test branch.
    needle = 'Some(text.content.clone())'
    assert original.count(needle) == 1
    source.write_text(original.replace(needle, 'Some(format!("{} [generation two]", text.content))'))

    def after_swap():
        state = board(path, 'inspect')
        if (state['status'] == 'board' and state['revision'] > before['revision']
                and state['objects'][0]['text'].endswith(' [generation two]')):
            return state
        return None

    after = until(after_swap, 'changed editor never took over')
    assert after['document'] == before['document']
    for new, old in zip(after['objects'], before['objects'], strict=True):
        assert new == dict(old, text=old['text'] + ' [generation two]'), (new, old)
    assert path.stat().st_ino == inode
    os.kill(pid, 0)
    assert f'Switching editor in place (PID {pid})' in log()
    session = json.loads((path.parent / 'session.json').read_text())
    history = session['board']['drawing']['history']
    assert history['current'] == history['tip'] == len(history['edits']) == 2
    print('Full editor changed behavior in place; PID, socket, objects, and undo history survived.')


def main():
    if sys.platform != 'darwin':
        sys.exit('The full editor reload smoke test currently targets macOS.')
    with tempfile.TemporaryDirectory(prefix='draw-hot-smoke-') as scratch:
        checkout = Path(scratch) / 'checkout'
        checkout.mkdir()
        for name in ('Cargo.toml', 'Cargo.lock', 'build.rs', 'hot-reload.py'):
            shutil.copy2(ROOT / name, checkout)
        for name in ('src', 'assets', 'examples', 'tools', '.cargo'):
            if (ROOT / name).exists():
                shutil.copytree(ROOT / name, checkout / name, ignore=shutil.ignore_patterns('__pycache__'))
        log_path = Path(scratch) / 'runner.log'
        with log_path.open('w') as log:
            env = dict(os.environ, CARGO_TARGET_DIR=str(Path(scratch) / 'target'))
            runner = subprocess.Popen([sys.executable, 'hot-reload.py', '--background'],
                                      cwd=checkout, stdout=log, stderr=log, env=env)
            try:
                check(checkout, log_path)
            except Exception:
                print(log_path.read_text(), file=sys.stderr)
                raise
            finally:
                if runner.poll() is None:
                    runner.send_signal(signal.SIGINT)
                try:
                    runner.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    runner.kill()
                    runner.wait()
                match = re.search(r'Live board socket: (.+)', log_path.read_text())
                if match:
                    shutil.rmtree(Path(match[1]).parent, ignore_errors=True)


if __name__ == '__main__':
    main()
