"""Build helpers for the macOS in-place editor and the shared-window probe."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]


def native_libraries(with_media=False):
    if sys.platform != 'darwin':
        raise RuntimeError('In-place editor reload currently targets macOS.')
    host = next(line.split()[1] for line in subprocess.check_output(
        ['rustc', '-vV'], text=True, cwd=ROOT).splitlines() if line.startswith('host: '))
    metadata = json.loads(subprocess.check_output([
        'cargo', 'metadata', '--locked', '--format-version=1', '--filter-platform', host,
    ], cwd=ROOT))
    packages = {p['id']: p for p in metadata['packages']}
    nodes = {n['id']: n for n in metadata['resolve']['nodes']}
    app = nodes[metadata['resolve']['root']]
    raylib_id = next(dep['pkg'] for dep in app['deps'] if dep['name'] == 'raylib')
    sys_id = next(dep['pkg'] for dep in nodes[raylib_id]['deps'] if dep['name'] == 'raylib_sys')
    package = packages[sys_id]
    source = Path(package['manifest_path']).parent / 'raylib'
    target = Path(metadata['target_directory'])
    native = ROOT / 'src/media/av_player.m'
    browser = ROOT / 'src/media/browser.m'
    # Changing the resident native adapter gets a different install directory.
    digest = '-' + hashlib.sha256(native.read_bytes() + browser.read_bytes()).hexdigest()[:12] if with_media else ''
    build = target / f'shared-raylib-{package["version"]}-{host}{digest}'
    libraries = build / 'raylib'
    # The hidden-window test uses glfwInitHint, usually hidden by shared Raylib.
    subprocess.run([
        'cmake', '-S', source, '-B', build, '-DBUILD_SHARED_LIBS=ON',
        '-DBUILD_EXAMPLES=OFF', '-DCMAKE_BUILD_TYPE=Release', '-DUSE_EXTERNAL_GLFW=OFF',
        '-DCMAKE_C_FLAGS=-D_GLFW_BUILD_DLL',
    ], cwd=ROOT, check=True)
    subprocess.run(['cmake', '--build', build, '--parallel'], cwd=ROOT, check=True)
    # raylib-rs 6's nobuild mode skips raygui. Build the locked wrapper once
    # so the host and every editor generation share the same raygui state.
    raygui = libraries / 'libdraw_raygui.dylib'
    if not raygui.exists():
        output = libraries / f'.raygui-{os.getpid()}.dylib'
        try:
            subprocess.run([
                'clang', '-dynamiclib', '-O2', source.parent / 'binding/rgui_wrapper.c',
                '-L', libraries, '-lraylib',
                '-install_name', '@rpath/libdraw_raygui.dylib', '-o', output,
            ], cwd=ROOT, check=True)
            output.replace(raygui)
        finally:
            output.unlink(missing_ok=True)
    if with_media and not (libraries / 'libdraw_media.dylib').exists():
        output = libraries / f'.media-{os.getpid()}.dylib'
        try:
            subprocess.run([
                'clang', '-dynamiclib', '-O2', '-fobjc-arc', native, browser,
                '-framework', 'WebKit', '-framework', 'AppKit',
                '-framework', 'AVFoundation', '-framework', 'Foundation',
                '-framework', 'CoreMedia', '-framework', 'CoreVideo',
                '-install_name', '@rpath/libdraw_media.dylib', '-o', output,
            ], cwd=ROOT, check=True)
            output.replace(libraries / 'libdraw_media.dylib')
        finally:
            output.unlink(missing_ok=True)
    return target, dict(os.environ, DRAW_APP_SHARED_RAYLIB_DIR=str(libraries))


def cargo_artifact(target, env, feature, kind, name):
    artifact = None
    with subprocess.Popen([
        'cargo', 'build', '--locked', '--target-dir', target, '--features', feature,
        '--' + kind, name, '--message-format=json',
    ], cwd=ROOT, env=env, stdout=subprocess.PIPE, text=True) as cargo:
        for line in cargo.stdout:
            message = json.loads(line)
            if message['reason'] == 'compiler-message':
                sys.stderr.write(message['message'].get('rendered') or '')
            elif message['reason'] == 'compiler-artifact' and message['target']['name'] == name:
                artifact = message['executable'] or next(
                    path for path in message['filenames'] if path.endswith('.dylib')
                )
        return Path(artifact) if cargo.wait() == 0 and artifact else None
