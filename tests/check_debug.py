"""Compare the full replay pipeline without a giant random-stroke golden file."""
import json
from pathlib import Path
import subprocess
import tempfile

from replay import compile_replay


def run(directory, name, *options):
    trace = directory / f'{name}.jsonl'
    snapshot = directory / f'{name}.json'
    result = subprocess.run([
        'cargo', 'run', '--locked', '--quiet', '--', 'test',
        '--replay-path', directory / 'stress.rae', '--trace-path', trace,
        '--snapshot-path', snapshot, '--quit-after-replay', *options,
    ], capture_output=True, text=True, timeout=90)
    if result.returncode:
        raise SystemExit(result.stdout + result.stderr)
    return [json.loads(line) for line in trace.read_text().splitlines()], snapshot.read_bytes()


with tempfile.TemporaryDirectory() as tmp:
    directory = Path(tmp)
    scenario = compile_replay(Path(__file__).with_name('debug_tools.steps'))
    (directory / 'stress.rae').write_text(scenario)
    last = int(scenario.splitlines()[-1].split()[1])
    rows, snapshot = run(directory, 'normal')
    stepped, after = run(directory, 'debug', '--debug-replay', '--pause-at-frame', str(last))
    assert [row['frame'] for row in rows] == list(range(last + 1)), 'Missing or duplicate update'
    assert len(stepped) == len(rows), 'Debugger update count differs'
    for normal, debug in zip(rows, stepped):
        assert normal == debug, f'Trace diverged: {normal} != {debug}'
    assert snapshot == after, 'Debugger changed final drawing'
    assert any(row['render']['visible'] == 150 and row['render']['indexed'] == 250
               for row in rows), 'Offscreen load was not culled'
    assert rows[-1]['render']['visible'] == 0, 'Next area should be empty'
    assert rows[-1]['render']['inventory']['strokes'] == 250, 'Lost benchmark strokes'
