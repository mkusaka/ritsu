#!/usr/bin/env python3
"""Paired local CPU pilot for the prototype echo flight recorder."""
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
                for turn in range(1, bursts + 1):
                    one(turn)
                share = (time.process_time() - client) / (time.monotonic() - wall)
            server.stdin.write('quit\n')
            server.stdin.flush()
            if server.wait(timeout=4):
                raise RuntimeError('server failed to stop')
        finally:
            if server.poll() is None:
                server.kill()
                server.wait()
    return (cpu() - before) * 1e6 / (8 * (bursts + 1)), share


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
    ratios, drift, shares, starts = [], [], [], []
    bins = {'off': args.off, 'control': args.off, 'on': args.on}
    for order in [('off', 'on', 'control'), ('on', 'control', 'off'),
                  ('control', 'off', 'on')] * 2:
        rows = {arm: sample(bins[arm], args.bursts, args.protocol, args.every) for arm in order}
        starts.append(rows)
        off, control, on = (rows[arm][0] for arm in ('off', 'control', 'on'))
        ratios.append(on / ((off + control) / 2))
        drift.append(abs(off - control) / ((off + control) / 2))
        shares.extend(share for _, share in rows.values())
        print(f'off {off:.3f}  duplicate {control:.3f}  on {on:.3f} us/reply  ratio {ratios[-1]:.3f}', flush=True)
    ratio = statistics.median(ratios)
    noise = statistics.median(drift)
    print(f'{(args.bursts + 1) * 8} replies/start; median on/off {ratio:.3f}; '
          f'duplicate drift {noise:.1%}; max client CPU share {max(shares):.1%}')
    valid = max(shares) < .85 and noise < .05
    status = 'inconclusive' if not valid else 'pass' if ratio <= 1.05 else 'miss'
    print(f'{args.protocol}, every={args.every}: {status}')
    if args.json:
        args.json.write_text(json.dumps(dict(protocol=args.protocol, every=args.every, status=status,
                                             ratio=ratio, drift=noise, client_share=max(shares), starts=starts), indent=2) + '\n')


if __name__ == '__main__':
    main()
