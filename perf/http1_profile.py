#!/usr/bin/env python3
"""Server-only work counts for the serial GET and the 32-request train."""
import argparse
import os
from pathlib import Path
import re
import signal
import socket
import subprocess

from http1_screen import announcement, fixture, read_reply

DEPTHS = (1, 32)
SAMPLES = (128, 256, 512)
TARGET = 1.10


def exchange(command, runtime, depth, count):
    request, body = fixture('get1')
    with subprocess.Popen([*command, runtime, '--once'], stdout=subprocess.PIPE,
                          text=True, start_new_session=True) as server:
        try:
            tag, _, port = announcement(server).split(',')
            if tag != 'listen':
                raise ValueError('server did not announce the listener')
            with socket.create_connection(('127.0.0.1', int(port)), timeout=15) as sock, sock.makefile('rb') as reader:
                sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                sock.sendall(request)
                read_reply(reader, body, b'content-length: 0\r\n')
                for _ in range(count // depth):
                    sock.sendall(request * depth)
                    for _ in range(depth):
                        read_reply(reader, body, b'content-length: 0\r\n')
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


def profile(binary, runtime, depth, count, stem):
    raw = stem.with_suffix('.callgrind')
    trace = stem.with_suffix('.syscalls')
    exchange(['valgrind', '-q', '--tool=callgrind', '--error-exitcode=97',
              f'--callgrind-out-file={raw}', binary], runtime, depth, count)
    exchange(['strace', '-fqc', '-o', trace, binary], runtime, depth, count)
    with stem.with_suffix('.functions').open('w') as out:
        subprocess.run(['callgrind_annotate', '--threshold=100', '--show-percs=no',
                        '--tree=both', raw], check=True, stdout=out)
    text = raw.read_text()
    if not re.search(r'^events: Ir$', text, re.M):
        raise ValueError(f'unexpected events in {raw}')
    return int(re.search(r'^summary: (\d+)$', text, re.M)[1])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('present', type=Path)
    parser.add_argument('candidate', type=Path)
    parser.add_argument('out', type=Path)
    parser.add_argument('--smoke', action='store_true')
    args = parser.parse_args()
    if not args.smoke and os.getenv('GITHUB_ACTIONS') != 'true':
        parser.error('profiling runs only on GitHub Actions')
    args.out.mkdir(parents=True, exist_ok=True)
    if not args.smoke:
        print('| Depth | Present Ir/reply early → late | Candidate | Hyper | Candidate / Hyper (late) | 1.10× target |')
        print('| ---: | ---: | ---: | ---: | ---: | --- |')
    for depth in DEPTHS:
        work = []
        for arm, binary, runtime in [('present', args.present, 'ritsu'),
                                     ('candidate', args.candidate, 'ritsu'),
                                     ('hyper', args.candidate, 'tokio')]:
            if args.smoke:
                exchange([binary.resolve()], runtime, depth, 2 * depth)
                print(f'verified {arm}, depth {depth}: warmup and two batches')
            else:
                work.append(slopes([profile(binary.resolve(), runtime, depth, n,
                                            args.out / f'{arm}-{depth}-{n}') for n in SAMPLES]))
        if not args.smoke:
            _, candidate, hyper = work
            if hyper[1] <= 0:
                raise ValueError('nonpositive Hyper late slope')
            ratio = candidate[1] / hyper[1]
            verdict = ('met' if ratio <= TARGET else 'missed') if all(map(stable, work)) else 'no verdict: slope drift'
            cells = ' | '.join(f'{early:,.0f} → {late:,.0f}' for early, late in work)
            print(f'| {depth} | {cells} | {ratio:.3f}× | {verdict} |', flush=True)


if __name__ == '__main__':
    main()
