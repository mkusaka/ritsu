#!/usr/bin/env python3
"""Paired repair pilot, independent of the HTTP/2 adoption judge."""
import argparse
import json
from pathlib import Path
import signal
from statistics import median
from types import SimpleNamespace

from h2 import process, timeout
from h2_attribution import replay
from h2_gate import METRICS, QUICK, orders, sample

SETTLE = 2.1  # One second of quiet plus the driver's one-second patrol.
ARMS = ('base', 'head', 'duplicate', 'compat')


def heap(binary, peer, arm, folder):
    cert = str(folder / 'peer.der')
    with process(binary, '0', 'server', arm, cert, '1') as server:
        port = str(int(server.stdout.readline()))
        with process(peer, '1,2', 'client', 'h2', port, cert, 'memory', '32', '16', '1', '0', '2') as client:
            rows = {}
            for label in ('empty', 'idle', 'held', 'drained'):
                if client.stdout.readline().strip() != label:
                    raise RuntimeError(f'missing heap plateau: {label}')
                if label in ('idle', 'drained'):
                    import time
                    time.sleep(SETTLE)
                print(label, file=server.stdin, flush=True)
                reply = server.stdout.readline().strip().split(maxsplit=3)
                if not reply or reply[0] != label:
                    raise RuntimeError(f'missing heap census: {label}')
                rows[label] = dict(live=int(reply[1]), blocks=int(reply[2]), sizes=reply[3])
                print('go', file=client.stdin, flush=True)
            if client.wait() or server.poll() is not None:
                raise RuntimeError('peer or heap server failed')
    return rows


def summarize(rows, cell, tls):
    metrics = ('rss_conn', 'rss_stream', 'private_conn', 'private_stream') if cell == 'memory' else METRICS
    for metric in metrics:
        for target, ref in [('head', 'base'), ('duplicate', 'head'), ('base', 'compat'), ('head', 'compat')]:
            ratios = [r[target][metric] / r[ref][metric] for r in rows
                      if all(not r[a].get('error') and r[a].get(metric, 0) > 0 for a in (target, ref))]
            summary = ', '.join(f'{x:.4f}' for x in (min(ratios), median(ratios), max(ratios))) if len(ratios) >= 5 else 'inconclusive'
            print(f'{cell} tls={tls} {metric} {target}/{ref}: {summary} ({len(ratios)}/6)', flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('base', type=Path)
    p.add_argument('head', type=Path)
    p.add_argument('output', type=Path)
    p.add_argument('--heap', nargs=2, type=Path, metavar=('BASE_HEAP', 'HEAD_HEAP'))
    args = p.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    signal.signal(signal.SIGALRM, timeout)
    opts = SimpleNamespace(smoke=False, server_cpus='0', peer_cpus='1,2', pacer_cpu=3,
                           workers=1, peer_workers=2, rtt=0)
    binaries = dict(base=args.base, head=args.head, duplicate=args.head, compat=args.head)
    if args.heap:
        diagnostics = args.output / 'heap.jsonl'
        with diagnostics.open('w', buffering=1) as f:
            for label, binary, arm in [('base', args.heap[0], 'h2'), ('head', args.heap[1], 'h2'),
                                       ('compat', args.heap[1], 'compat')]:
                signal.alarm(120)
                try:
                    row = heap(binary, args.head, arm, args.output)
                except (OSError, ValueError, RuntimeError) as error:
                    row = {'error': str(error)}
                finally:
                    signal.alarm(0)
                print(json.dumps(dict(arm=label, **row)), file=f)
        return
    with (args.output / 'pairs.jsonl').open('w', buffering=1) as f:
        for scenario in QUICK:
            for tls in (False, True):
                rounds = []
                for i, order in enumerate(list(orders(ARMS))[:6]):
                    rows = {}
                    for label in order:
                        signal.alarm(120)
                        try:
                            rows[label] = sample(args.head, 'compat' if label == 'compat' else 'h2', scenario,
                                                 tls, opts, server_binary=binaries[label], settle=SETTLE)
                        except (OSError, ValueError, RuntimeError) as error:
                            rows[label] = {'error': str(error)}
                        finally:
                            signal.alarm(0)
                    print(json.dumps(dict(cell=scenario[0], tls=tls, round=i, order=order, rows=rows)), file=f)
                    rounds.append(rows)
                summarize(rounds, scenario[0], tls)
    with (args.output / 'wire.jsonl').open('w', buffering=1) as f:
        for label in ('base', 'head', 'compat'):
            folder = args.output / f'wire-{label}'
            folder.mkdir()
            signal.alarm(120)
            try:
                row = replay(binaries[label], 'compat' if label == 'compat' else 'h2', 8, folder, 'wire')
            except (OSError, ValueError, RuntimeError) as error:
                row = {'error': str(error)}
            finally:
                signal.alarm(0)
            print(json.dumps(dict(arm=label, **row)), file=f)


if __name__ == '__main__':
    main()
