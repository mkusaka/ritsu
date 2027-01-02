#!/usr/bin/env python3
"""Paired CPU screen for the prototype flight recorder at a fixed burst rate."""
import argparse
import contextlib
import http.client
import json
import os
from pathlib import Path
import resource
import socket
import statistics
import subprocess
import time

from swap_checks import exchange

BURST_NS = 2_000_000


def paced(bursts, exchange_one, *, clock=time.monotonic_ns, sleep=time.sleep):
    """Offer one eight-reply burst per period without a catch-up burst."""
    late = 0
    for turn in range(1, bursts + 1):
        deadline = clock() + BURST_NS
        exchange_one(turn)
        left = deadline - clock()
        if left <= 0:
            late += 1
        else:
            sleep(left / 1e9)
            late += clock() >= deadline + BURST_NS
    return late


def verdict(ratio, drift, client, late):
    if client >= .85 or drift >= .05 or late >= .01:
        return 'inconclusive'
    return 'pass' if ratio <= 1.05 else 'miss'


def cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def http_exchange(peers):
    for peer in peers:
        peer.sendall(b'GET / HTTP/1.1\r\nHost: localhost\r\n\r\n')
    for peer in peers:
        with http.client.HTTPResponse(peer) as reply:
            reply.begin()
            expected = b'debug fixture: 0123456789abcdef0123456789abcdef0123456789abcdef01'
            if reply.status != 200 or reply.read() != expected:
                raise RuntimeError('incorrect HTTP reply')


def sample(binary, bursts, protocol, every, locks=False):
    before = cpu()
    args = ['bench'] if protocol == 'http' else ['proto', '2', '64', 'plain']
    env = dict(os.environ, RITSU_DEBUG_EVERY=str(every))
    env.pop('RITSU_DEBUG', None)  # Don't measure file export at shutdown.
    env['RITSU_DEBUG_LOCKS'] = '1' if locks else '0'
    with subprocess.Popen([binary, *args], stdin=subprocess.PIPE, env=env,
                          stdout=subprocess.PIPE, text=True) as server:
        try:
            address = server.stdout.readline().removeprefix('listening ').strip()
            host, port = address.rsplit(':', 1)
            with contextlib.ExitStack() as stack:
                peers = [stack.enter_context(socket.create_connection((host, int(port)), timeout=2))
                         for _ in range(8)]
                for peer in peers:
                    peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                def one(turn):
                    if protocol == 'http':
                        http_exchange(peers)
                    else:
                        exchange(peers, bytes([turn % 256]) * 64, False)

                one(0)
                wall, client = time.monotonic(), time.process_time()
                late = paced(bursts, one)
                share = (time.process_time() - client) / (time.monotonic() - wall)
            server.stdin.write('quit\n')
            server.stdin.flush()
            if server.wait(timeout=4):
                raise RuntimeError('server failed to stop')
        finally:
            if server.poll() is None:
                server.kill()
                server.wait()
    return (cpu() - before) * 1e6 / (8 * (bursts + 1)), share, late


def summarize(starts, arm, bursts):
    ratios, drift, shares, late_slots = [], [], [], []
    for row in starts:
        off, control, on = (row[key][0] for key in ('off', 'control', arm))
        baseline = (off + control) / 2
        ratios.append(on / baseline)
        drift.append(abs(off - control) / baseline)
        for key in ('off', 'control', arm):
            shares.append(row[key][1])
            late_slots.append(row[key][2])
    ratio = statistics.median(ratios)
    noise = statistics.median(drift)
    late = max(late_slots) / bursts
    return dict(ratio=ratio, drift=noise, client_share=max(shares), late_share=late,
                status=verdict(ratio, noise, max(shares), late))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('off')
    parser.add_argument('on')
    parser.add_argument('--bursts', type=int, default=3000)
    parser.add_argument('--protocol', choices=['echo', 'http'], default='echo')
    parser.add_argument('--every', type=int, default=1)
    parser.add_argument('--json', type=Path)
    parser.add_argument('--compare-locks', action='store_true')
    args = parser.parse_args()
    if min(args.bursts, args.every) < 1:
        parser.error('bursts and every must be positive')
    starts = []
    bins = {'off': args.off, 'on': args.on, 'control': args.off}
    if args.compare_locks:
        bins['locks'] = args.on
    arms = list(bins)
    for offset in list(range(len(arms))) * 2:
        rows = {arm: sample(bins[arm], args.bursts, args.protocol, args.every, arm == 'locks')
                for arm in arms[offset:] + arms[:offset]}
        starts.append(rows)
        print('  '.join(f'{arm} {rows[arm][0]:.3f}' for arm in arms) + ' us/reply', flush=True)
    summary = summarize(starts, 'on', args.bursts)
    result = dict(protocol=args.protocol, every=args.every, period_us=BURST_NS // 1000,
                  starts=starts, **summary)
    if args.compare_locks:
        result['locks'] = summarize(starts, 'locks', args.bursts)
        result['locks']['incremental_ratio'] = statistics.median(r['locks'][0] / r['on'][0] for r in starts)
    print(f'{(args.bursts + 1) * 8} replies/start ({args.protocol}, every={args.every})')
    for arm, row in [('on', summary)] + ([('locks', result['locks'])] if args.compare_locks else []):
        print(f"{arm}/off {row['ratio']:.3f} ({row['status']}); duplicate drift {row['drift']:.1%}; "
              f"max client CPU share {row['client_share']:.1%}; max late slots {row['late_share']:.2%}")
    if args.json:
        args.json.write_text(json.dumps(result, indent=2) + '\n')


if __name__ == '__main__':
    main()
