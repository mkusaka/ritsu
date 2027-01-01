"""Adoption gate of docs/http2-window-sharing.md for the HTTP/2 connection grant.

1 MiB uploads on one plain TCP connection at 1 and 100 streams, 2,000 requests a
sample, five alternating pairs on one host. A cell passes if the median pair
ratios candidate/control are rps >= 0.95 and p99 <= 1.05. "straddle" means that
the pairs lie on both sides of a limit: run the whole gate once more, and the
cell needs both medians within. A sample that the replay marks invalid makes the
cell inconclusive. Any reset or wrong byte count ends the run.
"""
import socket
import statistics
import sys
from pathlib import Path

import h2

CELLS = (('upload,1,1,2000,0,1', 1), ('upload,1,100,20,0,1', 100))
LIMITS = (('p99', 2, 1.05), ('rps', 0, 0.95))  # name, column of h2.sample, limit


def opening_credit(binary):
    """The connection WINDOW_UPDATE that the server opens with."""
    with h2.process(binary, None, 'native', '-', '1') as server:
        port = int(server.stdout.readline())
        with socket.create_connection(('127.0.0.1', port), 10) as peer:
            peer.sendall(b'PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n' + bytes([0, 0, 0, 4, 0, 0, 0, 0, 0]))
            with peer.makefile('rb') as frames:
                while True:
                    head = frames.read(9)
                    body = frames.read(int.from_bytes(head[:3], 'big'))
                    if head[3] == 8 and head[5:] == bytes(4):
                        return int.from_bytes(body, 'big')


def verdict(name, limit, ratios):
    within = [r <= limit if name == 'p99' else r >= limit for r in ratios]
    median = statistics.median(ratios)
    if 0 < sum(within) < len(within):
        return median, 'straddle'
    return median, 'pass' if within[0] else 'FAIL'


def main():
    control, candidate = (Path(p).resolve() for p in sys.argv[1:3])
    arms = {'control': control, 'candidate': candidate}
    credits = {arm: opening_credit(binary) for arm, binary in arms.items()}
    print('opening connection credit', credits)
    if credits != {'control': 983041, 'candidate': 6487965}:
        raise SystemExit('the arms are not the intended pair')
    for script, streams in CELLS:
        pairs = []
        for pair in range(5):
            rows = {}
            for arm in ('control', 'candidate')[::1 if pair % 2 == 0 else -1]:
                h2.signal.alarm(120)
                rows[arm] = h2.sample(arms[arm], 'native', script, False, False, True)
                h2.signal.alarm(0)
                print(f'sample streams={streams} pair={pair + 1} {arm} rps={rows[arm][0]:.1f}'
                      f' p99_us={rows[arm][2]} valid={rows[arm][-1]}', flush=True)
            pairs.append(rows)
        invalid = not all(row[-1] for rows in pairs for row in rows.values())
        for name, column, limit in LIMITS:
            ratios = [rows['candidate'][column] / rows['control'][column] for rows in pairs]
            median, result = verdict(name, limit, ratios)
            print(f'cell streams={streams} {name} median={median:.3f} limit={limit}'
                  f' ratios={",".join(f"{r:.3f}" for r in ratios)}'
                  f' {"inconclusive" if invalid else result}', flush=True)


if __name__ == '__main__':
    h2.signal.signal(h2.signal.SIGALRM, h2.timeout)
    main()
