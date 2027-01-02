"""TLC fair cycles and action coverage, Apalache induction/BMC, Rust fixtures."""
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
    'Core': ('a token parked bells pending inserted tells wakes served event phase interval quiet', [
        'Arm Check ParkA ParkB ParkB Look Look Publish Queue Tell SetToken WakeA LeaveA Poll Shutdown Deadline',
        'StopA ParkB Publish Queue Tell Patrol WakeB Steal ResumeA Shutdown Deadline',
        'StopA StopB StopB Ready Look Look ResumeB Shutdown Deadline',
        'StopA StopB StopB Publish Ready Shutdown Deadline',
        'Arm Check ParkA Publish Publish Publish Queue Queue Tell Spurious SetToken LeaveA Queue Tell Tell Poll Poll Poll',
        'Arm Publish Queue Tell Found LeaveA Steal SetToken Ready WorkerIO',
        'Arm Check ParkA Publish Queue Steal Tell SetToken WakeA LeaveA',
        'Arm Check Publish Queue Tell SetToken Refused LeaveA Poll',
        'Arm Check Publish Queue ParkA Spurious Tell LeaveA SetToken Poll Arm Check Refused LeaveA',
    ]),
    'Descriptor': ('place saved waiting edge calls', [
        'Capture Close Move Subscribe LateA ReadyB DeliverB Return',
        'Close Move ReadyB Subscribe DeliverB Return',
        'Capture Close Move Subscribe ReadyB Return LateA',
    ]),
    'Worker': ('worker generation ending token returned', [
        'Spawn Shutdown Enter Exit ThreadReturn Reap',
        'Spawn Enter Shutdown Exit ThreadReturn Reap',
        'Spawn Enter Park Shutdown Wake Exit ThreadReturn Reap Replace Enter Park Shutdown Wake Exit ThreadReturn Reap',
    ]),
    'Handoff': ('head tail seat calls third inner', [
        'Replace ObserverDrop Panic Recheck Release',
        'Join Replace ObserverDrop Panic Recheck ReturnB PollA Release',
        'Join Replace ObserverDrop Panic ReturnB Recheck Release',
        'Join Replace ObserverDrop Panic Recheck CancelA ReturnB',
        'Join CancelB Replace ObserverDrop Panic Recheck Release',
        'Join Nest Replace ObserverDrop Panic Recheck ReturnB ReturnC PollA Release',
        'Join Nest CancelC Replace ObserverDrop Panic Recheck ReturnB PollA Release',
        'Replace ObserverDrop Delivered Release',
        'Join Nest Replace ObserverDrop Panic Recheck PanicB PanicC PollA Release',
    ]),
    'Http2': ('stream phase conn credit buffered refund replies away', [
        'Open Reset LateData Grant', 'Open Data Reset Turn LateData Grant',
        'Ping Settings Write Write', 'Settings Ping Write Write',
        'Ping Write FloodPing', 'Pong FloodPing', 'Settings Write FloodSettings',
        'Open Reset FloodReset', 'Open Empty FloodEmpty',
        'Block Ping Settings Expire', 'Block Ping Settings FloodQueue',
        'Ack Refill Settings Write',
        'Ack Open Second Turn Overflow Write FloodRefused',
        'Refuse Write Finish', 'Shutdown Finish',
    ]),
    'Pool': ('phase result uploaded', [
        'Checkout Inject Stray', 'Checkout End', 'Checkout Interrupt Borrow Finish',
        'Checkout Borrow HalfClose Finish', 'Checkout Interrupt Interrupt Exhaust',
        'Inject Checkout Stray', 'Checkout Borrow Finish Reuse Checkout Borrow Finish',
        'Checkout Borrow Inject Finish Displace Checkout Stray',
    ]),
    'Upgrade': ('phase flushed accepted peer frames early consumed connections', [
        'Reply Flush Switch Local Send Peer Complete Drop',
        'Flush Reply Switch Peer Send Complete Drop',
        'Reply Flush Switch Local Timeout Drop',
        'Coalesced Flush Switch ReadEarly ReadEarly Peer Send Complete Drop',
        'Coalesced Flush Switch Local ReadEarly ReadEarly Send Peer Complete Drop',
    ]),
    # The first path is the longest hold. The second starts with a full table.
    'Recovery': ('phase seats charge hold last', [
        'Admit Tick Ready Tick Tick First Upload Answer Tick Tick Piece Tick Piece Tick Respond Tick Tick Take Tick Take Tick Flushed Tick Drained '
        'Tick Tick First Tick Blank Tick Tick First Tick Upload Tick Tick Piece Tick Piece Tick Respond '
        'Tick Tick Take Tick Take Tick Flushed Tick Tick Closed Tick Expire',
        'Leave Admit Tick Interrupt Expire',
        'Admit Ready Tick Tick Interrupt Expire Tick Tick Interrupt Expire',
        'Admit Ready First Trickle Tick Expire Take Flushed Closed Trickle HalfClose',
        'Admit Ready First Blank First Malformed Take Flushed Closed Tick Expire',
        'Admit Ready First Upload Tick Tick Expire Respond Take Take Flushed Closed Disconnect',
        'Admit Ready First Upload Tick Piece HalfClose',
        'Admit Ready First Parsed Respond Tick Tick Interrupt Expire',
        'Admit Ready First Parsed Respond Tick Tick Take Tick Interrupt Expire',
        'Admit Ready First Parsed Respond Tick Take Disconnect',
        'Admit Ready First Parsed Respond Take Take Tick Tick Interrupt Expire',
        'Admit Ready First Parsed Respond Take Take Flushed Tick Interrupt Expire Closed Tick Expire',
        'Admit Ready First Parsed Respond Take Take Flushed Drained HalfClose Closed HalfClose',
    ]),
}

# One wrong line each, besides the historical Defect. TLC must find a bad state.
MUTANTS = {
    'Core': [
        ('park over a set token', '~token /\\ a\' = "Park"\n         /\\ UNCHANGED <<bit,token,',
         'a\' = "Park" /\\ token\' = FALSE\n         /\\ UNCHANGED <<bit,'),
        ('no look after the bit', 'a = "Arm" /\\ ~Work', 'a = "Arm"'),
        ('claim without a token', "wakes' = IF bit THEN wakes + 1 ELSE wakes", "wakes' = wakes"),
    ],
    'Handoff': [
        ('forget the third waiter', 'ELSE IF c = "Waiting" THEN "C" ELSE', 'ELSE'),
        ('keep the inner place', 'third\' = "Cancelled" /\\ inner\' = inner - 1', 'third\' = "Cancelled" /\\ inner\' = inner'),
    ],
    'Http2': [
        ('read with a full queue', 'Up /\\ replies < Limit /\\ work', 'Up /\\ work'),
        ('lose unread bytes on reset', "refund' = refund + buffered", "refund' = refund"),
        ('no frame limit in a turn', 'work < Batch /\\ ', ''),
    ],
    'Pool': [
        ('take an interruption for silence', 'Lend(i) == Looks(i) /\\ stray[i] = 0',
         'Lend(i) == Looks(i) /\\ (stray[i] = 0 \\/ attempts[i] > 0)'),
    ],
    'Upgrade': [
        ('return the seat at the 101', '/\\ (flushed \\/ broken) /\\ phase\' = "WS"\n          /\\ UNCHANGED <<http,ws,bytes,seat>>',
         '/\\ (flushed \\/ broken) /\\ phase\' = "WS"\n          /\\ connections\' = 0 /\\ UNCHANGED <<http,ws,bytes,broken>>'),
        ('drop bytes read with the 101', '~peer /\\ consumed = early', '~peer'),
    ],
    'Recovery': [
        ('restart the write limit at each byte', "credit' = Least(credit + 1, Grace + Parts + 1)", "credit' = Grace"),
        ('no limit in a phase', '[] phase = "Drain" -> spent >= Drain', '[] phase = "Drain" -> FALSE'),
        ('return the seat twice', '/\\ To("Linger") /\\ UNCHANGED seats', '/\\ To("Linger") /\\ seats\' = seats - 1'),
        ('keep the charge of a lost peer', "/\\ charge' = 0\n", "/\\ UNCHANGED charge\n"),
    ],
}

# Claims that a correct model must refute.
FALSE_CLAIMS = {
    'Pool': ['NoUnsolicited'],
    'Recovery': ['Slack', 'NoRate', 'NoEnd', 'NoBody', 'NoAge', 'NoUpgradeLimit', 'NoAgeHttp2'],
}


# Wrong lines of the lookout with one event queue per worker. They strand work or an
# event without a bad state, so TLC must find a fair cycle.
OWN_MUTANTS = [
    ('help only when every worker is stopped', 'IF Own THEN a = "Stop" ELSE ~bit', 'IF Own THEN Stalled ELSE ~bit'),
    ('look at events only when every worker is stopped', 'event\' = IF (IF Own THEN a = "Stop" ELSE Stalled)', 'event\' = IF Stalled'),
]

WORKERS = os.environ.get('TLC_WORKERS', '1')


def run(cmd, marker, expected=0):
    result = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if result.returncode != expected or marker not in result.stdout:
        raise SystemExit(f'{cmd} returned {result.returncode}, expected {expected} and {marker}:\n{result.stdout}')
    return result.stdout


def tlc(name, config, *extra, marker='No error has been found', code=0):
    # The liveness check of 168,780 Core states peaked at 3.2 GB of heap with 6 GB allowed, 2.0 GB
    # of it live after a collection. It ran out of memory with 768 MB. Free runners have 16 GB.
    heap = '4g' if name == 'Core' else '768m'
    Path(name + '.cfg').write_text(config + '\nCHECK_DEADLOCK FALSE\n')
    log = run(['java', '-Xmx' + heap, '-XX:+UseParallelGC', '-cp', TOOLS / 'tla2tools.jar',
               'tlc2.TLC', '-workers', WORKERS, '-cleanup', *extra, name], marker, code)
    print('TLC', name, marker, next(line for line in log.splitlines() if 'states generated,' in line), flush=True)
    return log


def named(source):
    body = re.search(r'^Next == (.*(?:\n +.*)*)', source, re.M)[1]
    return {op.strip() for op in body.split(r'\/')}


def coverage(name, source, log):
    # Require flat, named alternatives. TLC reports distinct:generated; a second
    # action can reach a known state without ever discovering a new one.
    actions = named(source)
    counts = {op: int(n.replace(',', '')) for op, n in re.findall(
        r'^<(\w+) line .*?>: [\d,]+:([\d,]+)$', log, re.M) if op != 'Init'}
    if counts.keys() != actions or not all(counts.values()):
        raise SystemExit(f'{name} coverage mismatch: expected {actions}, got {counts}')
    print(name, 'generated:', ' '.join(f'{k}={v}' for k, v in counts.items()), flush=True)
    replay = set(' '.join(PATHS[name][1]).split())
    print(name, 'without replay:', sorted(actions - replay), flush=True)


def export(name, update):
    columns, paths = PATHS[name]
    steps = {(i, j): action for i, path in enumerate(paths) for j, action in enumerate(path.split(), 1)}
    choices = ' \\/\n            '.join(
        f'(scenario = {i} /\\ pc = {j-1} /\\ {action})' for (i, j), action in steps.items())
    # Fix socket and request identities only in the single-client replay.
    projection = r"""VARIABLES phase, result, uploaded
One == req[1] # 2 /\ req[2] = 0 /\ stray[2] = 0
View == phase = state[1] /\ result = answer[1] /\ uploaded = sent[1]
Follow == phase' = state'[1] /\ result' = answer'[1] /\ uploaded' = sent'[1] /\ One'""" if name == 'Pool' else r"""View == missing = "none" /\ others = IF scenario = 1 THEN Cap ELSE Cap - 1
Follow == TRUE""" if name == 'Recovery' else 'View == TRUE\nFollow == TRUE'
    Path('Replay.tla').write_text(f'''------------------- MODULE Replay -------------------
EXTENDS {name}
VARIABLES scenario, pc
{projection}
Begin == Init /\\ scenario \\in 0..{len(paths)-1} /\\ View /\\ pc = 0
Walk == /\\ Next /\\ Follow /\\ pc' = pc + 1 /\\ UNCHANGED scenario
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


def cases(source):
    """List what the peer and the clock can do in each phase, as TLC reaches it."""
    ready = 'Ready First Blank Parsed Upload Malformed Piece Take Flushed Drained Closed Trickle'.split()
    events = {'ready': ' \\/ '.join(ready), 'half close': 'HalfClose', 'disconnect': 'Disconnect',
              'interrupt': 'Interrupt', 'deadline': 'Expire'}
    walk = ' \\/ '.join(f'(({action}) /\\ Mark("{event}"))' for event, action in events.items())
    marked = set(re.findall(r'\w+', ' '.join(events.values())))
    quiet = ' \\/ '.join(sorted(named(source) - marked))
    Path('Cases.tla').write_text(f'''------------------- MODULE Cases -------------------
EXTENDS Recovery, TLC
ASSUME TLCSet(1, {{}})
Mark(event) == LET k == <<phase, event, Due, again, seats = Cap>> IN
    k \\in TLCGet(1) \\/ (TLCSet(1, TLCGet(1) \\cup {{k}}) /\\ PrintT(<<"CASE", k>>))
Walk == {quiet} \\/ {walk}
=====================================================
''')
    # The registers belong to a worker.
    log = tlc('Cases', 'INIT Init\nNEXT Walk\nINVARIANT Safe', '-workers', '1')
    seen = set(re.findall(r'<<"CASE", <<"(\w+)", "([\w ]+)", (\w+), (\w+), (\w+)>>>>', log))
    phases = set(re.findall(r'phase = "(\w+)" ->', source)) | {'Write', 'Flush'}
    flags = 'FALSE', 'TRUE'
    waits = phases - {'Queue', 'Handler', 'Upgraded', 'Gone'}
    wanted = {(p, e, due, again, full) for p in waits for due in flags for again in flags for full in flags
              for e in events if (e != 'deadline' or due == 'TRUE') and (e != 'interrupt' or again == 'FALSE')
              and (e != 'half close' or p not in ('Write', 'Flush', 'Close'))}
    wanted |= {('Upgraded', 'disconnect', 'FALSE', 'FALSE', full) for full in flags}
    if seen != wanted:
        raise SystemExit(f'cases missing {sorted(wanted - seen)}, unexpected {sorted(seen - wanted)}')
    print(f'Recovery cases: {len(seen)} of phase, event, limit passed, interrupted before, full table', flush=True)


def check(name, args):
    source = (HERE / (name + '.tla')).read_text()
    if args.cut:
        pubs, workers, mode = args.cut.split('-')
        source = source.replace('Publishers == 3', f'Publishers == {pubs}').replace(
            'Workers == 3', f'Workers == {workers}').replace('Own == FALSE', f'Own == {mode.upper()}')
        print('Core publishers/workers/own:', args.cut, flush=True)
    Path(name + '.tla').write_text(source)
    log = tlc(name, 'SPECIFICATION Spec\nINVARIANT Safe\nPROPERTY Progress', '-coverage', '999')
    coverage(name, source, log)
    tlc(name, 'INIT Defect\nNEXT Next\nINVARIANT Safe', marker='Invariant Safe is violated', code=12)
    tlc(name, 'SPECIFICATION Spec\nCONSTANT Init <- Defect\nPROPERTY Progress',
        marker='Temporal properties were violated', code=13)
    own = OWN_MUTANTS if args.cut and args.cut.endswith('true') else []
    for what, old, new in MUTANTS.get(name, []) + own:
        if source.count(old) != 1:
            raise SystemExit(f'{name} mutant does not apply: {what}')
        Path(name + '.tla').write_text(source.replace(old, new))
        if (what, old, new) in own:
            tlc(name, 'SPECIFICATION Spec\nPROPERTY Progress',
                marker='Temporal properties were violated', code=13)
        else:
            tlc(name, 'INIT Init\nNEXT Next\nINVARIANT Safe', marker='Invariant Safe is violated', code=12)
        print(name, 'rejected:', what, flush=True)
    if args.cut:
        return
    Path(name + '.tla').write_text(source)
    for claim in FALSE_CLAIMS.get(name, []):
        tlc(name, f'INIT Init\nNEXT Next\nINVARIANT {claim}',
            marker=f'Invariant {claim} is violated', code=12)
    if name == 'Recovery':
        cases(source)
    export(name, args.export)
    if name == 'Recovery':
        return  # Its bad states lie past the symbolic depth, and the search above is complete.
    depth = 12 if args.wide else 5
    positive = [('Init', 'Inductive', 0), ('Arbitrary', 'Inductive', 1)] if name in ('Upgrade', 'Pool') else [('Init', 'Safe', depth)]
    for initial, inv, length in positive + [('Defect', 'Safe', depth)]:
        # As with TLC, the end of a system is no error. Apalache would return 12 as for a violation.
        cmd = [TOOLS / 'apalache-0.63.0/bin/apalache-mc', 'check', '--no-deadlock', f'--init={initial}',
               f'--inv={inv}', f'--length={length}', name + '.tla']
        defect = initial == 'Defect'
        run(cmd, ' violated.' if defect else 'Checker reports no error up to', 12 if defect else 0)
        print(f'Apalache {name} {initial} -> {inv} length {length}: ' + ('rejected' if defect else 'safe'), flush=True)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--export', action='store_true', help='rewrite checked-in replay fixtures')
    parser.add_argument('--wide', action='store_true', help='increase symbolic depth in CI')
    parser.add_argument('--cut', choices=[f'{p}-{w}-{m}' for p in (2, 3) for w in (2, 3) for m in ('true', 'false')],
                        help='TLC only: publishers-workers-own queues')
    parser.add_argument('models', nargs='*')
    args = parser.parse_args()
    if args.cut and (args.models != ['Core'] or args.export or args.wide):
        parser.error('--cut requires Core alone')
    if not args.cut:
        java = subprocess.run(['java', '--version'], stdout=subprocess.PIPE, text=True).stdout
        if int(re.match(r'\S+ (\d+)', java)[1]) < 21:
            raise SystemExit(f'Apalache 0.63.0 needs Java 21 or later, found {java}')
    os.environ.setdefault('JVM_ARGS', '-Xmx1536m')
    for name in args.models or PATHS:
        if name not in PATHS:
            parser.error(f'unknown model: {name}')
        with tempfile.TemporaryDirectory(dir=TOOLS) as tmp:
            os.chdir(tmp)
            check(name, args)
            os.chdir(HERE)
