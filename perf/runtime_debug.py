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


def sample(binary, bursts, protocol, every):
    before = cpu()
    args = ['bench'] if protocol == 'http' else ['proto', '2', '64', 'plain']
    env = dict(os.environ, RITSU_DEBUG_EVERY=str(every))
    env.pop('RITSU_DEBUG', None)  # Don't measure file export at shutdown.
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('off')
    parser.add_argument('on')
    parser.add_argument('--bursts', type=int, default=3000)
    parser.add_argument('--protocol', choices=['echo', 'http'], default='echo')
    parser.add_argument('--every', type=int, default=1)
    parser.add_argument('--json', type=Path)
    args = parser.parse_args()
    if min(args.bursts, args.every) < 1:
        parser.error('bursts and every must be positive')
    ratios, drift, shares, late_slots, starts = [], [], [], [], []
    bins = {'off': args.off, 'control': args.off, 'on': args.on}
    for order in [('off', 'on', 'control'), ('on', 'control', 'off'),
                  ('control', 'off', 'on')] * 2:
        rows = {arm: sample(bins[arm], args.bursts, args.protocol, args.every) for arm in order}
        starts.append(rows)
        off, control, on = (rows[arm][0] for arm in ('off', 'control', 'on'))
        ratios.append(on / ((off + control) / 2))
        drift.append(abs(off - control) / ((off + control) / 2))
        shares.extend(share for _, share, _ in rows.values())
        late_slots.extend(late for _, _, late in rows.values())
        print(f'off {off:.3f}  duplicate {control:.3f}  on {on:.3f} us/reply  ratio {ratios[-1]:.3f}', flush=True)
    ratio = statistics.median(ratios)
    noise = statistics.median(drift)
    late = max(late_slots) / args.bursts
    print(f'{(args.bursts + 1) * 8} replies/start; median on/off {ratio:.3f}; '
          f'duplicate drift {noise:.1%}; max client CPU share {max(shares):.1%}; '
          f'max late slots {late:.2%}')
    status = verdict(ratio, noise, max(shares), late)
    print(f'{args.protocol}, every={args.every}: {status}')
    if args.json:
        args.json.write_text(json.dumps(dict(protocol=args.protocol, every=args.every, status=status,
                                             ratio=ratio, drift=noise, client_share=max(shares),
                                             late_share=late, period_us=BURST_NS // 1000, starts=starts),
                                        indent=2) + '\n')


if __name__ == '__main__':
    main()
