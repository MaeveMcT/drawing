"""Compile a readable scenario to Raylib automation events on stdout."""
import shlex
import sys
from pathlib import Path

KEYS = dict(enter=257, escape=256, tab=258, backspace=259, delete=261,
            right=262, left=263, down=264, up=265, space=32,
            shift=340, ctrl=341, alt=342, cmd=343)
KEYS.update({f'f{i}': 289+i for i in range(1, 13)})


def key(name):
    if len(name) == 1 and name.isascii():
        return ord(name.upper())
    return KEYS[name.lower()]


def compile_replay(path):
    events = []
    frame = 0

    def emit(kind, a=0, b=0):
        events.append(f'e {frame} {kind} {a} {b} 0 0')

    for line, source in enumerate(path.read_text(encoding='utf8').splitlines(), 1):
        try:
            words = shlex.split(source, comments=True)
            if not words:
                continue
            op, *args = words
            if op in ('key', 'hold'):
                if op == 'hold':
                    chord, count = args
                    duration = int(count)
                    if duration < 1:
                        raise ValueError('hold needs at least one frame')
                else:
                    chord, = args
                    duration = 1
                keys = [key(k) for k in chord.split('+')]
                for k in keys:
                    emit(2, k)
                frame += duration
                for k in reversed(keys):
                    emit(1, k)
            elif op == 'wheel':
                delta, = args
                emit(8, 0, int(delta))
            elif op == 'type':
                text, = args
                for ch in text:
                    emit(24, ord(ch))
                    frame += 1
                continue
            elif op in ('move', 'click', 'rightclick', 'drag'):
                if len(args) % 2 or (len(args) < 4 if op == 'drag' else len(args) != 2):
                    raise ValueError('expected x y pairs')
                emit(7, int(args[0]), int(args[1]))
                if op != 'move':
                    frame += 1
                    button = int(op == 'rightclick')
                    emit(6, button)
                    for i in range(2, len(args), 2):
                        frame += 1
                        emit(7, int(args[i]), int(args[i+1]))
                    frame += 1
                    emit(5, button)
            elif op == 'wait':
                count, = args
                if int(count) < 0:
                    raise ValueError('negative delay')
                frame += int(count)
                continue
            else:
                raise ValueError(f'unknown action: {op}')
            frame += 1
        except (KeyError, ValueError) as error:
            raise SystemExit(f'{path}:{line}: {error}') from error
    emit(0)
    # Raylib 5.5 skips the last event if its line isn't terminated.
    return '\n'.join([f'c {len(events)}', *events, ''])


if __name__ == '__main__':
    sys.stdout.write(compile_replay(Path(sys.argv[1])))
