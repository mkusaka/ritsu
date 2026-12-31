"""Untimed fixtures for the replacement dispatcher, provenance, pairing and soft failures."""
from contextlib import redirect_stdout
import csv
import io
import json
from pathlib import Path
import shlex
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import baseline
from replacement_dispatch import ARMS as DISPATCH_ARMS, STAGES, plan
from replacement_judge import ARMS, Evidence, MISS, OPEN, PASS, arrival_screen, confirmation_help, judge as judge_artifacts, main, paired, small_load_ok

SHA = 'a' * 64


class Replacement(unittest.TestCase):
    def test_dispatch_preserves_order_and_covers_both_layouts(self):
        output = io.StringIO()
        with redirect_stdout(output):
            for stage in STAGES:
                plan('candidate-ref', SHA, stage)
        commands = [shlex.split(line) for line in output.getvalue().splitlines() if line.startswith('gh ')]
        self.assertTrue(all(c[:3] == ['gh', 'workflow', 'run'] and c[4:6] == ['--ref', 'candidate-ref'] for c in commands))
        self.assertEqual(commands[0][3], 'ci.yml')
        depth = [c for c in commands if 'runtimes=' + ','.join(baseline.DEPTH_ARMS) in c]
        self.assertEqual(len(depth), 2)
        self.assertTrue({'runner=ubuntu-24.04', 'workers=1', 'only=closed-(83|125)-64'}.issubset(depth[0]))
        self.assertTrue({'runner=github-arm64', 'workers=2', 'only=closed-(166|250)-64'}.issubset(depth[1]))
        confirm = [c for c in commands if 'runtimes=' + ','.join(baseline.CONFIRMATION_ARMS) in c]
        self.assertEqual(len(confirm), 2)
        self.assertTrue(all('rounds=8' in c and c.index('groups=["any"]') > 0 for c in confirm))
        both = [c for c in commands if c[3] == 'prototype.yml' and 'groups=["overload"]' not in c
                and c not in depth + confirm]
        self.assertTrue(all('runtimes=' + DISPATCH_ARMS in c for c in both))
        for kind in ('protocol_work=protocol', 'work=spread'):
            for layout in baseline.CANDIDATES.values():
                self.assertTrue(any(kind in c and f'candidate_layout={layout}' in c for c in commands))
        smoke = next(i for i, c in enumerate(commands) if 'protocol_work=smoke' in c)
        protocol = next(i for i, c in enumerate(commands) if 'protocol_work=protocol' in c)
        paid = next(i for i, c in enumerate(commands) if 'work=spread' in c)
        self.assertLess(smoke, protocol)
        self.assertLess(protocol, paid)
        self.assertTrue(any('(single|burst)-5000(-64)?' in field for c in commands for field in c))
        self.assertIn('seconds=9000', next(c for c in commands[paid:] if c[3] == 'core-soak.yml'))
        self.assertTrue(all('protocol_candidate=' + SHA in c for c in commands if 'protocol_prototype=true' in c))

    def test_exact_candidate_build_and_trace(self):
        with patch.object(baseline, 'run') as run:
            baseline.build_prototypes((*ARMS, baseline.SHARDS))
            features = [c.args[c.args.index('--features') + 1] for c in run.call_args_list]
        self.assertEqual(features, ['proto-candidate', 'proto-shards'])
        for arm, layout in baseline.CANDIDATES.items():
            self.assertEqual(baseline.built(arm), baseline.built(baseline.CANDIDATE))
            self.assertIn(f'PROTO_CANDIDATE_LAYOUT={layout}', baseline.program('server', arm))
            self.assertNotIn('PROTO_OWN_EVENT_QUEUES=1', baseline.program('server', arm))
        with patch.object(baseline, 'run') as run:
            baseline.build_prototypes((baseline.CANDIDATE,), counters=True, trace=True)
        self.assertIn('proto-candidate,proto-counters,quota-trace', run.call_args.args)
        self.assertIn('--bin', run.call_args.args)

    def test_medians_use_common_rounds_and_choose_controls_only(self):
        limits = dict(p99_us=('<', 1.03, 0))
        arms = ARMS[:3]
        hosts = {host: {n: {a: {'p99_us': v} for a, v in zip(arms, (100 + host, 200, 102), strict=True)}
                        for n in range(5)} for host in (1, 2, 3)}
        judge = lambda: paired(hosts, arms, limits, lambda _: True, best=True)
        verdict, medians, host_medians = judge()
        self.assertEqual((verdict, medians, len(host_medians)), (PASS, {'p99_us': (102, 200, 102)}, 3))
        self.assertEqual(host_medians[1]['p99_us'], (101, 200, 102))
        for row in hosts[1].values():
            row[ARMS[2]]['p99_us'] = 106
        self.assertEqual(judge()[0], MISS)
        del hosts[1][0][ARMS[1]]
        self.assertEqual(judge()[0], OPEN)
        hosts[1][0][ARMS[1]] = {'p99_us': 10}
        hosts[1][1][ARMS[1]] = {'p99_us': 50}
        self.assertEqual(judge()[0], OPEN)  # Reference IQR, not a vote for the candidate.

    def test_the_better_control_of_the_same_host_is_the_reference(self):
        limits = dict(cpu_us=('<', 1.03, 0), per_second=('>', .98, 0))
        arms = ARMS[:3]
        def verdict(*candidates, best='host'):
            hosts = {}
            for host, (speed, better, cpu, rate) in enumerate(candidates):
                controls = [speed * (1 if n == better else 1.2) for n in (0, 1)]
                hosts[host] = {}
                for n in range(5):  # The whole host drifts by up to 4%. A pair of one round does not.
                    drift = 1 + n / 100
                    cost = (*controls, speed * cpu)
                    done = (*(1000 / c for c in controls), 1000 / speed * rate)
                    hosts[host][n] = {a: dict(cpu_us=c * drift, per_second=d / drift)
                                      for a, c, d in zip(arms, cost, done, strict=True)}
            return paired(hosts, arms, limits, lambda _: True, best=best)[0]
        equal = [(speed, better, 1.02, .985) for speed, better in ((10, 0), (14, 1), (20, 0))]
        self.assertEqual(verdict(*equal), PASS)  # The hosts differ twofold, the runtimes do not.
        self.assertEqual(verdict(*equal, best=True), MISS)
        for cpu, rate in ((1.04, 1), (1, .97)):
            for host in range(3):
                bad = list(equal)
                bad[host] = (*bad[host][:2], cpu, rate)
                self.assertEqual(verdict(*bad), MISS)
        self.assertEqual(verdict(*equal[:2]), OPEN)

    def test_stale_and_smoke_artifacts_are_inventoried_but_not_judged(self):
        with TemporaryDirectory() as folder:
            out = Path(folder)
            (out / 'one').mkdir()
            (out / 'protocol-cells.csv').write_text('protocol,cell,load,host,round,arm\nh1,64,closed,1,1,candidate\n')
            meta = dict(candidate=SHA, present=SHA, mode='prototype', smoke=True, arch='x86_64')
            (out / 'protocol-build.json').write_text(json.dumps(meta))
            (out / 'any.csv').write_text('scenario,runtime,round,metric,value\ntail-busy,ritsu,0,p999_us,1\n')
            (out / 'environment.txt').write_text('b' * 64 + '\nrelease: 1.101.0\nhost: x86_64-unknown-linux-gnu\n')
            evidence = Evidence([out, out / 'one'], SHA)
        self.assertFalse(evidence.samples)
        self.assertIn('one: no artifact files', evidence.notes)
        self.assertTrue(any('not this revision' in line for line in evidence.notes))
        self.assertTrue(any('exact revision' in line for line in evidence.notes))

    def test_csv_to_cli_validates_cpu_on_each_host(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)

            def artifact(arch, host, *, cpu=10, lag=8, isolated=True):
                out = root / f'{arch}-{host}'
                out.mkdir(exist_ok=True)
                (out / 'environment.txt').write_text(f'{SHA}\nrelease: 1.101.0\nhost: {arch}-unknown-linux-gnu\n')
                meta = dict(group='any', host=str(host), workers='2', rounds='5', window='10000', runtimes=','.join(ARMS))
                (out / 'baseline-build.json').write_text(json.dumps(meta))
                (out / 'placement.json').write_text(json.dumps(dict(physical_disjoint=isolated)))
                with (out / 'any.csv').open('w', newline='') as f:
                    w = csv.writer(f)
                    w.writerow(('scenario', 'runtime', 'round', 'metric', 'value'))
                    for case in ('burst-5000', 'burst-5000-64', 'single-5000', 'single-5000-64'):
                        for rnd in range(5):
                            for arm in ARMS:
                                row = dict(cpu_us=cpu if arm == ARMS[3] else 10, replies=50000, per_second=5000,
                                           max_us=900, client_lag_us=lag if arm == ARMS[3] else 8,
                                           near=.8 if case.startswith('burst') else .02)
                                w.writerows((case, arm, rnd, k, v) for k, v in row.items())

            def verdict(shared, owned):
                output = io.StringIO()
                with patch('sys.argv', ['replacement_judge.py', '--revision', SHA, folder]), redirect_stdout(output):
                    self.assertEqual(main(), 2)  # Other screens are missing on both layouts.
                rows = [line for line in output.getvalue().splitlines() if line.startswith('| ') and line[2].isdigit()]
                self.assertEqual(len(rows), 18)
                self.assertEqual(rows[1], f'| 2 CPU/reply, bursts and single arrivals | {shared} | {owned} |')

            for arch in ('x86_64', 'aarch64'):
                for host in (1, 2, 3):
                    artifact(arch, host)
            verdict(PASS, PASS)  # Values from DictReader are strings, including the IQR inputs.
            artifact('aarch64', 1, cpu=11)
            verdict(PASS, MISS)
            artifact('aarch64', 1, cpu=11, lag=101)
            verdict(PASS, OPEN)
            artifact('aarch64', 1, cpu=1, isolated=False)
            verdict(OPEN, OPEN)

    def test_confirmation_uses_exact_controls_and_both_series_limits(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            scene = 'blocked-worker-series'
            def artifact(arch, host, *, owned=1500, fixed=800, isolated=True, attributed=True, exact=True):
                out = root / f'{arch}-{host}'
                out.mkdir(exist_ok=True)
                (out / 'environment.txt').write_text(f'{SHA}\nrelease: 1.101.0\nhost: {arch}-unknown-linux-gnu\n')
                arms = ','.join(baseline.CONFIRMATION_ARMS)
                if not exact:
                    arms = arms.replace(baseline.CONFIRMATION_BASE, 'b' * 64)
                meta = dict(group='any', host=host, workers=2, rounds=8, window=10000, runtimes=arms)
                (out / 'baseline-build.json').write_text(json.dumps(meta))
                (out / 'placement.json').write_text(json.dumps(dict(physical_disjoint=isolated)))
                with (out / 'any.csv').open('w', newline='') as f:
                    w = csv.writer(f)
                    w.writerow(('scenario', 'runtime', 'round', 'metric', 'value'))
                    for rnd in range(3):
                        for arm in baseline.CONFIRMATION_ARMS:
                            patrol = arm == baseline.CONFIRMATION_FIXED
                            p99 = fixed if patrol else owned if arm == ARMS[3] else 1200
                            row = dict(p50_us=100, p99_us=p99, p999_us=2600)
                            if rnd == 0 and (attributed or arm != ARMS[3]):
                                row.update(patrol_fraction=int(patrol), call_fraction=int(not patrol))
                            w.writerows((scene, arm, rnd, k, v) for k, v in row.items())
            def status(arm=ARMS[3]):
                with redirect_stdout(io.StringIO()):
                    return confirmation_help(Evidence([root], SHA, arm), scene)
            for arch in ('x86_64', 'aarch64'):
                for host in (1, 2, 3):
                    artifact(arch, host)
            self.assertEqual(status(), PASS)
            artifact('aarch64', 1, owned=1501)
            self.assertEqual((status(ARMS[2]), status()), (PASS, MISS))
            artifact('aarch64', 1, fixed=700)
            self.assertEqual(status(), MISS)  # Within 1.5 ms, but over twice fixed.
            artifact('aarch64', 1, owned=1501, isolated=False)
            self.assertEqual(status(), OPEN)
            artifact('aarch64', 1, attributed=False)
            self.assertEqual(status(), OPEN)
            artifact('aarch64', 1, exact=False)
            self.assertEqual(status(), OPEN)

    def test_one_worker_depth_pins_the_server_and_rejects_client_saturation(self):
        v = dict(counts=1, fewest_of_a_connection=1, client_busiest=.89, busy_workers=.91)
        with patch.object(baseline, 'LINUX', True), patch.object(baseline, 'WORKERS', 1), \
                patch('multicore.measure.sample', return_value=v.copy()) as sample:
            self.assertEqual(baseline.depth_sample('closed-83-64', ARMS[2], ([0, 1], [2, 3]))['counts'], 1)
            cell, _, options = sample.call_args.args
            self.assertEqual((cell['conns'], cell['workers'], options.place(1)), (83, 1, ([0], [2, 3])))
            sample.return_value = v | {'client_busiest': .90}
            self.assertEqual(baseline.depth_sample('closed-125-64', ARMS[2], ([0, 1], [2, 3]))['counts'], 0)

    def test_depth_gate_checks_both_widths_and_each_layout_duplicate(self):
        e = Evidence([], SHA, ARMS[3])
        good = dict(counts=1, fewest_of_a_connection=1, client_busiest=.8, client_lag_us=0,
                    max_us=100, p99_us=80, cpu_us=8, per_second=10000, isolated=True)
        for arch, workers, scenes in (('x86_64', 1, baseline.DEPTH_ONE), ('aarch64', 2, baseline.DEPTH)):
            for scene in scenes:
                for host in (1, 2, 3):
                    for rnd in range(5):
                        for arm in baseline.DEPTH_ARMS:
                            e.series(('depth', arch, workers, scene), host, rnd, arm).update(good, busy_workers=workers)
        def status():
            with redirect_stdout(io.StringIO()):
                return dict(judge_artifacts(e)[1])['Depth calibration before paid runs']
        self.assertEqual(status(), PASS)
        for rnd in range(5):
            e.series(('depth', 'x86_64', 1, 'closed-83-64'), 1, rnd, f'{ARMS[3]}@h32')['cpu_us'] = 7
        self.assertEqual(status(), OPEN)

    def test_partial_native_test_log_cannot_pass_delivery(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'environment.txt').write_text(f'{SHA}\nrelease: 1.101.0\nhost: aarch64-unknown-linux-gnu\n')
            log = root / 'candidate-tests-shared.txt'
            partial = 'lookout-delivery 2 timer 900 1000\ntest result: ok.\n'
            log.write_text(partial)
            self.assertFalse(Evidence([root], SHA).wakes)
            log.write_text(partial + 'replacement-candidate tests passed\n')
            self.assertEqual(Evidence([root], SHA).wakes['aarch64', '2', 'timer'], [(900, 1000)])
            self.assertFalse(Evidence([root], SHA, ARMS[3]).wakes)

    def test_small_cpu_loads_require_distinct_arrivals_and_measured_lag(self):
        sample = dict(isolated=True, replies=50000, max_us=200, client_lag_us=8, per_second=5000, near=.8)
        self.assertTrue(small_load_ok(sample, burst=True))
        self.assertFalse(small_load_ok(sample, burst=False))
        self.assertTrue(small_load_ok(sample | {'near': .02}, burst=False))
        self.assertFalse(small_load_ok(sample | {'client_lag_us': None}, burst=True))
        self.assertFalse(small_load_ok(sample | {'per_second': 4500}, burst=True))

    def test_overload_requires_accounting_and_recovery_not_just_a_finished_run(self):
        trial = dict(void=False, recovered_s=2, high={'outcomes': {'busy': 5}})
        clean = dict(trials=[trial | {'factor': f} for f in (1.2, 2, 10)], storm={'void': False},
                     returned=True, storm_complete=True)
        arms = dict(present=clean, tokio=clean, new=clean)
        self.assertEqual(arrival_screen(arms), PASS)
        self.assertEqual(arrival_screen(arms | {'new': clean | {'returned': False}}), MISS)
        self.assertEqual(arrival_screen(arms | {'tokio': clean | {'storm': {'void': True}}}), OPEN)

    def test_overload_census_needs_six_cycles_both_controls_and_this_revision(self):
        body = 8 << 20

        def rows(n, arm, rnd, *, live=0, held=0, cycles=6):
            tags = dict(host=1, protocol='h1', workers=2, n=n, round=rnd, arm=arm, errors=0)
            yield dict(tags, phase='empty', sockets=3)
            for c in range(1, cycles + 1):
                # Freed bodies stay in the allocator from the second drain on, one more on Tokio.
                free = 0 if c == 1 else (3 if arm == 'tokio' else 2) * body
                end = dict(tags, cycle=c, tasks=0, timers=0, charged=0, sockets=3, descriptors=12, accepted=30 * c,
                           closed=30 * c, deadlines=2 * c, refused=(n - 10) * c, heap_bytes=27_496 + (c > 1) * live,
                           client_heap_bytes=38_063, rss_bytes=6_000_000 + free + (c > 3) * held,
                           client_rss_bytes=5_000_000, free_bytes=free)
                yield dict(tags, cycle=c, phase='peak', timers=2, charged=2 * body, tasks=10)
                yield dict(tags, cycle=c, phase='recovery', recovery_seconds=8)
                for phase in ('await-deadlines', 'drained', 'recovered-window', 'recovered-window'):
                    yield dict(tags, cycle=c, phase=phase)
                yield dict(end, phase='cycle-end')

        def verdict(*, revision=SHA, cycles=6, controls=('plant-census-leak', 'plant-foreign-leak'), lacks=None, **leak):
            with TemporaryDirectory() as folder:
                for arch in ('x86_64', 'aarch64'):
                    for host in (1, 2, 3):
                        out = Path(folder) / f'{arch}-{host}'
                        out.mkdir()
                        meta = dict(candidate=revision, present=revision, mode='prototype', layout='shared', smoke=False,
                                    arch=arch, toolchain='1.101.0', rounds=5, server_cpus='0,1', client_cpu='2',
                                    cycles=cycles, host=str(host))
                        (out / 'census-build.json').write_text(json.dumps(meta))
                        (out / 'overload-leak-control.jsonl').write_text(''.join(
                            json.dumps(dict(plant=p, expected_failure='grew')) + '\n' for p in controls))
                        with (out / 'overload.jsonl').open('w') as f:
                            for n in (12, 20, 100):
                                for rnd in range(1, 6):
                                    for arm in ('present', 'tokio', 'candidate'):
                                        for row in rows(n, arm, rnd, cycles=cycles, **(leak if arm == 'candidate' else {})):
                                            row.pop(lacks, None)
                                            print(json.dumps(row | {'host': host}), file=f)
                evidence = Evidence([Path(folder)], SHA)
            evidence.review['overload-replay'] = PASS
            evidence.arrival = {'x86_64': PASS, 'aarch64': PASS}
            output = io.StringIO()
            with redirect_stdout(output):
                status = dict(judge_artifacts(evidence)[1])['7 overload and recovery']
            return status, output.getvalue()

        status, text = verdict()
        self.assertEqual(status, PASS)
        self.assertIn('aarch64 host 3 offered 100: present 16.0/16.0, tokio 24.0/24.0, candidate 16.0/16.0', text)
        self.assertEqual(verdict(live=16 << 10)[0], MISS)
        self.assertEqual(verdict(held=body)[0], MISS)
        for refused in (dict(revision='b' * 64), dict(cycles=2), dict(controls=('plant-census-leak',)),
                        dict(controls=()), dict(lacks='free_bytes')):
            with self.subTest(refused):
                self.assertEqual(verdict(**refused)[0], OPEN)


if __name__ == '__main__':
    unittest.main()
