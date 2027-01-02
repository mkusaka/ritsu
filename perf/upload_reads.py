"""Free-host pilot: protocol receive windows, not a qualification."""
import argparse
from collections import Counter
import itertools
import json
import os
from pathlib import Path
import re
import select
import shutil
import statistics
import signal
import subprocess
import tempfile
import time

import gatecensus as census
import protocells as p

MIB = 1 << 20
CELLS = {
    ('h1', '16k'): (16 << 10, 64, 256), ('ws', '16k'): (16 << 10, 64, 256),
    ('h1', 'upload'): (MIB, 64, 160), ('ws', 'upload'): (MIB, 64, 160),
    ('h1-stream', 'upload'): (MIB, 64, 160), ('ws-stream', 'upload'): (MIB, 64, 160),
    ('h1-tls', 'upload'): (MIB, 64, 160),
    ('h1', 'get'): (0, 64, 4096), ('ws', 'small'): (64, 64, 4096),
    ('h1', 'download'): (64, MIB, 160), ('ws', 'download'): (64, MIB, 160),
}
ARM_ORDER = ('present', 'repeat', 'candidate', 'tokio')
TCP_READ = re.compile(r'^(?:read|readv|recvfrom|recvmsg)\(\d+<TCP(?:v6)?:\[[^]]+\]>.*\)\s+= (-?\d+)\b')


def read_sizes(lines):
    sizes = Counter()
    for line in lines:
        if (match := TCP_READ.match(line)) is not None:
            sizes[max(0, int(match[1]))] += 1
    return sizes


def build(base, target, folder, instrument=False, candidate_root=p.ROOT):
    src = folder / 'main'
    src.mkdir(exist_ok=True)
    if not (src / 'Cargo.toml').exists():
        p.archive(p.ROOT, base, src)
        shutil.rmtree(src / 'perf/receive')
        shutil.copytree(p.ROOT / 'perf/receive', src / 'perf/receive', ignore=shutil.ignore_patterns('target'))
    paths = {}
    for arm, root in (('present', src), ('tokio', src), ('candidate', candidate_root)):
        manifest = root / 'perf/receive/Cargo.toml'
        dest = folder / (arm + ('-census' if instrument else ''))
        subprocess.run(['cargo', '+1.101.0', 'build', '--locked', '--release', '--manifest-path', manifest,
                        '--bin', 'protocells', '--target-dir', target,
                        *(['--features', 'census'] if instrument else [])],
                       env={**os.environ, 'PROTOCELLS_ARM': arm}, check=True)
        shutil.copy2(target / 'release/protocells', dest)
        if subprocess.check_output([dest, 'arm'], text=True).strip() != arm:
            raise ValueError(f'wrong build for {arm}')
        paths[arm] = dest
    paths['repeat'] = paths['present']
    return paths


class Trace:
    def __init__(self, stem):
        self.stem = stem
        self.proc = None

    def __call__(self, phase, server):
        if phase == 'done':
            self.close()
            return
        self.proc = subprocess.Popen(['strace', '-ff', '-qq', '-s', '0', '-yy',
                                      '-e', 'trace=read,readv,recvfrom,recvmsg',
                                      '-o', self.stem, '-p', str(server.pid)])
        tasks = list(Path(f'/proc/{server.pid}/task').glob('*/status'))
        for _ in range(250):
            if tasks and all(f'TracerPid:\t{self.proc.pid}\n' in t.read_text() for t in tasks):
                return
            if self.proc.poll() is not None:
                break
            time.sleep(.01)
        raise RuntimeError('strace did not attach to all server threads')

    def close(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGINT)
            if self.proc.wait(timeout=10) not in (0, -signal.SIGINT):
                raise RuntimeError('strace did not detach cleanly')

    def sizes(self):
        return read_sizes(line for path in self.stem.parent.glob(self.stem.name + '.[0-9]*')
                          for line in path.read_text().splitlines())


class Instructions:
    def __init__(self, path):
        self.path = path
        self.proc = None
        self.count = None
        self.armed = False

    def __call__(self, phase, server):
        if phase == 'done':
            self.close()
            return
        ctl, self.send = os.pipe()
        self.ack, reply = os.pipe()
        try:
            self.proc = subprocess.Popen(['perf', 'stat', '-x,', '-e', 'instructions:u', '-D', '-1',
                                          f'--control=fd:{ctl},{reply}', '-o', self.path, '-p', str(server.pid)],
                                         pass_fds=(ctl, reply))
        finally:
            os.close(ctl)
            os.close(reply)
        self.armed = self.command(b'enable\n')

    def command(self, command):
        try:
            os.write(self.send, command)
        except BrokenPipeError:
            return False
        return bool(select.select([self.ack], [], [], 5)[0] and os.read(self.ack, 16).startswith(b'ack'))

    def close(self):
        if self.proc is not None:
            enabled = self.command(b'disable\n')
            if self.proc.poll() is None:
                self.proc.send_signal(signal.SIGINT)
            self.proc.wait(timeout=10)
            os.close(self.ack)
            os.close(self.send)
            self.proc = None
            if self.armed and enabled:
                for line in self.path.read_text().splitlines():
                    fields = line.split(',')
                    if len(fields) >= 5 and fields[2] == 'instructions:u' and fields[0].isdecimal() and float(fields[4]) >= 99:
                        self.count = int(fields[0])


def validate_control(base):
    if not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', base) or p.revision(base)[1] != base:
        raise ValueError('pass a full, available control commit')


def run(base, host, out):
    validate_control(base)
    tip = p.git(p.ROOT, 'rev-parse', 'HEAD')
    subprocess.run(['git', 'merge-base', '--is-ancestor', base, tip], check=True)
    cpus = p.placement(False)
    out.mkdir(parents=True, exist_ok=True)
    target = p.ROOT / 'target/upload-pilot'
    target.mkdir(parents=True, exist_ok=True)
    p.CELLS.update(CELLS)
    (out / 'settings.json').write_text(json.dumps(dict(base=base, candidate=tip, host=host, cpus=cpus)) + '\n')
    with tempfile.TemporaryDirectory(dir=target) as tmp, (out / 'samples.jsonl').open('w') as file:
        folder = Path(tmp)
        plain = build(base, target, folder)

        def emit(kind, protocol, cell, arm, **row):
            print(json.dumps(dict(host=host, kind=kind, protocol=protocol, cell=cell, arm=arm, **row)),
                  file=file, flush=True)

        def checked(binaries, arm, protocol, cell, observe=None):
            signal.alarm(120)
            try:
                return p.sample(binaries, arm, protocol, (protocol, cell), 'closed', cpus, False, 1, observe)
            finally:
                signal.alarm(0)

        for protocol, cell in CELLS:
            for round_ in range(5):
                shift = (host + round_) % len(ARM_ORDER)
                for arm in ARM_ORDER[shift:] + ARM_ORDER[:shift]:
                    emit('native', protocol, cell, arm, round=round_, **checked(plain, arm, protocol, cell))

        for protocol in ('h1', 'ws', 'h1-tls', 'h1-stream', 'ws-stream'):
            for label in (*ARM_ORDER, *(['tokio-fixed'] if protocol == 'h1' else [])):
                arm = 'tokio' if label == 'tokio-fixed' else label
                tracer = Trace(out / f'{protocol}-{label}.strace')
                if label == 'tokio-fixed':
                    os.environ['UPLOAD_FIXED_HYPER'] = '1'
                try:
                    row = checked(plain, arm, protocol, 'upload', tracer)
                finally:
                    os.environ.pop('UPLOAD_FIXED_HYPER', None)
                    tracer.close()
                sizes = tracer.sizes()
                read_bytes = sum(size * n for size, n in sizes.items())
                if read_bytes < row['requests'] * MIB:
                    raise ValueError(f'incomplete TCP trace: {protocol} {label}: {read_bytes} bytes')
                calls = sizes.total()
                emit('trace', protocol, 'upload', label, requests=row['requests'], sizes=sizes,
                     reads_per_upload=calls / row['requests'], bytes_per_read=read_bytes / calls,
                     bytes_per_success=read_bytes / (calls - sizes[0]))

        for protocol, cell in (('h1', 'get'), ('ws', 'small')):
            for arm in ('present', 'repeat', 'candidate'):
                counter = Instructions(out / f'{protocol}-{arm}.perf')
                try:
                    row = checked(plain, arm, protocol, cell, counter)
                finally:
                    counter.close()
                n = counter.count
                emit('instructions', protocol, cell, arm, per_reply=None if n is None else n / row['requests'])

        instrumented = build(base, target, folder, instrument=True)
        for protocol, cell in (('h1', 'get'), ('ws', 'small'), ('h1', 'upload'), ('ws', 'upload')):
            for arm in ('present', 'repeat', 'candidate'):
                measurements = {}

                def observe(phase, server):
                    time.sleep(.25)
                    row = census.counts(server)
                    if row['errors'] or row['heap_bytes'] < 0 or row['accepted'] - row['closed'] != 16:
                        raise ValueError(f'invalid held census: {row}')
                    print('allocations', file=server.stdin, flush=True)
                    a, r = map(int, server.stdout.readline().split(','))
                    measurements[phase] = dict(alloc=a, realloc=r, **row)

                row = checked(instrumented, arm, protocol, cell, observe)
                a, z = (measurements[phase] for phase in ('ready', 'done'))
                emit('heap', protocol, cell, arm, requests=row['requests'],
                     allocations=(z['alloc'] - a['alloc']) / row['requests'],
                     reallocations=(z['realloc'] - a['realloc']) / row['requests'], held_before=a, held_after=z)

        for protocol, arm in itertools.product(('h1', 'ws'), ('present', 'repeat', 'candidate')):
            signal.alarm(120)
            try:
                census.sample(instrumented, arm, protocol, cpus[2], 32, 'memory', False, cpus,
                              lambda row: emit('idle', protocol, 'memory', arm, **row))
            finally:
                signal.alarm(0)


def ratios(windows, metric):
    paired = []
    for arms in windows.values():
        if not all(arms.get(arm, {}).get('valid') for arm in ARM_ORDER[:3]):
            continue
        a, b, c = (arms[arm][metric] for arm in ARM_ORDER[:3])
        paired.append((c / a, max(a, b) / min(a, b)))
    if len(paired) < 4:
        return None
    return tuple(map(statistics.median, zip(*paired, strict=True)))


def report(path):
    rows = [json.loads(line) for line in path.read_text().splitlines()]
    for protocol, cell in CELLS:
        windows = {}
        for row in rows:
            if (row['kind'], row['protocol'], row['cell']) == ('native', protocol, cell):
                windows.setdefault(row['round'], {})[row['arm']] = row
        if windows:
            print(protocol, cell, end=': ')
            for metric in ('cpu_ns_per_request', 'p99_ns'):
                values = [[r[arm][metric] for r in windows.values() if r.get(arm, {}).get('valid')]
                          for arm in ARM_ORDER]
                absolute = [statistics.median(samples) if samples else None for samples in values]
                print(f'{metric} {absolute}; ratio/spread {ratios(windows, metric)}', end='; ')
            print()
    for row in rows:
        if row['kind'] == 'trace':
            print(f"{row['protocol']} {row['arm']}: {row['reads_per_upload']:.2f} calls/upload, "
                  f"{row['bytes_per_read']:.0f} bytes/attempt, {row['bytes_per_success']:.0f} bytes/success")
        elif row['kind'] in ('instructions', 'heap', 'idle'):
            print(json.dumps(row))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('base', nargs='?')
    parser.add_argument('host', type=int, nargs='?')
    parser.add_argument('out', type=Path, nargs='?')
    parser.add_argument('--report', type=Path)
    args = parser.parse_args()
    if args.report:
        report(args.report)
    elif os.getenv('GITHUB_ACTIONS') != 'true' or not (args.base and args.host and args.out):
        parser.error('timing requires a control, host and output on GitHub Actions')
    else:
        run(args.base, args.host, args.out.resolve())
        report(args.out / 'samples.jsonl')


if __name__ == '__main__':
    main()
