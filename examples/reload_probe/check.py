#!/usr/bin/env python3
"""Exercise two Rust dylibs against a single host-owned, hidden Raylib window."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / 'tools'))
from reload_build import cargo_artifact, native_libraries


def main():
    target, env = native_libraries()
    executable = cargo_artifact(target, env, 'shared-raylib', 'example', 'reload_probe_host')
    if executable is None:
        sys.exit(1)
    with tempfile.TemporaryDirectory(prefix='draw-reload-probe-') as directory:
        candidates = []
        for generation in ('first', 'incompatible', 'second'):
            artifact = cargo_artifact(target, dict(env, DRAW_APP_PROBE_GENERATION=generation),
                                      'shared-raylib', 'example', 'reload_probe_editor')
            if artifact is None:
                sys.exit(1)
            candidate = Path(directory) / (generation + '.dylib')
            shutil.copyfile(artifact, candidate)
            candidates.append(candidate)
        subprocess.run([executable, *candidates], check=True)


if __name__ == '__main__':
    main()
