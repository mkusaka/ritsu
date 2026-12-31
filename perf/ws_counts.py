#!/usr/bin/env python3
"""Count only the post-upgrade server; the wire-checking peer is outside the tracer."""
import argparse
from collections import Counter
from contextlib import ExitStack
import csv
import os
from pathlib import Path
import re
import select
import socket
import subprocess
import sys
import tempfile

from ws_screen import exchange, frame, stop

CASES = {
    # size, opcode, requests per peer write (at most 256 KiB of payload)
    'binary-4-single': (4, 2, 1),
    'binary-4-train': (4, 2, 1024),
    'text-4-train': (4, 1, 1024),
    'binary-1024': (1024, 2, 256),
    'text-1024': (1024, 1, 256),
    'binary-65536': (65536, 2, 4),
    'text-65536': (65536, 1, 4),
}
SIZES = (128, 256, 512)


def workload(command, case, n):
    size, opcode, depth = CASES[case]

    def fixtures(index):
        # Distinct adjacent payloads detect a skipped, reordered or repeated echo.
        data = f'{index:04x}'.encode() * (size // 4)
        return (frame(data, opcode, True, bytes((index % 251 + 1, 4, 5, 6))),
                frame(data, opcode, True))

    with ExitStack() as stack:
        server = stack.enter_context(subprocess.Popen(command, stdout=subprocess.PIPE, text=True))
        stack.callback(stop, server)
        if not select.select([server.stdout], [], [], 30)[0]:
            raise TimeoutError('server did not announce a port')
        sock = stack.enter_context(socket.create_connection(
            ('127.0.0.1', int(server.stdout.readline())), timeout=30))
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        request, reply = fixtures(0)
        exchange(sock, request, reply, bytearray(len(reply)))
        for first in range(1, n + 1, depth):
            requests, replies = zip(*(fixtures(i) for i in range(first, min(n + 1, first + depth))))
            reply = b''.join(replies)
            exchange(sock, b''.join(requests), reply, bytearray(len(reply)))
        sock.close()
        if server.wait(timeout=30):
            raise subprocess.CalledProcessError(server.returncode, command)


def instructions(lines):
    names, counts = {}, Counter()
    current, total, called = None, None, False
    for line in lines:
        field, _, value = line.strip().partition('=')
        if field in ('fn', 'cfn'):
            name = value
            if match := re.fullmatch(r'\((\d+)\)(?: (.*))?', value):
                ident, symbol = match.groups()
                if symbol is not None:
                    names[ident] = symbol
                name = names[ident]
            if field == 'fn':
                current = name
        elif field == 'calls':
            called = True
        elif line.startswith('totals:'):
            total = int(line.split()[1])
        elif line and line[0] in '0123456789*+-':
            columns = line.split()
            if not called and len(columns) > 1:
                counts[current] += int(columns[1])
            called = False
    if total is None or total <= 0 or None in counts or counts.total() != total:
        raise ValueError('missing or incomplete exclusive Ir attribution')
    counts['TOTAL'] = total
    return counts


def syscalls(lines):
    result = Counter()
    for line in lines:
        fields = line.split()
        if len(fields) == 2 and fields[1].isdigit():
            name, count = fields
            result['TOTAL' if name == 'total' else name] = int(count)
    if result['TOTAL'] <= 0 or result.total() != 2 * result['TOTAL']:
        raise ValueError('missing or incomplete syscall counts')
    return result


def measure(candidate, present, stages):
    if os.environ.get('GITHUB_ACTIONS') != 'true':
        raise ValueError('counts run only on GitHub Actions')
    out = csv.writer(sys.stdout, dialect='excel-tab')
    out.writerow(('case', 'arm', 'kind', 'body', 'n128', 'n256', 'n512',
                  'early_per_message', 'late_per_message'))
    arms = {'present': (present, 'ritsu')}
    arms.update((f'stage-{i}', (binary, 'ritsu')) for i, binary in enumerate(stages, 1))
    arms.update(candidate=(candidate, 'ritsu'), tokio=(candidate, 'tokio'))
    with tempfile.TemporaryDirectory(prefix='ws-counts-') as scratch:
        raw = Path(scratch) / 'profile'
        for case in CASES:
            for arm, (binary, backend) in arms.items():
                command = [binary, backend, '--once']
                for kind, trace, parse in (
                    ('Ir', ['valgrind', '-q', '--tool=callgrind', '--error-exitcode=97',
                            f'--callgrind-out-file={raw}'], instructions),
                    ('syscall', ['strace', '-fqc', '-U', 'name,calls', '-o', raw], syscalls),
                ):
                    samples = []
                    for n in SIZES:
                        raw.unlink(missing_ok=True)
                        workload([*trace, *command], case, n)
                        with raw.open() as lines:
                            samples.append(parse(lines))
                    a, b, c = samples
                    for name in sorted(a.keys() | b.keys() | c.keys()):
                        out.writerow((case, arm, kind, name, a[name], b[name], c[name],
                                      (b[name] - a[name]) / (SIZES[1] - SIZES[0]),
                                      (c[name] - b[name]) / (SIZES[2] - SIZES[1])))
                    print(f'verified {case}/{arm}/{kind}: {SIZES}', file=sys.stderr, flush=True)
                    sys.stdout.flush()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('candidate', type=Path)
    parser.add_argument('present', type=Path, nargs='?')
    parser.add_argument('stages', type=Path, nargs='*')
    parser.add_argument('--smoke', action='store_true')
    args = parser.parse_args()
    if args.smoke:
        for arm in ('ritsu', 'tokio'):
            for case in CASES:
                workload([args.candidate.resolve(), arm, '--once'], case, 5)
                print(f'verified {case}/{arm}: five replies')
    else:
        if args.present is None:
            parser.error('need a present binary for matched counts')
        measure(args.candidate.resolve(), args.present.resolve(), [p.resolve() for p in args.stages])


if __name__ == '__main__':
    main()
