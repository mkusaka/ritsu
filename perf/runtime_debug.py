#!/usr/bin/env python3
"""Paired local CPU pilot for the prototype echo flight recorder."""
import argparse
import contextlib
import resource
import socket
import statistics
import subprocess
import time

from swap_checks import exchange


def cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def sample(binary, bursts):
    before = cpu()
    with subprocess.Popen([binary, 'proto', '2', '64', 'plain'], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True) as server:
        try:
            address = server.stdout.readline().removeprefix('listening ').strip()
            host, port = address.rsplit(':', 1)
            with contextlib.ExitStack() as stack:
                peers = [stack.enter_context(socket.create_connection((host, int(port)), timeout=2))
                         for _ in range(8)]
                for peer in peers:
                    peer.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                exchange(peers, bytes(64), False)
                wall, client = time.monotonic(), time.process_time()
                for turn in range(bursts):
                    exchange(peers, bytes([turn % 256]) * 64, False)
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
    args = parser.parse_args()
    if args.bursts < 1:
        parser.error('bursts must be positive')
    ratios, drift, shares = [], [], []
    bins = {'off': args.off, 'control': args.off, 'on': args.on}
    for order in [('off', 'on', 'control'), ('on', 'control', 'off'),
                  ('control', 'off', 'on')] * 2:
        rows = {arm: sample(bins[arm], args.bursts) for arm in order}
        off, control, on = (rows[arm][0] for arm in ('off', 'control', 'on'))
        ratios.append(on / ((off + control) / 2))
        drift.append(abs(off - control) / ((off + control) / 2))
        shares.extend(share for _, share in rows.values())
        print(f'off {off:.3f}  duplicate {control:.3f}  on {on:.3f} us/reply  ratio {ratios[-1]:.3f}', flush=True)
    ratio = statistics.median(ratios)
    noise = statistics.median(drift)
    print(f'{(args.bursts + 1) * 8} replies/start; median on/off {ratio:.3f}; '
          f'duplicate drift {noise:.1%}; max client CPU share {max(shares):.1%}')
    if max(shares) >= .85 or noise >= max(.05, abs(ratio - 1)):
        print('inconclusive local pilot')
    else:
        print('within target on this host' if ratio <= 1.05 else 'misses target on this host')


if __name__ == '__main__':
    main()
