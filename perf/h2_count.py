"""Process-isolated Callgrind slopes for the HTTP/2 request-cost lane."""
import argparse
from collections import Counter
from contextlib import ExitStack
import csv
import platform
import re
import signal
import subprocess
import sys
import tempfile
from pathlib import Path

from http1_screen import announcement, stop

CASES = {'get1-serial': 1, 'get30-serial': 1, 'reply1k-serial': 1, 'post16k-serial': 1,
         'get1-train': 32, 'burst100-window': 100}


def exclusive(lines):
    """Uncompressed Callgrind records: the single cost after calls= is an arc."""
    result = Counter()
    arc = False
    name = None
    total = None
    for line in lines:
        if line.startswith('events:') and line.split()[1:] != ['Ir']:
            raise ValueError('expected exactly Ir')
        if line.startswith('totals:'):
            total = int(line.split()[1])
        elif line.startswith('fn='):
            name = re.sub(r'::h[0-9a-f]{16}(?=\b)', '', line[3:].strip())
        elif line.startswith('calls='):
            arc = True
        elif name and re.match(r'^[*+\-\d]', line):
            if not arc:
                result[name] += int(line.split()[-1])
            arc = False
    if not total or sum(result.values()) != total:
        raise ValueError(f'function costs do not reconcile: {sum(result.values())} != {total}')
    return result


def sample(binary, arm, case, rounds, path, side='server'):
    with ExitStack() as stack:
        def start(*cmd):
            child = stack.enter_context(subprocess.Popen(cmd, stdin=subprocess.PIPE,
                                                          stdout=subprocess.PIPE, text=True))
            stack.callback(stop, child)
            return child
        counter = ('valgrind', '-q', '--tool=callgrind', '--compress-strings=no',
                   '--compress-pos=no', f'--callgrind-out-file={path}')
        server = start(*(counter if side == 'server' else ()), binary, 'cost-server', arm)
        tag, pid, port = announcement(server).split(',')
        if tag != 'listen' or int(pid) != server.pid:
            raise ValueError('wrong counted process')
        peer = start(*(counter if side == 'client' else ()), binary, 'cost-peer', port, case, 'count')
        if announcement(peer) != 'ready':
            raise ValueError('no warmup')
        print(rounds, file=peer.stdin, flush=True)
        if announcement(peer) != f'done,{rounds * CASES[case]}':
            raise ValueError('replies not verified')
        measured = server if side == 'server' else peer
        measured.terminate()  # Valgrind finalizes the trace on SIGTERM.
        if measured.wait(timeout=15) != -signal.SIGTERM:
            raise ValueError('unexpected counted process exit')
        with path.open() as stream:
            return exclusive(stream)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('binary', type=Path)
    cli.add_argument('--arm', choices=['native', 'ritsu'], required=True)
    cli.add_argument('--case', choices=CASES, action='append')
    cli.add_argument('--side', choices=['server', 'client'], default='server')
    args = cli.parse_args()
    if (platform.system(), platform.machine()) != ('Linux', 'aarch64'):
        cli.error('collect these counts on Linux ARM64')
    writer = csv.writer(sys.stdout)
    writer.writerow(('arm', 'case', 'function', 'early_ir', 'late_ir'))
    with tempfile.TemporaryDirectory() as tmp:
        for case in args.case or CASES:
            depth = CASES[case]
            n = 4 if depth == 100 else 128 // depth
            one, two, four = [sample(args.binary.resolve(), args.arm, case, n * k,
                                     Path(tmp) / 'callgrind.out', args.side) for k in (1, 2, 4)]
            def write(name, a, b, c):
                writer.writerow((args.arm, case, name, (b - a) / (n * depth),
                                 (c - b) / (2 * n * depth)))
            write('TOTAL', *[sum(row.values()) for row in (one, two, four)])
            for name in sorted(one.keys() | two.keys() | four.keys()):
                write(name, one[name], two[name], four[name])
            sys.stdout.flush()


if __name__ == '__main__':
    main()
