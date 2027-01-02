"""Ten free hosts. Price the original parts separately from the two repaired clocks."""
import argparse
from collections import Counter
import json
import os
from pathlib import Path
import re
import resource
import shutil
import subprocess as sp
import tempfile

import attempt2_http
from attempt2_base import BASE
import baseline as b
from replacement_judge import small_load_ok
from replacement_pilot import WINDOW, count_sample
from swap_checks import help_sample

OLD = '4dccfc0052b814512f9f6104903aec513c34734588ef938c156cea24e453a212'
SRC = Path('crates/ritsu-core-proto/src')
ECHO = ('base', 'mark', 'offer', 'wait', 'pair', 'api', 'old', 'trial', 'direct')
SLEEP = ('ritsu', 'tokio', 'base', 'pair', 'old', 'trial', 'direct')
CELLS = ('single-5000', 'single-5000-64', 'burst-5000', 'burst-5000-64')
WAIT = '            self.queue.wait(raw, events, false, first, limit);'


def once(text, anchor, value):
    if text.count(anchor) != 1:
        raise ValueError(f'expected one {anchor!r}')
    return text.replace(anchor, value)


def between(text, begin, end):
    start = text.index(begin)
    return text[start:text.index(end, start + len(begin))]


def sources(previous=None):
    names = ['driver.rs', 'runtime.rs', 'runtime/self_wait.rs', 'runtime/lookout.rs', 'runtime/alarm_look.rs',
             'task.rs', 'timers.rs', 'timers/queue.rs']
    current = {name: (SRC / name).read_text() for name in names}

    def prior(rev):
        files = current.copy()
        for name in names:
            if name == 'runtime/self_wait.rs' and rev == BASE:
                continue  # not included in the base module tree
            files[name] = sp.check_output(['git', 'show', f'{rev}:{SRC / name}'], text=True)
        files['runtime.rs'] = once(files['runtime.rs'], 'pub use inspect::Inventory;',
                                   'pub use crate::group::JoinKey;\npub use inspect::Inventory;')
        return files

    if previous:
        return {'base': prior(BASE), 'previous': {name: sp.check_output(
            ['git', 'show', f'{previous}:{SRC / name}'], text=True) for name in names}, 'trial': current}
    base, old = prior(BASE), prior(OLD)
    direct = between(old['driver.rs'], '            #[cfg(feature = "replacement-candidate")]\n            let direct',
                     '            #[cfg(feature = "counters")]')
    pair = dict(old, **{'driver.rs': once(old['driver.rs'], direct, WAIT + '\n')})
    variants = {'base': base, 'old': old, 'pair': pair, 'api': pair, 'trial': current}
    for name in ('wait', 'mark', 'offer'):
        arm = pair.copy()
        text = arm['runtime.rs']
        if name != 'offer':
            for indent, stop in [(8, 'drop(locked);'), (12, 'shared.offer(pile);')]:
                pad = ' ' * indent
                part = between(text, pad + '#[cfg(feature = "replacement-candidate")]\n' + pad + 'let pile = if', pad + stop)
                text = once(text, part, '')
        if name != 'wait':
            cut = between(text, '            #[cfg(feature = "replacement-candidate")]\n            if current.turn.owes_wait()',
                          '            #[cfg(feature = "metric-times")]')
            text = once(text, cut, '')
            text = once(text, '        #[cfg(feature = "replacement-candidate")]\n        self.current.turn.transfer(driver, in_queue);', '')
            method = between(old['driver.rs'], '    pub(crate) fn has_alarm_lookout', '    /// Wake at `due`.')
            anchor = '    /// Wake at `due`.'
            arm['driver.rs'] = once(base['driver.rs'], anchor, method + anchor)
        arm['runtime.rs'] = text
        variants[name] = arm
    variants['direct'] = dict(current, **{'driver.rs': once(current['driver.rs'], WAIT + '\n', direct)})
    variants['rescan'] = dict(current, **{'driver.rs': once(current['driver.rs'], ' && crate::runtime::deferred_here()', '')})
    timers = current['timers.rs']
    shortcut = between(timers, '        // A live key cannot precede', '        let mut waiting =')
    variants['relock'] = dict(current, **{'timers.rs': once(timers, shortcut, '')})
    return variants, direct


def build(scratch, variants=None, *, store=False, probe_only=False):
    original = variants is None
    if original:
        variants, direct = sources()
    cargo = ['cargo', f'+{b.RUST}']
    release = ['--locked', '--release']
    if not probe_only:
        sp.run([*cargo, 'build', *release, '--bin', 'server', '--bin', 'probe', '--bin', 'multicore_client'], cwd=b.HOME, check=True)
    if original:
        sp.run(['cc', '-O2', '-Wall', '-Wextra', '-Werror', '-c', 'perf/sleep_profile.c', '-o', scratch / 'profile.o'], check=True)
    target = b.built(b.CANDIDATE)
    try:
        for name, files in variants.items():
            print('Building', name, flush=True)
            for path, text in files.items():
                file = SRC / path
                if file.read_text() != text:
                    file.write_text(text)
            features = 'proto-candidate' + (',rustix/linux_5_11' if name in ('api', 'old', 'direct') else '')
            args = [*release, '--features', features, '--target-dir', target, '--bin', 'probe']
            if probe_only:
                sp.run([*cargo, 'build', *args], cwd=b.HOME, check=True)
                shutil.copy2(target / 'release/probe', scratch / f'{name}-probe')
                continue
            sp.run([*cargo, 'build', *args, '--bin', 'server'], cwd=b.HOME, check=True)
            for exe in ('probe', 'server'):
                shutil.copy2(target / 'release' / exe, scratch / f'{name}-{exe}')
            if store:
                sp.run([*cargo, 'build', *args, '--config', 'profile.release.debug=1'], cwd=b.HOME, check=True)
                shutil.copy2(target / 'release/probe', scratch / f'{name}-profile')
            elif not original and name != 'group':
                sp.run([*cargo, 'build', *release, '--features', 'proto-candidate,proto-counters',
                        '--target-dir', target, '--bin', 'server'], cwd=b.HOME, check=True)
                shutil.copy2(target / 'release/server', scratch / f'{name}-counters')
            if original and name in ('base', 'old', 'trial'):
                # The late C object needs the libc linker script again for the ARM64 stack guard.
                sp.run([*cargo, 'rustc', *args, '--config', 'profile.release.package.ritsu-core-proto.debug=1',
                        '--', '-Cdebuginfo=1', f'-Clink-arg={scratch}/profile.o', '-Clink-arg=-lc'], cwd=b.HOME, check=True)
                shutil.copy2(target / 'release/probe', scratch / f'{name}-profile')
    finally:
        for path, text in variants['trial'].items():
            (SRC / path).write_text(text)
    sp.run(['git', 'diff', '--exit-code', '--', SRC], check=True)
    if store or probe_only:
        return
    attempt2_http.build_pair(scratch, deadline_aware=BASE)
    if not original:
        return
    public = scratch / 'public'
    file = public / 'crates/ritsu/src/core/driver.rs'
    timeout = between(direct, '            let direct = self', '            #[cfg(not(') + direct[direct.index('            if let Some(due)'):]
    file.write_text(once(file.read_text(), WAIT + '\n', timeout))
    sp.run([*cargo, 'build', *release, '--bin', 'probe', '--features', 'rustix/linux_5_11'], cwd=public / 'perf/baseline', check=True)
    shutil.copy2(public / 'perf/baseline/target/release/probe', scratch / 'http-direct')


def count_window(lines, detail=None):
    active = ended = False
    calls = 0
    for line in lines:
        m = re.match(r'\s*\d+\s+(\w+)\(', line)  # entries only, not resumed halves
        if not m:
            continue
        if m[1] == 'write' and 'write(1, "WINDOW_BEGIN\\n"' in line:
            if active or ended:
                raise ValueError('duplicate start')
            active = True
        elif m[1] == 'write' and 'write(1, "WINDOW_END\\n"' in line:
            if not active:
                raise ValueError('unexpected end')
            active, ended = False, True
        elif active:
            calls += 1
            if detail is not None:
                detail[m[1]] += 1
    if not ended or not calls:
        raise ValueError('empty or incomplete window')
    return calls


def steady(cmd, cell, raw):
    command = [*cmd[:3], 'strace', '-f', '-qq', '-o', raw, *cmd[3:], cell, '0']
    begin, end, result = sp.check_output(command, text=True, timeout=90).splitlines()
    count, least = map(int, result.split())
    if (begin, end) != ('WINDOW_BEGIN', 'WINDOW_END') or least < 1:
        raise ValueError('not all sleepers made progress')
    detail = Counter()
    with raw.open() as stream:
        calls = count_window(stream, detail)
    return dict(calls=calls / count, total=calls, n=count, least=least, detail=detail)


def cpu(cmd, cell, n):
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    raw = sp.check_output([*cmd, cell, str(n)], text=True, timeout=120)
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return (sum(after[:2]) - sum(before[:2])) * 1e6, raw


def sleep(cmd, population):
    cell = f'sleep-{population}' if population > 1 else 'sleep'
    lo, hi = {1: (500, 3000), 100: (50, 500), 10000: (10, 60)}[population]
    short, _ = cpu(cmd, cell, lo)
    long, raw = cpu(cmd, cell, hi)
    if population == 1:
        _, raw = cpu(cmd, 'sleep-1', 1000)
    n, p99, latest = map(int, raw.split())
    if long <= short or n != (1000 if population == 1 else population * hi) or not 0 <= p99 <= latest:
        raise ValueError('invalid sleep sample')
    return dict(cpu=(long - short) / ((hi - lo) * population), p99=p99 / 1000, worst=latest / 1000,
                short=short, long=long, n=n)


def residual(cmd, cell, cpus):
    lo, hi = (b.traced('proto', cell, n, probe=cmd, cpus=cpus) for n in (500, 1000))
    diff = {key: (hi.get(key, 0) - lo.get(key, 0)) / 500 for key in hi.keys() | lo.keys()}
    if sum(diff.values()) <= 0:
        raise ValueError('nonpositive slope')
    return dict(calls=sum(diff.values()), detail=diff)


def profile(cmd, output):
    cost, text = cpu(cmd, 'sleep-10000', 200)
    summary, *bins = text.splitlines()
    if int(summary.split()[0]) != 2_000_000 or not bins:
        raise ValueError('missing profile')
    addresses, numbers = zip(*(line.split() for line in bins))
    resolved = sp.check_output(['addr2line', '-aifC', '-e', cmd[-2]], input='\n'.join(addresses) + '\n', text=True)
    frames = re.split(r'^0x[0-9a-f]+\n', resolved, flags=re.M)[1:]
    output.write_text(json.dumps(list(zip(map(int, numbers), frames, strict=True))))
    return dict(cpu=cost / 2_000_000, samples=sum(map(int, numbers)))


def report(host, out, scratch, cpus, *, echo_arms=ECHO, follow_up=None, store=False, held_arms=None):
    def cmd(arm, binary='probe'):
        if arm in ('ritsu', 'tokio'):
            return b.program(binary, arm)
        settings = ['env', 'PROTO_CANDIDATE_LAYOUT=shared']
        if arm in ('local', 'both'):
            settings.append('SLEEP_LOCAL=1')
            arm = 'trial' if arm == 'local' else 'group'
        return [*settings, scratch / f'{arm}-{binary}', 'proto']

    def order(arms, n):
        at = (host + n // 2) % len(arms)
        rotated = arms[at:] + arms[:at]
        return rotated[::-1] if n % 2 else rotated

    def run(cell, tool, arm, n, action):
        nonlocal failed
        for attempt in range(2 if tool in ('echo', 'trace', 'scheduler', 'depth') else 1):
            try:
                result = action()
                print(json.dumps(dict(cell=cell, tool=tool, arm=arm, round=n, attempt=attempt, **result)), file=log, flush=True)
                return
            except (sp.SubprocessError, b.defaults.Failure, ValueError) as error:
                print(cell, tool, arm, n, attempt, str(error), flush=True)
                with (out / 'invalid.jsonl').open('a') as invalid:
                    print(json.dumps(dict(cell=cell, tool=tool, arm=arm, round=n, attempt=attempt, error=str(error))), file=invalid)
        failed = True

    pin = ['taskset', '-c', ','.join(map(str, cpus[0]))]
    failed = False
    with (out / 'parts.jsonl').open('w') as log:
        for n in range(3 if not follow_up else 0):
            print('Sleep round', n, flush=True)
            for size in (1, 100, 10000):
                cell = f'sleep-{size}'
                arms = SLEEP + (('rescan', 'relock') if size > 1 else ())
                for arm in order(arms, n):
                    command = pin + cmd(arm)
                    run(cell, 'sleep', arm, n, lambda: sleep(command, size))
                    if size == 1:
                        run(cell, 'calls', arm, n, lambda: residual(cmd(arm), 'sleep', cpus[0]))
                    elif arm in ('base', 'trial', 'direct', 'ritsu', 'tokio'):
                        run(cell, 'steady', arm, n, lambda: steady(command, cell, scratch / 'window.log'))
            for arm in order(('base', 'old', 'trial'), n):
                run('sleep-10000', 'profile', arm, n, lambda: profile(pin + cmd(arm, 'profile'), out / f'{arm}-{n}.json'))
            for arm in order(('base', 'trial', 'direct'), n):
                exe = {'base': 'before', 'trial': 'after', 'direct': 'direct'}[arm]
                run('http', 'calls', arm, n, lambda: residual([scratch / f'http-{exe}', 'ritsu'], 'http', cpus[0]))
        b.PACED_WINDOW = WINDOW
        for case in (case for case in b.EVERY if echo_arms and not store and case[0] in CELLS):
            cell = case[0]
            print('Echo', cell, flush=True)
            for n in range(2):
                arms = echo_arms if cell.startswith('burst-') or not follow_up else ('base', 'trial')
                for arm in order((*arms, 'ritsu', 'tokio'), n):
                    server = cmd(arm, 'server')
                    def echo():
                        row = b.socket_sample(case, arm, cpus, server_command=server)
                        if not small_load_ok({**row, 'isolated': True}, cell.startswith('burst-')):
                            raise ValueError('invalid load')
                        return dict(cpu=row['cpu_us'], p99=row['p99_us'], rate=row['per_second'], replies=row['replies'])
                    b.WARM = 500
                    run(cell, 'echo', arm, n, echo)
                for arm in order(arms, n):
                    def trace():
                        num, counts = count_sample(case, arm, cpus, scratch, 'strace', out / f'{cell}-{arm}-{n}.log', command=cmd(arm, 'server'))
                        return dict(calls=counts['syscalls'] / num, n=num, detail=counts)
                    b.WARM = 0
                    run(cell, 'trace', arm, n, trace)
                    if follow_up and n == 0 and cell.startswith('burst-'):
                        def scheduler():
                            num, counts = count_sample(case, arm, cpus, scratch, 'scheduler', out / f'{cell}-{arm}-counts.log',
                                                       command=cmd(arm, 'counters'))
                            return dict(n=num, detail=counts)
                        b.WARM = 500
                        run(cell, 'scheduler', arm, n, scheduler)
        if follow_up:
            follow_up(out, scratch, cpus, pin, cmd, order, run)
        if store:
            return int(failed)
        quota = Path(os.environ['BASELINE_SERVER_CGROUP'])
        if (quota / 'cpu.max').read_text().strip() != '50000 100000':
            raise ValueError('unexpected quota')
        for mode, assigned, path in [('two', cpus[0], None), ('one', cpus[0][:1], None), ('half', cpus[0][:1], quota)]:
            for work in ('help', 'help-bare', 'held-timer', 'held-socket', 'held-forward'):
                for arm in order(held_arms or (('trial',) if follow_up else ('trial', 'direct')), 0):
                    cell = f'{work}-{mode}'
                    def held():
                        row = help_sample(cmd(arm), None, assigned, 2, b.HELP_BLOCKS, out / f'{cell}-{arm}.log', path, work)
                        if row['lost'] or (path and not row.get('throttled_us')):
                            raise ValueError('lost help or absent throttle')
                        return row
                    run(cell, 'held', arm, 0, held)
    return int(failed)


def main(pilot=None):
    assert count_window(['1 write(1, "WINDOW_BEGIN\\n", 13) = 13', '2 futex( <unfinished ...>',
                         '2 <... futex resumed>) = 0', '1 write(1, "WINDOW_END\\n", 11) = 11']) == 1
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--host', type=int, choices=range(1, 6), required=True)
    parser.add_argument('--out', type=Path, required=True)
    if pilot:
        parser.add_argument('--store', action='store_true')
    args = parser.parse_args()
    cpus = b.processors()
    server, client = map(b.physical_cpus, cpus)
    if not client or not server or not server.isdisjoint(client) or len(cpus[0]) != 2:
        raise SystemExit('need disjoint placement')
    args.out.mkdir(exist_ok=True)
    (args.out / 'placement.json').write_text(json.dumps(dict(cpus=cpus, slack=int(Path('/proc/self/timerslack_ns').read_text()),
                                                             kernel=os.uname().release)))
    with tempfile.TemporaryDirectory() as tmp:
        scratch = Path(tmp)
        if pilot:
            return pilot(args, scratch, cpus)
        build(scratch)
        return report(args.host, args.out, scratch, cpus)


if __name__ == '__main__':
    raise SystemExit(main())
