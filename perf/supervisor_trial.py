"""Apply a single listener trial only in a disposable archive, never in the source checkout."""
import argparse
import json
from pathlib import Path
import shutil
import subprocess

import baseline as b
from fresh_lifecycle import ARMS, build
from help_cost import cut
import protocells as p
from stage2_attribution import order
from swap_checks import help_sample

ISOLATION = 'd6501f71a801e7e343b358a9c60bff05851140915922027683eba005ab7281e1'
REAP = '''        while let Some(Some((key, _))) = now(|| tasks.join_next()).await {
            peers.remove(&key);
        }'''


def batch(path):
    cut(path, REAP, '''        if tasks.len() >= config.max_connections.min(32) {
''' + REAP + '''
        }''')
    # Even a zero grace period must not count an already completed partial batch as aborted.
    cut(path, '        report.aborted = tasks.len();', REAP + '\n        report.aborted = tasks.len();')


def screen(tree, home, out, cpus, host, trial):
    b.build_prototypes((b.CANDIDATE,))
    held = help_sample(b.program('probe', b.CANDIDATE), b.program('probe', b.CANDIDATE + '@0'),
                       tuple(map(int, cpus[0].split(','))), 2, 200, out / 'held.log')
    (out / 'held.json').write_text(json.dumps(held) + '\n')
    binaries = build(tree, home, out)
    ordinary = tree / 'ordinary'
    shutil.copy2(binaries['candidate'], ordinary)
    batch(tree / 'crates/ritsu-http/src/moving_serve.rs')
    binaries[trial] = build(tree, home, out, arms=('candidate',))['candidate']
    binaries['candidate'] = ordinary
    with (out / 'native.jsonl').open('w', buffering=1) as log:
        for reuse in (False, True):
            for n in range(5):
                starts = order((*ARMS, trial), host + n)
                if (host + n) % 2:
                    starts.reverse()
                for arm, label in starts:
                    row = p.sample(binaries, arm, 'h1', 'fresh', 'paced', cpus, False, 2, reuse=reuse)
                    print(json.dumps(dict(reuse=reuse, arm=arm, label=label, round=n, **row)), file=log)
    if held['lost'] or held['held_p99_us'] > 3000 or held['plant_held_us'] < 25000:
        raise RuntimeError(f'held probe or no-help control failed: {held}')


def controls(tree):
    tree.mkdir()
    p.archive(p.ROOT, ISOLATION, tree)
    batch(tree / 'crates/ritsu-http/src/serve.rs')
    # Keep the real socket registration, address table and production proof cuts.
    subprocess.run(['cargo', '+' + b.RUST, 'test', '--locked', '-p', 'ritsu-http', '--lib',
                    '--test', 'serve', '--test', 'server', '--test', 'close', '--test', 'upgrade',
                    '--test', 'duplex', '--test', 'monitor'], cwd=tree, check=True)
    subprocess.run(['bash', 'scripts/bootstrap.sh'], cwd=tree, check=True)
    for script in ('http-server-proof', 'http-links'):
        subprocess.run(['python3', f'scripts/{script}.py'], cwd=tree, check=True)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('tree', type=Path)
    controls(cli.parse_args().tree.resolve())
