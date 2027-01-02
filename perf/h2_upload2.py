#!/usr/bin/env python3
"""Prepare pinned H2 subjects and pair them; keep heap probes out of timed binaries."""
import argparse
import io
import json
import os
from pathlib import Path
import shutil
import signal
from statistics import median
import subprocess
import tempfile
import time
from types import SimpleNamespace

from h2 import process, timeout
from h2_attribution import replay
from h2_gate import QUICK, METRICS, orders, resident, sample

ROOT = Path(__file__).resolve().parents[1]
# The first phase isolates each adjacent change, not just the final combination.
REVISIONS = {
    'old': '62b76642b2ed1f7a9a1b76c53a26a8059348cabecdf2c75497898ae0f6134f0f',
    'bundle': '36b4b857f976ed75a72353c28b630877315ae7d50ca3cbb159b15b7ab87589b4',
    'base': '4297a1fca664b3e6622ec037b0ab884199b9cd1119aa64ff9fe19e6930615f6d',
    'batch': '8f4d2197000f7e74296bcbda81e3f14fe0159c03a55ba673b1dba375501f0061',
    'table': 'bf136c9083fd61a6849e0923bbad7a47c7dedfd3824210dbd224cb74e7d57020',
    'quiet': '2caeaba6e323d1913da17eb26949fcbb0397b5ee389f2c5673eb177436a6f0dd',
}
METER = 'b14fb5b626a0349c9f2ce15315f129e9c888cceca8d86926838d0c9047bd76b5'
SETTLE = 2.1  # One second since last positive read plus one patrol.
PORTABLE = shutil.which('taskset') is None


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT)


def swap(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f'pinned meter or fixture changed: {old!r}')
    return text.replace(old, new)


def instrument(src):
    src.joinpath('heap_probe.rs').write_bytes(ROOT.joinpath('perf/h2_upload2_meter.rs').read_bytes())
    sc = src / 'scopebudget'
    sc.mkdir()
    lib = git('show', f'{METER}:crates/scopebudget/src/lib.rs').decode().split('#[doc(hidden)]', 1)[0]
    lib = swap(lib, '#[cfg(feature = "copy")]\npub mod copy;\npub mod heap;\npub mod process;\npub mod stack;',
               'pub mod heap;')
    sc.joinpath('mod.rs').write_text('#![allow(dead_code)]\n' + lib)
    heap = git('show', f'{METER}:crates/scopebudget/src/heap.rs').decode()
    heap = swap(heap, 'use crate::{Metric, Scope, Verdict};', 'use super::{Metric, Scope, Verdict};')
    heap = swap(heap, 'let collect = run.sites.len() < run.site_limit;',
                'let live_only = run.site_limit == usize::MAX;\n        let collect = live_only || run.sites.len() < run.site_limit;')
    heap = swap(heap, 'if collect {\n            run.sites.extend(site.clone());',
                'if collect && !live_only {\n            run.sites.extend(site.clone());')
    heap = swap(heap, 'log.add(new.addr(),', 'log.add(new.expose_provenance(),')
    heap = swap(heap, 'log.add(ptr.addr(),', 'log.add(ptr.expose_provenance(),')
    extra = '''    pub fn live_sites(&self) -> (Counts, Vec<(usize, usize, Option<Site>)>) {
        #[cfg(target_os = "linux")]
        unsafe extern "C" { fn malloc_usable_size(ptr: *const std::ffi::c_void) -> usize; }
        #[cfg(target_os = "macos")]
        unsafe extern "C" { fn malloc_size(ptr: *const std::ffi::c_void) -> usize; }
        ledger(|log, _| {
            let blocks = log.blocks.iter().filter(|(_, b)| b.id == self.id).map(|(ptr, b)| {
                let ptr = std::ptr::with_exposed_provenance(*ptr);
                // SAFETY: System allocated this block and it remains live under the meter's
                // lock, which serializes removal and realloc. Only observe its usable class.
                #[cfg(target_os = "linux")]
                let usable = unsafe { malloc_usable_size(ptr) };
                #[cfg(target_os = "macos")]
                let usable = unsafe { malloc_size(ptr) };
                (b.bytes, usable, b.site.clone())
            }).collect();
            (log.runs[&self.id].counts, blocks)
        }).unwrap()
    }

'''
    heap = swap(heap, '    pub fn census(&self)', extra + '    pub fn census(&self)')
    sc.joinpath('heap.rs').write_text(heap)
    main = src / 'main.rs'
    text = swap(main.read_text(), 'mod peer;', 'mod peer;\nmod heap_probe;')
    sig = 'fn server(arm: &str, cert: &str, workers: usize) -> Result<()> {'
    main.write_text(swap(text, sig, sig + '\n    heap_probe::start();'))


def prepare(tree, label, mode, *, revisions=REVISIONS):
    tree.mkdir(parents=True, exist_ok=False)
    rev = revisions[label]
    if git('rev-parse', f'{rev}^{{commit}}').decode().strip() != rev:
        raise ValueError('subject did not match its pinned revision')
    with tempfile.TemporaryFile() as archive:
        subprocess.run(['git', 'archive', rev], cwd=ROOT, stdout=archive, check=True)
        archive.seek(0)
        subprocess.run(['tar', '-xf', '-', '-C', tree], stdin=archive, check=True)
    fixture = tree / 'perf/h2-gate'
    if fixture.exists():
        shutil.rmtree(fixture)
    shutil.copytree(ROOT / 'perf/h2-gate', fixture, ignore=shutil.ignore_patterns('target'))
    if mode == 'heap':
        instrument(fixture / 'src')


def census(stream, stage):
    label, live, blocks, rows, missing = stream.readline().strip().split('\t')
    if label != stage:
        raise RuntimeError(f'expected heap plateau {stage}, got {label}')
    sites = []
    for _ in range(int(rows)):
        requested, usable, count, stack = stream.readline().rstrip('\n').split('\t', 3)
        requested, usable, count = map(int, (requested, usable, count))
        if not 0 < requested <= usable or count < 1:
            raise RuntimeError('invalid allocation class')
        sites.append((requested, usable, count, stack))
    if (sum(r * n for r, _, n, _ in sites), sum(n for _, _, n, _ in sites)) != (int(live), int(blocks)):
        raise RuntimeError('live sites do not reconcile to the heap meter')
    if int(missing):
        raise RuntimeError(f'{missing} live blocks have no allocation site')
    return dict(live=int(live), blocks=int(blocks), usable=sum(u * n for _, u, n, _ in sites), sites=sites)


def plateau(binary, peer, arm, tls, conns, slots, instrumented):
    with tempfile.TemporaryDirectory() as tmp:
        cert = str(Path(tmp) / 'peer.der') if tls else '-'
        with process(binary, None if PORTABLE else '0', 'server', arm, cert, '1') as server:
            port = str(int(server.stdout.readline()))
            with process(peer, None if PORTABLE else '1,2,3', 'client', 'h2', port, cert, 'memory',
                         str(conns), str(slots), '1', '0', '3') as client:
                def take(stage):
                    if not instrumented:
                        return resident(server.pid)
                    print(stage, file=server.stdin, flush=True)
                    return census(server.stdout, stage)

                data = {}
                for stage in ('empty', 'idle', 'held', 'drained'):
                    if client.stdout.readline().strip() != stage:
                        raise RuntimeError(f'missing peer plateau {stage}')
                    if stage == 'idle':
                        time.sleep(SETTLE)
                    data[stage] = take(stage)
                    if stage == 'held':
                        time.sleep(SETTLE)
                        data['quiet_held'] = take('quiet_held')
                    print('go', file=client.stdin, flush=True)
                if client.wait() or server.poll() is not None:
                    raise RuntimeError('peer or server failed')
                if instrumented:
                    return data
                row = {}
                for i, kind in enumerate(('rss', 'private')):
                    empty, idle, held, quiet, drained = (data[s][i] for s in ('empty', 'idle', 'held', 'quiet_held', 'drained'))
                    row.update({f'{kind}_conn': (idle - empty) / conns,
                                f'{kind}_stream': (held - idle) / (conns * slots),
                                f'{kind}_quiet_stream': (quiet - idle) / (conns * slots),
                                f'{kind}_held_conn': (held - empty) / conns,
                                f'{kind}_retained': (drained - idle) / conns})
                return row


def measured(action):
    signal.alarm(120)
    try:
        return action()
    except (OSError, RuntimeError, ValueError) as exc:
        return {'error': str(exc)}
    finally:
        signal.alarm(0)


def summarize(rows, cell, tls):
    metrics = ('rss_conn', 'rss_stream', 'private_conn', 'private_stream') if cell == 'memory' else METRICS
    comparisons = [(x, 'old') for x in ('batch', 'table', 'quiet')] + [
        ('batch', 'base'), ('table', 'batch'), ('quiet', 'table'), ('duplicate', 'quiet'),
        ('quiet', 'compat'), ('quiet', 'tokio'), ('bundle', 'old')]
    for a, b in comparisons:
        for m in metrics:
            pairs = [r[a][m] / r[b][m] for r in rows if all(not r[x].get('error') and r[x].get(m, 0) > 0 for x in (a, b))]
            vals = '/'.join(f'{x:.4f}' for x in (min(pairs), median(pairs), max(pairs))) if len(pairs) >= 5 else 'inconclusive'
            print(f'{cell} tls={int(tls)} {m} {a}/{b}: {vals} ({len(pairs)}/6)', flush=True)


def run(binaries, output, mode, labels, wire, *, revisions=REVISIONS, control='quiet', smoke=False):
    signal.signal(signal.SIGALRM, timeout)
    output.mkdir(parents=True, exist_ok=True)
    def binary(label, kind):
        return (binaries / kind / label / 'release/h2gate').resolve()
    arms = (*revisions, 'duplicate', 'compat', 'tokio')
    peer = binary(control, 'plain')
    if mode == 'heap':
        inconclusive = False
        with (output / 'heap.jsonl').open('w', buffering=1) as f:
            for label in labels:
                for tls in (False, True):
                    for slots in (1, 16, 100):
                        data = measured(lambda: plateau(binary(label, mode), peer, 'h2', tls, 4, slots, True))
                        inconclusive |= 'error' in data
                        print(json.dumps(dict(arm=label, tls=tls, conns=4, slots=slots, **data)), file=f)
        return int(inconclusive)

    opts = SimpleNamespace(smoke=False, server_cpus='0', peer_cpus='1,2', pacer_cpu=3,
                           workers=1, peer_workers=2, rtt=0)
    with (output / ('smoke.jsonl' if smoke else 'pairs.jsonl')).open('w', buffering=1) as f:
        for scenario in QUICK:
            cell = scenario[0]
            if cell == 'burst100' or (smoke and cell != 'duplex'):
                continue
            for tls in ((False,) if smoke else (False, True)):
                rounds = []
                for i, order in enumerate(list(orders(arms))[:1 if smoke else 6]):
                    rows = {}
                    for label in order:
                        arm = label if label in ('compat', 'tokio') else 'h2'
                        server = binary(label if label in revisions else control, 'plain')
                        if cell == 'memory':
                            rows[label] = measured(lambda: plateau(server, peer, arm, tls, scenario[1], scenario[2], False))
                        else:
                            # Non-paced cells can use the spare core to give TLS peers headroom.
                            opts.peer_cpus, opts.peer_workers = ('1,2', 2) if scenario[4] else ('1,2,3', 3)
                            rows[label] = measured(lambda: sample(peer, arm, scenario, tls, opts, server_binary=server))
                    print(json.dumps(dict(cell=cell, tls=tls, round=i, order=order, rows=rows)), file=f)
                    if smoke:
                        # Local peer headroom is not qualifying evidence. Require all checked replies and timing receipts.
                        failed = {a: row for a, row in rows.items() if row.get('error') not in (None, 'peer CPU')
                                  or not all(row.get(metric, 0) > 0 for metric in METRICS)}
                        if failed:
                            raise RuntimeError(f'incomplete duplex smoke: {failed}')
                    rounds.append(rows)
                if revisions is REVISIONS:
                    summarize(rounds, cell, tls)
    if wire:
        with (output / 'wire.jsonl').open('w', buffering=1) as f:
            for label in (*revisions, 'compat', 'tokio'):
                folder = output / f'wire-{label}'
                folder.mkdir()
                arm = label if label in ('compat', 'tokio') else 'h2'
                server = binary(label if label in revisions else control, 'plain')
                data = measured(lambda: replay(server, arm, 8, folder, 'wire'))
                print(json.dumps(dict(arm=label, **data)), file=f)
    return 0


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest='command', required=True)
    build = sub.add_parser('prepare')
    build.add_argument('tree', type=Path)
    build.add_argument('label', choices=REVISIONS)
    build.add_argument('mode', choices=('plain', 'heap'))
    trial = sub.add_parser('run')
    trial.add_argument('binaries', type=Path)
    trial.add_argument('output', type=Path)
    trial.add_argument('mode', choices=('plain', 'heap'))
    trial.add_argument('--labels', nargs='+', choices=REVISIONS, default=list(REVISIONS))
    trial.add_argument('--wire', action='store_true')
    sub.add_parser('self-test')
    args = p.parse_args()
    if args.command == 'prepare':
        prepare(args.tree, args.label, args.mode)
    elif args.command == 'run':
        return run(args.binaries, args.output, args.mode, args.labels, args.wire)
    else:
        assert census(io.StringIO('idle\t16\t2\t1\t0\n8\t24\t2\tsite\n'), 'idle')['usable'] == 48
        try:
            census(io.StringIO('idle\t15\t2\t1\t0\n8\t24\t2\tsite\n'), 'idle')
        except RuntimeError:
            pass
        else:
            raise AssertionError('accepted a nonreconciling allocation census')
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
