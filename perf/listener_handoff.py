"""Separate untraced thread CPU, poll CPU, and operation counts for block_on(serve)."""
import argparse
import json
import os
from pathlib import Path
import tempfile

import baseline as b
import protocells as p
from fresh_lifecycle import ARMS, build, prepare
from fresh_sites import count
from fresh_spawn_trial import settings, task_names, workers
from help_cost import cut
from stage2_attribution import order

PHASES = ('root', 'signal', 'accept', 'reap', 'seat', 'spawn', 'child', 'attend', 'empty')


def meter(tree, home):
    ritsu = tree / 'crates/ritsu/src'
    (ritsu / 'supervisor_meter.rs').write_bytes((tree / 'perf/supervisor_meter.rs').read_bytes())
    cut(ritsu / 'lib.rs', 'pub mod runtime;', 'pub mod runtime;\npub mod supervisor_meter;')
    for name in ('serve', 'moving_serve'):
        path = tree / f'crates/ritsu-http/src/{name}.rs'
        for index, call in [(2, 'listener.accept()'), (3, 'now(|| tasks.join_next())'),
                            (4, 'seats.acquire()'), (5, 'tasks.spawn_wait(connection)')]:
            cut(path, call, f'ritsu::supervisor_meter::timed({index}, {call})')
        cut(path, 'let connection = Box::pin(async move {',
            'let connection = Box::pin(ritsu::supervisor_meter::timed(6, async move {')
        cut(path, 'drop(seat);\n        });', 'drop(seat);\n        }));')
    driver = tree / 'crates/ritsu-core-proto/src/driver.rs'
    cut(driver, 'self.attend(Some(by));', 'ritsu::supervisor_meter::measure(7, || self.attend(Some(by)));')
    replay = home / 'src/bin/protocells/lifecycle.rs'
    cut(replay, 'listener.accept().await?', 'ritsu::supervisor_meter::timed(2, listener.accept()).await?')
    cut(replay, 'tokio::spawn(async move {', 'ritsu::supervisor_meter::measure(5, || tokio::spawn(ritsu::supervisor_meter::timed(6, async move {')
    cut(replay, 'finished(&counts, result);\n                });', 'finished(&counts, result);\n                })));')
    text = replay.read_text()
    assert text.count('rt.block_on(accept)') == 3
    replay.write_text(text.replace('rt.block_on(accept)', 'rt.block_on(ritsu::supervisor_meter::root(accept))'))
    cut(home / 'src/bin/protocells.rs', '"stats" => {}', '''"meter" => { line(ritsu::supervisor_meter::report()); continue; }
                "stats" => {}''')


def clock(proc):
    print('meter', file=proc.stdin, flush=True)
    return [tuple(map(int, v.split(':'))) for v in proc.stdout.readline().strip().split(',')]


def sample(binaries, arm, cpus, timed):
    result = {}
    before = {}

    def observe(stage, proc):
        if stage == 'done':
            p.settled(proc, (1016, 1016), 1016)
        names = task_names(proc.pid)
        ids = workers(proc.pid)
        assert len(ids) == cpus[2]
        times = p.snapshot(proc)[0]
        marks = clock(proc) if timed else None
        if stage == 'ready':
            before.update(times=times, marks=marks, names=names)
            return
        assert before['names'] == names
        result['threads'] = [dict(tid=i, name=name, role='caller' if i == proc.pid else 'worker' if i in ids else 'other',
                                  cpu_ns=times[str(i)] - before['times'][str(i)]) for i, name in names.items()]
        if timed:
            result['meter'] = {key: [n - a, ns - b] for key, (n, ns), (a, b)
                               in zip(PHASES, marks, before['marks'], strict=True)}
            assert result['meter']['spawn'][0] >= 1000 and result['meter']['child'][0] >= 1000

    row = p.sample(binaries, arm, 'h1', 'fresh', 'paced', cpus, False, 2, observe=observe)
    return dict(**result, **row)


def diagnose(tree, home, out, cpus, host):
    with (out / 'cpu.jsonl').open('w', buffering=1) as log:
        for timed in (False, True):
            if timed:
                meter(tree, home)
            binaries = build(tree, home, out)
            for n in range(3):
                for arm, label in order(ARMS, host + n):
                    for width in ((1, 2) if n % 2 else (2, 1)):
                        row = sample(binaries, arm, (*cpus[:2], width, cpus[3]), timed)
                        print(json.dumps(dict(arm=arm, label=label, round=n, workers=width, **row)), file=log)
    # No clock probes in the counted sysroot. Keep the ordinary client for all passes.
    p.archive(p.ROOT, 'HEAD', tree)
    home = prepare(tree)
    count(tree, home, out, cpus, host, binaries['tokio'], listener=True)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('--out', type=Path, required=True)
    cli.add_argument('--host', type=int, required=True)
    cli.add_argument('--trial', choices=['batch', 'pump'])
    args = cli.parse_args()
    server, client = b.processors()
    if not (b.LINUX and len(server) == 2 and len(client) == 2 and os.getenv('GITHUB_ACTIONS') == 'true'
            and not b.physical_cpus(server) & b.physical_cpus(client)):
        cli.error('need a hosted Linux job with disjoint server and client cores')
    cpus = (','.join(map(str, server)), str(client[0]), 2, str(client[1]))
    out = args.out.resolve()
    out.mkdir(exist_ok=True)
    (out / 'placement.json').write_text(json.dumps(cpus) + '\n')
    with tempfile.TemporaryDirectory() as tmp, settings(FRESH_LISTENER='serve'):
        tree = Path(tmp)
        p.archive(p.ROOT, 'HEAD', tree)
        home = prepare(tree)
        if args.trial:
            from supervisor_trial import screen
            screen(tree, home, out, cpus, args.host, args.trial)
        else:
            diagnose(tree, home, out, cpus, args.host)


if __name__ == '__main__':
    main()
