"""Compatibility entry point for the Rust harness's debugger comparison."""
import os
from pathlib import Path
import sys

if __name__ == '__main__':
    runner = str(Path(__file__).resolve().parents[1] / 'run-test.sh')
    os.execv(runner, [runner, 'debug_tools', *sys.argv[1:]])
