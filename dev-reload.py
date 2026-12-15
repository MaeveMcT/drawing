#!/usr/bin/env python3
"""Rebuild and restart an opted-in Draw-app window without replacing its socket path."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parent
RELOAD_EXIT = 75  # Agreed with src/dev_reload.rs.


def sources():
    paths = [ROOT / name for name in ('Cargo.toml', 'Cargo.lock', 'build.rs')]
    for directory in ('src', 'assets', '.cargo'):
        paths.extend(sorted((ROOT / directory).rglob('*')))
    stamps = []
    for path in paths:
        try:
            if path.is_file():
                stat = path.stat()
                stamps.append((path, stat.st_mtime_ns, stat.st_size))
        except FileNotFoundError:  # Editors may replace files while we scan.
            pass
    return stamps


def build():
    executable = None
    with subprocess.Popen(
        ['cargo', 'build', '--locked', '--bin', 'draw-app',
         '--message-format=json-render-diagnostics'],
        cwd=ROOT, stdout=subprocess.PIPE, text=True,
    ) as cargo:
        for line in cargo.stdout:
            message = json.loads(line)
            if message['reason'] == 'compiler-message':
                sys.stderr.write(message['message'].get('rendered') or '')
            elif message['reason'] == 'compiler-artifact' and message.get('executable'):
                executable = message['executable']
        return executable if cargo.wait() == 0 else None


def run(directory, open_path):
    stamps = sources()
    executable = build()
    if executable is None:
        return 1
    socket = directory / 'board.sock'
    marker = directory / 'reload'
    print('Watching source files. Close the Draw-app window normally to stop.', flush=True)
    flags = ['--open', str(open_path)] if open_path is not None else []
    while True:
        with subprocess.Popen(
            [executable, 'dev-worker', '--directory', str(directory), *flags], cwd=ROOT,
        ) as worker:
            try:
                while worker.poll() is None:
                    time.sleep(0.5)
                    current = sources()
                    if current == stamps or marker.exists() or worker.poll() is not None:
                        continue
                    stamps = current
                    candidate = build()
                    if candidate is None:
                        print('Build failed; keeping the current window.', file=sys.stderr)
                    elif worker.poll() is None:
                        executable = candidate
                        marker.touch()
            except KeyboardInterrupt:
                worker.terminate()
                raise
            if worker.returncode != RELOAD_EXIT:
                return worker.returncode
        # Only unlink once the old listener has stopped. The next worker
        # restores the same IDs at a newer revision before processing requests.
        socket.unlink()
        flags = ['--resume']


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--open', type=Path, help='open an existing drawing on the first launch')
    args = parser.parse_args()
    if os.name != 'posix':
        parser.error('dev reload requires Unix-domain sockets')
    directory = Path(tempfile.mkdtemp(prefix='draw-dev-', dir='/tmp'))
    status = 1
    try:
        status = run(directory, args.open.resolve() if args.open is not None else None)
    except KeyboardInterrupt:
        status = 130
    finally:
        checkpoint = directory / 'session.json'
        if status != 0 and checkpoint.exists():
            print(f'Last reload checkpoint kept at: {checkpoint}', file=sys.stderr)
        else:
            shutil.rmtree(directory)
    return status if status >= 0 else 128 - status


if __name__ == '__main__':
    sys.exit(main())
