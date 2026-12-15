#!/usr/bin/env python3
"""Swap the Draw-app editor in place in a resident macOS window (development only)."""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile
import time

from tools.reload_build import ROOT, cargo_artifact, native_libraries

HOST_FILES = (
    'Cargo.toml', 'Cargo.lock', 'build.rs', 'src/main.rs', 'src/desktop.rs',
    'src/reload_host.rs', 'src/reload_abi.rs', 'src/media/av_player.m', 'src/media/browser.m',
    'hot-reload.py', 'tools/reload_build.py',
)


def stamps(paths):
    result = []
    for path in paths:
        try:
            if path.is_file():
                stat = path.stat()
                result.append((path, stat.st_mtime_ns, stat.st_size))
        except FileNotFoundError:
            pass  # An editor replaced a file while we scanned.
    return sorted(result)


def editor_sources():
    paths = {ROOT / 'examples/hot_editor.rs'}
    for directory in ('src', 'assets', '.cargo'):
        paths.update((ROOT / directory).rglob('*'))
    return stamps(paths.difference(ROOT / name for name in HOST_FILES))


def run(directory, open_path, background):
    previous_host = stamps(ROOT / name for name in HOST_FILES)
    previous_editor = editor_sources()
    target, env = native_libraries(with_media=True)
    cargo_target = target / 'hot-editor-cargo'

    def build_editor(generation):
        artifact = cargo_artifact(cargo_target, env, 'hot-editor', 'example', 'hot_editor')
        if artifact is None:
            return None
        candidate = directory / f'editor-{generation}.dylib'
        shutil.copyfile(artifact, candidate)
        return candidate

    executable = cargo_artifact(cargo_target, env, 'hot-editor', 'bin', 'draw-app')
    first = build_editor(0) if executable else None
    if first is None:
        return 1
    # Keep the running executable separate from concurrent Cargo builds.
    resident = directory / 'draw-app-host'
    shutil.copy2(executable, resident)
    args = [resident, 'hot-host', '--directory', directory, '--editor', first]
    if open_path is not None:
        args += ['--open', open_path]
    if background:
        args += ['--background']
    marker = directory / 'candidate'
    staging = directory / 'candidate.tmp'
    generation = 1
    with subprocess.Popen(args, cwd=ROOT) as host:
        print(f'Watching editor sources; resident Draw-app PID: {host.pid}.', flush=True)
        try:
            while host.poll() is None:
                time.sleep(0.4)
                current_host = stamps(ROOT / name for name in HOST_FILES)
                if current_host != previous_host:
                    print('Resident host changed; restart this dev session to pick up host changes.', flush=True)
                    previous_host = current_host
                current_editor = editor_sources()
                if current_editor == previous_editor or marker.exists() or host.poll() is not None:
                    continue
                previous_editor = current_editor
                candidate = build_editor(generation)
                generation += 1
                if candidate is None:
                    print('Build failed; keeping the current editor.', flush=True)
                elif host.poll() is None:
                    staging.write_text(candidate.name + '\n')
                    staging.replace(marker)
        except KeyboardInterrupt:
            host.terminate()
            raise
        return host.returncode


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--open', type=Path, help='open a drawing in the resident window')
    parser.add_argument('--background', action='store_true', help=argparse.SUPPRESS)
    args = parser.parse_args()
    directory = Path(tempfile.mkdtemp(prefix='draw-hot-', dir='/tmp'))
    status = 1
    try:
        status = run(directory, args.open.resolve() if args.open else None, args.background)
    except KeyboardInterrupt:
        status = 130
    except (RuntimeError, subprocess.CalledProcessError) as error:
        print(error, flush=True)
    finally:
        checkpoint = directory / 'session.json'
        if status != 0 and checkpoint.exists():
            print(f'Last reload checkpoint kept at: {checkpoint}', flush=True)
        else:
            shutil.rmtree(directory)
    return status if status >= 0 else 128 - status


if __name__ == '__main__':
    raise SystemExit(main())
