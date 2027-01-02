#!/usr/bin/env python3
"""Server-only work counts for serial requests and the 32-request train."""
import argparse
from collections import Counter
import csv
import os
from pathlib import Path
import re
import signal
import socket
import subprocess

from http1_screen import SHAPES, TEXT_TYPE, announcement, fixture, read_reply

DEPTHS = (1, 32)
SAMPLES = (128, 256, 512)
TARGET = 1.10
ARMS = ('present', 'candidate', 'hyper')


def exchange(command, runtime, depth, count, shape):
    request, body = fixture(shape)
    length = f'content-length: {len(body)}\r\n'.encode()
    content_type = TEXT_TYPE if shape == 'text1' else None
    with subprocess.Popen([*command, runtime, '--once'], stdout=subprocess.PIPE,
                          text=True, start_new_session=True) as server:
        try:
            tag, _, port = announcement(server).split(',')
            if tag != 'listen':
                raise ValueError('server did not announce the listener')
            with socket.create_connection(('127.0.0.1', int(port)), timeout=15) as sock, sock.makefile('rb') as reader:
                sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                sock.sendall(request)
                read_reply(reader, body, length, content_type)
                for _ in range(count // depth):
                    sock.sendall(request * depth)
                    for _ in range(depth):
                        read_reply(reader, body, length, content_type)
            if server.wait(timeout=30):
                raise subprocess.CalledProcessError(server.returncode, server.args)
        finally:
            if server.poll() is None:
                os.killpg(server.pid, signal.SIGKILL)


def slopes(samples):
    a, b, c = samples
    return ((b - a) / 128, (c - b) / 256)


def stable(pair):
    early, late = pair
    return early > 0 and late > 0 and abs(early - late) <= .05 * late


def self_counts(text):
    counts = Counter()
    for cost, name in re.findall(r'^[ \t]*(\d[\d,]*)[ \t]+\S*?:(.+?)(?: \[[^\]]*\])?$', text, re.M):
        counts[name] += int(cost.replace(',', ''))
    if not counts:
        raise ValueError('no exclusive function counts in Callgrind annotation')
    return counts


def syscall_counts(text):
    counts = Counter()
    for line in text.splitlines():
        fields = line.split()
        if len(fields) in (5, 6) and fields[3].isdecimal() and fields[-1] != 'total':
            counts[fields[-1]] += int(fields[3])
    if not counts:
        raise ValueError('no syscall counts in strace summary')
    return counts


def write_deltas(out, samples):
    names = set().union(*(counts.keys() for arm in samples for counts in arm))
    rows = []
    for name in names:
        present, candidate, hyper = (slopes([counts[name] for counts in arm]) for arm in samples)
        delta = candidate[1] - hyper[1]
        rows.append((name, *present, *candidate, *hyper, candidate[1] - present[1], delta))
    with out.open('w') as stream:
        writer = csv.writer(stream, delimiter='\t')
        writer.writerow(('name', *(f'{arm}_{window}' for arm in ARMS for window in ('early', 'late')),
                         'candidate_minus_present_late', 'candidate_minus_hyper_late'))
        writer.writerows(sorted(rows, key=lambda row: (-abs(row[-1]), row[0])))


def profile(binary, runtime, depth, count, stem, shape):
    raw = stem.with_suffix('.callgrind')
    trace = stem.with_suffix('.syscalls')
    exchange(['valgrind', '-q', '--tool=callgrind', '--error-exitcode=97',
              f'--callgrind-out-file={raw}', binary], runtime, depth, count, shape)
    exchange(['strace', '-fqc', '-o', trace, binary], runtime, depth, count, shape)
    annotation = subprocess.check_output(['callgrind_annotate', '--threshold=100', '--show-percs=no',
                                          '--tree=none', '--auto=no', raw], text=True)
    stem.with_suffix('.functions').write_text(annotation)
    text = raw.read_text()
    summary = re.search(r'^summary: (\d+)$', text, re.M)
    if not summary or not re.search(r'^events: Ir$', text, re.M):
        raise ValueError(f'missing instruction summary in {raw}')
    return int(summary[1]), self_counts(annotation), syscall_counts(trace.read_text())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('present', type=Path)
    parser.add_argument('candidate', type=Path)
    parser.add_argument('out', type=Path)
    parser.add_argument('--smoke', action='store_true')
    parser.add_argument('--shape', choices=SHAPES, default='get1')
    args = parser.parse_args()
    if not args.smoke and os.getenv('GITHUB_ACTIONS') != 'true':
        parser.error('profiling runs only on GitHub Actions')
    args.out.mkdir(parents=True, exist_ok=True)
    if not args.smoke:
        print('| Depth | Present Ir/reply early → late | Candidate | Hyper | Candidate / Hyper (late) | 1.10× target |')
        print('| ---: | ---: | ---: | ---: | ---: | --- |')
    for depth in DEPTHS:
        work, functions, syscalls = [], [], []
        for arm, binary, runtime in zip(ARMS, (args.present, args.candidate, args.candidate),
                                        ('ritsu', 'ritsu', 'tokio'), strict=True):
            if args.smoke:
                exchange([binary.resolve()], runtime, depth, 2 * depth, args.shape)
                print(f'verified {arm}, depth {depth}: warmup and two batches')
            else:
                results = [profile(binary.resolve(), runtime, depth, n,
                                   args.out / f'{arm}-{depth}-{n}', args.shape) for n in SAMPLES]
                totals, self_samples, syscall_samples = zip(*results, strict=True)
                work.append(slopes(totals))
                functions.append(self_samples)
                syscalls.append(syscall_samples)
        if not args.smoke:
            write_deltas(args.out / f'depth-{depth}-functions.tsv', functions)
            write_deltas(args.out / f'depth-{depth}-syscalls.tsv', syscalls)
            _, candidate, hyper = work
            if hyper[1] <= 0:
                raise ValueError('nonpositive Hyper late slope')
            ratio = candidate[1] / hyper[1]
            verdict = ('met' if ratio <= TARGET else 'missed') if all(map(stable, work)) else 'no verdict: slope drift'
            cells = ' | '.join(f'{early:,.0f} → {late:,.0f}' for early, late in work)
            print(f'| {depth} | {cells} | {ratio:.3f}× | {verdict} |', flush=True)


if __name__ == '__main__':
    main()
