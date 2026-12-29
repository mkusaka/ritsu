"""Compare the matrix's actual Cargo selectors with the workspace, without building."""
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

metadata = subprocess.check_output(
    ['cargo', '+stable', 'metadata', '--locked', '--no-deps', '--format-version=1']
)
packages = {p['name']: p['targets'] for p in json.loads(metadata)['packages']}
expected = ['ritsu-check --lib', 'ritsu-check --doc', 'ritsu-core-proto --test hostile_shuttle']
expected += [f"ritsu-check --test {t['name']}" for t in packages['ritsu-check'] if 'test' in t['kind']]

workflow = Path('.github/workflows/deep-checks.yml').read_text()
parts = re.search(r'(?m)^        part: \[([^]]+)\]', workflow)[1].split(', ')
actual = []
with tempfile.TemporaryDirectory() as folder:
    cargo = Path(folder) / 'cargo'
    cargo.write_text('#!/bin/sh\necho "$@"\n')
    cargo.chmod(0o755)
    for part in parts:
        commands = subprocess.check_output(
            ['bash', 'scripts/nightly-seeds.sh', part], text=True,
            env=dict(os.environ, PATH=folder + os.pathsep + os.environ['PATH']),
        )
        for command in commands.splitlines():
            package, *selectors = command.removeprefix('+stable test --locked -p ').split(' --')
            actual.extend(f'{package} --{selector}' for selector in selectors)

if sorted(actual) != sorted(expected):
    raise SystemExit(f'Expected {sorted(expected)}\nGot {sorted(actual)}')
print(f'Nightly seeds: {len(actual)} targets exactly once across {len(parts)} parts')
