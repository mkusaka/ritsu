"""TLC reachability and fair cycles, Apalache BMC, and TLC-to-Rust fixtures."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
TOOLS = HERE.parents[1] / '.tools/models'
# Pick paths, never expected outcomes. TLC checks every edge against Next and
# exports the post-state columns consumed by the production replay tests.
PATHS = {
    'Core': ('a b job event phase interval quiet', [
        'ParkA ParkB Look Look Publish Queue WakeA Poll Shutdown Deadline',
        'StopA ParkB Publish Queue Patrol WakeB Steal ResumeA Shutdown Deadline',
        'StopA StopB Ready Look Look ResumeB Shutdown Deadline',
        'StopA StopB Publish Ready Shutdown Deadline',
    ]),
    'Handoff': ('head tail seat calls', [
        'Replace ObserverDrop Panic Recheck Release',
        'Join Replace ObserverDrop Panic Recheck ReturnB PollA Release',
        'Join Replace ObserverDrop Panic ReturnB Recheck Release',
        'Join Replace ObserverDrop Panic Recheck CancelA ReturnB',
        'Join CancelB Replace ObserverDrop Panic Recheck Release',
    ]),
    'Http2': ('stream phase conn credit buffered refund replies away', [
        'Open Reset LateData Grant',
        'Ping Settings Write Write',
        'Settings Ping Write Write',
        'Ping Ping Write Write FloodPing',
        'Settings Settings Write Write FloodSettings',
        'Refuse Finish',
    ]),
    'Pool': ('phase seen attempts eof sent', [
        'Checkout Stray', 'Checkout End', 'Checkout Interrupt Borrow Finish',
        'Checkout Interrupt Again', 'Checkout Borrow HalfClose Finish',
    ]),
    'Upgrade': ('phase flushed accepted peer frames', [
        'Reply Flush Switch Local Send Peer Complete',
        'Flush Reply Switch Peer Send Complete',
        'Reply Flush Switch Local Timeout',
    ]),
}


def run(cmd, marker, expected=0):
    result = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if result.returncode != expected or marker not in result.stdout:
        raise SystemExit(f'{cmd} returned {result.returncode}, expected {expected} and {marker}:\n{result.stdout}')
    return result.stdout


def tlc(name, config, *extra, marker='No error has been found', code=0):
    Path(name + '.cfg').write_text(config + '\nCHECK_DEADLOCK FALSE\n')
    log = run(['java', '-Xmx768m', '-XX:+UseParallelGC', '-cp', TOOLS / 'tla2tools.jar',
               'tlc2.TLC', '-workers', '1', '-cleanup', *extra, name], marker, code)
    print('TLC', name, marker, next(line for line in log.splitlines() if 'states generated,' in line), flush=True)


def export(name, update):
    columns, paths = PATHS[name]
    steps = {(i, j): action for i, path in enumerate(paths) for j, action in enumerate(path.split(), 1)}
    choices = ' \\/\n            '.join(
        f'(scenario = {i} /\\ pc = {j-1} /\\ {action})' for (i, j), action in steps.items())
    Path('Replay.tla').write_text(f'''------------------- MODULE Replay -------------------
EXTENDS {name}
VARIABLES scenario, pc
Begin == Init /\\ scenario \\in 0..{len(paths)-1} /\\ pc = 0
Walk == /\\ Next /\\ pc' = pc + 1 /\\ UNCHANGED scenario
        /\\ ({choices})
=====================================================
''')
    tlc('Replay', 'INIT Begin\nNEXT Walk\nINVARIANT Safe', '-dump', 'dot', 'graph.dot')
    rows = {}
    for line in Path('graph.dot').read_text().splitlines():
        if 'scenario = ' not in line:
            continue
        state = dict(re.findall(r'(\w+) = (\w+)', line.replace('\\"', '')))
        key = int(state['scenario']), int(state['pc'])
        if key[1]:
            assert key not in rows, f'ambiguous step {key}'
            rows[key] = ' '.join([steps[key], *(state[c] for c in columns.split())])
    assert rows.keys() == steps.keys(), f'unreachable steps: {steps.keys() - rows.keys()}'
    text = '\n\n'.join('\n'.join(rows[i, j] for j in range(1, len(path.split()) + 1))
                       for i, path in enumerate(paths)) + '\n'
    fixture = HERE / (name + '.trace')
    if update:
        fixture.write_text(text)
    elif fixture.read_text() != text:
        raise SystemExit(f'stale {fixture.name}: inspect --export diff')
    print(f'{fixture.name}: {len(paths)} paths, {len(rows)} post-states', flush=True)


def check(name, args):
    Path(name + '.tla').write_bytes((HERE / (name + '.tla')).read_bytes())
    tlc(name, 'SPECIFICATION Spec\nINVARIANT Safe\nPROPERTY Progress')
    tlc(name, 'INIT Defect\nNEXT Next\nINVARIANT Safe', marker='Invariant Safe is violated', code=12)
    tlc(name, 'SPECIFICATION Spec\nCONSTANT Init <- Defect\nPROPERTY Progress',
        marker='Temporal property Progress was violated', code=13)
    export(name, args.export)
    depth = 12 if args.wide else 5
    for initial in ('Init', 'Defect'):
        cmd = [TOOLS / 'apalache-0.63.0/bin/apalache-mc', 'check', f'--init={initial}',
               '--inv=Safe', f'--length={depth}', name + '.tla']
        marker = 'The outcome is: NoError' if initial == 'Init' else ' violated.'
        run(cmd, marker, 0 if initial == 'Init' else 12)
        print(f'Apalache {name} depth {depth}: {initial} ' + ('safe' if initial == 'Init' else 'rejected'), flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--export', action='store_true', help='rewrite checked-in replay fixtures')
    parser.add_argument('--wide', action='store_true', help='increase symbolic depth in CI')
    parser.add_argument('models', nargs='*')
    args = parser.parse_args()
    os.environ.setdefault('JVM_ARGS', '-Xmx1536m')
    for name in args.models or PATHS:
        if name not in PATHS:
            parser.error(f'unknown model: {name}')
        with tempfile.TemporaryDirectory(dir=TOOLS) as tmp:
            os.chdir(tmp)
            check(name, args)
            os.chdir(HERE)
