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
TARGET_CASE = 'binary-4-train'
RECEIVE = ('read', 'readv', 'recv', 'recvfrom', 'recvmsg', 'recvmmsg')


def slopes(a, b, c):
    return (b - a) / (SIZES[1] - SIZES[0]), (c - b) / (SIZES[2] - SIZES[1])


def stable(pair):
    early, late = pair
    return early > 0 and late > 0 and abs(early - late) <= .05 * late


def count_summary(totals, receives, arms):
    def cell(pair):
        early, late = pair
        return f'{early:,.1f} → {late:,.1f}' + ('' if stable(pair) else ' *')

    columns = ['Case', *arms, 'Candidate / Tokio (late)']
    yield '### Server-only instructions per message (early → late)'
    yield ''
    yield '| ' + ' | '.join(columns) + ' |'
    yield '| ' + ' | '.join(['---'] * len(columns)) + ' |'
    for case in CASES:
        candidate, tokio = [totals[case, arm] for arm in ('candidate', 'tokio')]
        ratio = f'{candidate[1] / tokio[1]:.3f}×' if stable(candidate) and stable(tokio) else 'No verdict'
        yield '| ' + ' | '.join([case, *(cell(totals[case, arm]) for arm in arms), ratio]) + ' |'
    yield ''
    yield 'An asterisk marks a nonpositive slope or more than 5% early/late drift.'
    candidate, tokio = [totals[TARGET_CASE, arm] for arm in ('candidate', 'tokio')]
    if not (stable(candidate) and stable(tokio)):
        outcome = 'no verdict (unstable instruction slope)'
    elif not all(read_amortized(receives[TARGET_CASE, arm], receives['binary-4-single', arm])
                 for arm in ('candidate', 'tokio')):
        outcome = 'no verdict (train did not demonstrate read amortization)'
    else:
        outcome = 'met' if 5 * candidate[1] <= 6 * tokio[1] else 'not met'
    yield f'**1.20× target ({TARGET_CASE}): {outcome}.**'
    yield ''
    yield 'Late receive syscalls/message (one outstanding → train; not kernel instructions):'
    for arm in arms:
        single, train = [receives[case, arm] for case in ('binary-4-single', TARGET_CASE)]
        yield (f'- {arm}: {slopes(*single)[1]:.3f} → {slopes(*train)[1]:.3f}'
               f' ({train[-1]} counted receives in the {SIZES[-1]}-message train sample)')


def read_amortized(train, single):
    if min(train) <= 0 or min(single) <= 0:
        return False
    # All three trains can fit in one receive each, yielding a valid zero slope.
    late = slopes(*train)[1]
    return train[-1] / SIZES[-1] <= .25 and 0 <= late <= .25 and late < slopes(*single)[1]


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
    totals, receives = {}, {}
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
                                      *slopes(a[name], b[name], c[name])))
                    if kind == 'Ir':
                        totals[case, arm] = slopes(a['TOTAL'], b['TOTAL'], c['TOTAL'])
                    else:
                        receives[case, arm] = tuple(sum(s[call] for call in RECEIVE) for s in samples)
                    print(f'verified {case}/{arm}/{kind}: {SIZES}', file=sys.stderr, flush=True)
                    sys.stdout.flush()
    with open(os.environ.get('GITHUB_STEP_SUMMARY', os.devnull), 'a') as report:
        for line in count_summary(totals, receives, arms):
            print(line, file=report)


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
