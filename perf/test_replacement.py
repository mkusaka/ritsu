"""Untimed fixtures for the replacement dispatcher, provenance, pairing and soft failures."""
from contextlib import redirect_stdout
import csv
import io
import itertools
import json
from pathlib import Path
import shlex
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import baseline
from defaults import Failure
from protocells import CONTROL_ARMS, quantile
from protocol_controls import screen as protocol_control_screen
from replacement_atomic import ARM_RUST, NAME as ATOMIC_RECEIPT, X64_RUST
from replacement_dispatch import ARMS as DISPATCH_ARMS, SINGLE_ARMS, STAGES, plan
from replacement_judge import ARMS, Evidence, MISS, OPEN, PASS, arrival_screen, confirmation_help, judge as judge_artifacts, main, paired, screened, single_votes, small_load_ok
from replacement_power import DepthControls, Recorded, resample
from replacement_repeats import rescreen
from replacement_restarts import MIN_ROUNDS, RESTART_ROUNDS, WINDOW_MS, power as restart_power
from swap_checks import help_waits

SHA = 'a' * 64


def atomic_fixture(out, arms, *, version=ARM_RUST, channel=ARM_RUST, revision=SHA, arch='aarch64'):
    compiler = f'release: {version}\nhost: {arch}-unknown-linux-gnu\n'
    (out / 'environment.txt').write_text(f'{revision}\n{compiler}')
    if arch == 'aarch64':
        (out / ATOMIC_RECEIPT).write_text(json.dumps(dict(revision=revision, channel=channel, rustc=compiler,
            arms={arm: dict(sha256='b' * 64, mode='on') for arm in arms})))


class Replacement(unittest.TestCase):
    def test_protocol_controls_keep_both_validity_limits_and_detect_plants(self):
        metric = dict(valid='1', errors='0', requests='100', client_cpu='.9', lag99_ns='100000',
                      cpu_ns_per_request='1', p99_ns='1', rps='1', upload_Bps='1', download_Bps='1')
        hosts = {h: {r: {a: metric.copy() for a in CONTROL_ARMS} for r in range(10)} for h in range(3)}
        equal, plants, rounds, _ = protocol_control_screen(hosts, 'upload', 3)
        self.assertEqual((equal, set(plants.values()), rounds), (PASS, {MISS}, [10, 10, 10]))
        for r in range(3):
            hosts[0][r]['tokio']['client_cpu'] = '.90001'
        self.assertEqual(protocol_control_screen(hosts, 'upload', 3)[0], OPEN)
        for r in range(3):
            hosts[0][r]['tokio'].update(client_cpu='.9', lag99_ns='100001')
        self.assertEqual(protocol_control_screen(hosts, 'upload', 3)[0], OPEN)
        self.assertEqual(quantile(list(range(1, 201)), 990), 198)

    def test_dispatch_preserves_order_and_keeps_own_queues_to_the_paid_cells(self):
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
        self.assertTrue({'runner=github-arm64', 'workers=1', 'only=closed-(83|125)-64'}.issubset(depth[1]))
        confirm = [c for c in commands if 'runtimes=' + ','.join(baseline.CONFIRMATION_ARMS) in c]
        self.assertEqual(len(confirm), 2)
        self.assertTrue(all('rounds=10' in c and 'hosts=[1,2,3,4,5,6,7,8,9,10]' in c for c in depth))
        self.assertTrue(all('rounds=8' in c and c.index('groups=["any"]') > 0 for c in confirm))
        singles = [c for c in commands if 'runtimes=' + SINGLE_ARMS in c]
        self.assertEqual(len(singles), 3)
        stable = [c for c in singles if 'arm_stable_confirmation=true' in c]
        self.assertEqual(len(stable), 1)
        self.assertTrue({'runner=github-arm64', 'hosts=[1]'}.issubset(stable[0]))
        free = [c for c in commands if c[3] == 'prototype.yml' and c not in depth + confirm + singles]
        quota = 'groups=["quota"]'
        self.assertTrue(all(f'runtimes={DISPATCH_ARMS}' + f',{baseline.REPEAT}' * (quota in c) in c for c in free))
        owned = [c for c in commands if 'owned' in ' '.join(c)]
        self.assertTrue(owned and all(c[3] == 'multicore.yml' and 'candidate_layout=owned' in c for c in owned))
        self.assertEqual({w for c in owned for w in c if w.startswith('work=')}, {'work=rehearse', 'work=set'})
        self.assertFalse(any('machines=arm64' in c or 'machines=both' in c for c in commands))
        stages = {}
        for stage in ('stage1', 'stage2'):
            with redirect_stdout(io.StringIO()) as text:
                plan('candidate-ref', SHA, stage)
            stages[stage] = [shlex.split(line) for line in text.getvalue().splitlines() if line.startswith('gh ')]
        def sizes(stage, field):
            found = [next(w for w in c if w.startswith('hosts=')) for c in stages[stage] if field in c and 'rounds=10' in c]
            return [len(json.loads(w.removeprefix('hosts='))) for w in found]
        self.assertEqual([len(stages['stage1']), sizes('stage1', 'groups=["any"]')], [7, [10] * 6 + [1]])
        self.assertEqual(sizes('stage2', 'only=tail-busy'), [25] * 2)
        for field in ('only=burst-after-rest', 'groups=["quota"]', 'protocol_work=protocol'):
            self.assertEqual(sizes('stage2', field), [15] * 2)
        smoke = next(i for i, c in enumerate(commands) if 'protocol_work=smoke' in c)
        protocol = next(i for i, c in enumerate(commands) if 'protocol_work=protocol' in c)
        paid = next(i for i, c in enumerate(commands) if 'work=set' in c)
        self.assertLess(smoke, protocol)
        self.assertLess(protocol, paid)
        self.assertTrue(all('only=single-5000(-64)?' in c for c in singles))
        self.assertTrue(any('only=burst-5000(-64)?' in c for c in commands))
        self.assertIn('seconds=9000', next(c for c in commands[paid:] if c[3] == 'core-soak.yml'))
        self.assertTrue(all('protocol_candidate=' + SHA in c for c in commands if 'protocol_prototype=true' in c))

    def test_control_replay_detects_a_uniform_plant_without_hiding_it_as_instability(self):
        result = rescreen([([100] * 10, [100] * 10)], 1.10, screens=20)
        self.assertEqual((result['equal_pass'], result['all_loss_miss'], result['open'], result['plant']), (20, 20, 0, 0))

    def test_top_up_never_reuses_slots_or_goes_past_twenty(self):
        for start, votes, expected in ((11, (7, 8), 'hosts=[11]'), (20, (0, 0), 'hosts=[20]'),
                                       (21, (0, 8), '# No more hosts'), (11, (9, 10), '# No more hosts'),
                                       (12, (9, 8), 'only=single-5000-64 -f hosts=[12]')):
            with redirect_stdout(io.StringIO()) as output:
                plan('candidate-ref', SHA, 'stage1', top_up=('ubuntu-24.04', start, *votes))
            self.assertIn(expected, output.getvalue().replace("'", ''))
            self.assertEqual(output.getvalue().count('gh workflow'), not expected.startswith('#'))

    def test_exact_candidate_build_and_trace(self):
        with patch.object(baseline, 'run') as run:
            baseline.build_prototypes((*ARMS, baseline.SHARDS))
            features = [c.args[c.args.index('--features') + 1] for c in run.call_args_list]
        self.assertEqual(features, ['proto-candidate', 'proto-shards'])
        for arm, layout in baseline.CANDIDATES.items():
            self.assertEqual(baseline.built(arm), baseline.built(baseline.CANDIDATE))
            self.assertIn(f'PROTO_CANDIDATE_LAYOUT={layout}', baseline.program('server', arm))
            self.assertNotIn('PROTO_OWN_EVENT_QUEUES=1', baseline.program('server', arm))
        for arm in ('ritsu', baseline.CANDIDATE):
            self.assertEqual(baseline.program('server', arm), baseline.program('server', f'{arm}@again'))
            self.assertEqual(baseline.placed(arm, [0, 1]), baseline.placed(f'{arm}@again', [0, 1]))
        with patch.object(baseline, 'run') as run:
            baseline.build_prototypes((baseline.CANDIDATE,), counters=True, trace=True)
        self.assertIn('proto-candidate,proto-counters,quota-trace', run.call_args.args)
        self.assertIn('--bin', run.call_args.args)

    def test_confirmation_predecessor_builds_the_current_fixture(self):
        commit = baseline.CONFIRMATION_BASE
        with TemporaryDirectory() as folder:
            home = Path(folder)
            fixture = home / 'target' / 'at' / commit / 'perf' / 'baseline' / 'src'

            def archive(args, **kwargs):
                if args[:2] == ['git', 'archive']:
                    return baseline.subprocess.CompletedProcess(args, 0, stdout=args[2].encode())
                fixture.mkdir(parents=True, exist_ok=True)
                name = 'current.rs' if kwargs['input'] == b'HEAD' else 'obsolete.rs'
                (fixture / name).touch()

            with patch.object(baseline, 'HOME', home), patch.object(baseline, 'run') as run, \
                    patch.object(baseline.subprocess, 'run', side_effect=archive):
                baseline.build_prototypes((f'{baseline.CANDIDATE}+{commit}',))
            self.assertEqual([p.name for p in fixture.iterdir()], ['current.rs'])
            self.assertEqual(run.call_args.kwargs['cwd'], fixture.parent)
            self.assertIn('perf/baseline/Cargo.lock', run.call_args_list[0].args)
            self.assertEqual(run.call_args_list[1].args[-3:], ('HEAD', '--', 'perf/baseline/src'))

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

    def test_free_hosts_are_judged_by_the_median_against_each_control(self):
        limits = dict(cpu_us=('<', 1.03, 0), per_second=('>', .98, 0))
        arms = (*ARMS[:3], 'again')

        def verdict(hosts, *, count=10, again=1, both=True, rounds=10):
            data = {}
            for host, (speed, tokio, cpu, rate) in enumerate(hosts):  # Costs as ratios to present.
                data[host] = {n: {a: dict(cpu_us=speed * c * (1 + n / 100), per_second=1000 / speed * r)
                                  for a, c, r in zip(arms, (1, tokio, cpu, cpu * again), (1, 1, rate, rate), strict=True)}
                              for n in range(rounds)}
            return screened(data, arms[:3], limits, lambda _: True, count=count, both=both, again='again')[0]

        equal = [(10 * (1 + n % 3), 1, 1.02, .985) for n in range(10)]
        self.assertEqual(verdict(equal), PASS)  # The hosts differ threefold, the runtimes do not.
        self.assertEqual(verdict([*equal[:9], (10, 1, 1.5, .5)]), PASS)  # Reported, not decided by one host.
        self.assertEqual(verdict([(10, 1, 1.04, 1)] * 6 + equal[:4]), MISS)
        self.assertEqual(verdict([(10, 1, 1, .97)] * 6 + equal[:4]), MISS)
        slow_tokio = [(10, .98, 1.02, 1)] * 10  # 1.04 of Tokio alone.
        self.assertEqual((verdict(slow_tokio), verdict(slow_tokio, both=False)), (MISS, PASS))
        # Each control is a comparison of its own, so noise that makes either one cheap on half of the hosts is no loss.
        self.assertEqual(verdict([(10, 1.05, 1.02, 1), (10, .98, 1.0, 1)] * 5), PASS)
        self.assertEqual((verdict(equal[:9]), verdict(equal[:8])), (PASS, OPEN))
        self.assertEqual((verdict(equal, rounds=8), verdict(equal, rounds=7)), (PASS, OPEN))
        self.assertEqual(verdict(equal, count=15), OPEN)
        self.assertEqual(verdict(equal, again=1.04), OPEN)

    def test_only_the_arms_of_a_comparison_can_void_it(self):
        limits, arms = dict(p99_us=('<', 1.1, 0)), (*ARMS[:3], baseline.REPEAT)

        def verdict(*, again=1, broken=None, mine=1, both=False):
            data = {h: {n: {a: dict(p99_us=v, ok=a != broken or n > 2) for a, v in zip(arms, (10, 20, 10 * mine, 10 * again), strict=True)}
                        for n in range(10)} for h in range(15)}
            return screened(data, arms[:3], limits, lambda r: r['ok'], count=15, both=both, repeat=arms[3])[0]

        self.assertEqual([verdict(broken=a) for a in (None, *arms)], [PASS, OPEN, PASS, OPEN, OPEN])
        self.assertEqual(verdict(broken=arms[1], both=True), OPEN)
        self.assertEqual([verdict(again=r) for r in (1.09, 1.11, .92, .9)], [PASS, OPEN, PASS, OPEN])
        self.assertEqual((verdict(mine=1.11), verdict(mine=1.11, broken=arms[1])), (MISS, MISS))

    def test_the_power_script_takes_every_cell_of_the_judge(self):
        evidence = Recorded([], SHA)
        evidence.lines = []
        with redirect_stdout(io.StringIO()):
            judge_artifacts(evidence)
        self.assertEqual(evidence.lines, [])

    def test_help_needs_its_own_limit_and_the_planted_loss(self):
        def text(wait_us, *, blocks=200, lost=0, throttled=0):
            return f'{wait_us * 1000} {throttled} {wait_us // 100}\n' * (blocks - lost) + f'{lost} 100000 10000000000 {throttled * blocks}\n'

        row = help_waits(text(50000, throttled=48000), 200)
        self.assertEqual((row['p99_us'], row['held_p99_us'], row['free_p99_us'], row['per_second']), (50000, 2000, 0, 10000))
        self.assertEqual(help_waits(text(2000, lost=1), 200), dict(lost=1))
        with self.assertRaises(Failure):
            help_waits(text(2000), 201)
        key = ('quota', 'aarch64', 2, 'help-one-cpu')

        def verdict(mine, *, plant=50000, lost=0, scene=key):
            e = Evidence([], SHA)
            for host in range(15):
                for rnd in range(10):
                    for arm in ('ritsu', baseline.REPEAT, 'tokio', baseline.CANDIDATE):
                        ours = arm == baseline.CANDIDATE
                        row = help_waits(text(mine if ours else 50000), 200) | dict(cpu_us=100, isolated=True)
                        e.samples[scene][host][rnd][arm] = row | (dict(plant_held_us=plant, lost=lost) if ours else {})
            with redirect_stdout(io.StringIO()):
                return e.help(scene)

        self.assertEqual([verdict(us) for us in (2100, 3100, 50000)], [PASS, MISS, MISS])  # The last is as good as the present core.
        self.assertEqual((verdict(2100, plant=2100), verdict(2100, lost=1)), (OPEN, MISS))
        self.assertEqual(verdict(2100, scene=(*key[:3], 'help-half-cpu')), OPEN)  # It was never throttled.

    def test_recorded_rounds_pass_when_equal_and_fail_with_a_planted_loss(self):
        cells = {}
        with (Path(__file__).parent / 'replacement-rounds.csv').open(newline='') as f:
            for row in csv.DictReader(f):
                values = {m: float(row[m]) for m in ('cpu_us', 'p99_us', 'per_second')}
                cells.setdefault(row['scenario'], {}).setdefault(row['host'], {}).setdefault(row['round'], {})[row['arm']] = values
        self.assertEqual(len(cells), 6)
        equal = 1
        for scene, hosts in cells.items():
            rounds = [[{a: r[a] for a in ARMS[:3]} for r in host.values()] for host in hosts.values()]
            metrics = {'cpu_us': ('<', 1.03, 0)}
            if scene.startswith('closed'):
                metrics |= {'p99_us': ('<', 1.03, 0), 'per_second': ('>', .98, 0)}
            share = lambda loss: resample(scene, rounds, metrics, count=10, both=True, screens=300, loss=loss)[0]
            with self.subTest(scene):
                passed = share(0)
                self.assertGreaterEqual(passed, .95)
                self.assertLessEqual(share(.05), .05)
                equal *= passed
            if scene.startswith('single'):
                with self.subTest(scene, metric='p99_us'):
                    share = lambda loss: resample(scene, rounds, {'p99_us': ('<', 1.1, 0)}, count=10, both=False, screens=300, loss=loss)[0]
                    self.assertGreaterEqual(share(0), .95)
                    self.assertLessEqual(share(.25), .05)
        self.assertGreaterEqual(equal, .9)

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

    def test_control_only_protocol_artifact_is_not_merged_with_timing(self):
        with TemporaryDirectory() as folder:
            out = Path(folder)
            (out / 'protocol-cells.csv').write_text('protocol,cell,load,host,round,arm\nh1,64,paced,1,1,present\n')
            meta = dict(present=SHA, candidate=SHA, mode='prototype', layout='shared',
                        arch='x86_64', toolchain='1.101.0', server_cpus='0', client_cpu='1',
                        workers=1, host=1, rounds=10)
            receipt = out / 'protocol-build.json'
            receipt.write_text(json.dumps(meta))
            self.assertTrue(Evidence([out], SHA).samples)
            receipt.write_text(json.dumps(meta | dict(calibration=True)))
            self.assertFalse(Evidence([out], SHA).samples)

    def test_csv_to_cli_validates_cpu_on_each_host(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)

            def artifact(arch, host, *, cpu=10, lag=8, isolated=True, p99=100, single='single-5000'):
                out = root / f'{arch}-{host}'
                out.mkdir(exist_ok=True)
                atomic_fixture(out, [f'server/{arm}' for arm in ARMS], arch=arch,
                               version=ARM_RUST if arch == 'aarch64' else X64_RUST)
                meta = dict(group='any', host=str(host), workers='2', rounds='10', window='10000',
                            runtimes=','.join(ARMS), only='(burst|single)-5000(-64)?')
                (out / 'baseline-build.json').write_text(json.dumps(meta))
                (out / 'placement.json').write_text(json.dumps(dict(physical_disjoint=isolated)))
                with (out / 'any.csv').open('w', newline='') as f:
                    w = csv.writer(f)
                    w.writerow(('scenario', 'runtime', 'round', 'metric', 'value'))
                    for case in ('burst-5000', 'burst-5000-64', 'single-5000', 'single-5000-64'):
                        for rnd in range(10):
                            for arm in ARMS:
                                row = dict(cpu_us=cpu if arm == ARMS[3] else 10, replies=50000, per_second=5000,
                                           p99_us=p99 if arm == ARMS[2] and case == single else 100,
                                           max_us=900, client_lag_us=lag if arm == ARMS[3] else 8,
                                           near=.8 if case.startswith('burst') else .02)
                                w.writerows((case, arm, rnd, k, v) for k, v in row.items())

            def verdict(shared, owned):
                output = io.StringIO()
                with patch('sys.argv', ['replacement_judge.py', '--revision', SHA, folder]), redirect_stdout(output):
                    # Other screens are missing on both layouts.
                    self.assertEqual(main(), 2)
                rows = [line for line in output.getvalue().splitlines() if line.startswith('| ') and line[2].isdigit()]
                self.assertEqual(len(rows), 18)
                self.assertEqual(rows[1], f'| 2 CPU/reply, bursts and single arrivals | {shared} | {owned} |')
                self.assertIn('| Stage 1 p99 of single arrivals | no verdict |', output.getvalue())

            for arch in ('x86_64', 'aarch64'):
                for host in range(1, 11):
                    artifact(arch, host)
            verdict(PASS, PASS)  # Values from DictReader are strings.
            for host in range(1, 11):
                artifact('aarch64', host)
            for host in range(1, 7):
                artifact('aarch64', host, cpu=11)
            verdict(PASS, MISS)
            for host in (1, 2):
                artifact('aarch64', host, cpu=11, lag=101)
            verdict(PASS, OPEN)
            for host in (1, 2):
                artifact('aarch64', host, cpu=1, isolated=False)
            verdict(OPEN, OPEN)

    def test_single_p99_plants_and_cpu_do_not_share_the_vote_filter(self):
        arm = baseline.CANDIDATE
        arms = ('ritsu', baseline.REPEAT, arm, f'{arm}@again')
        key = ('any', 'x86_64', 2, 'single-5000-64')

        def hosts(values):
            return {h: {n: {a: dict(isolated=True, replies=50000, max_us=900, client_lag_us=10, near=.02,
                                    per_second=5000, p99_us=v, cpu_us=13 if a == arm and h == 10 else 10)
                            for a, v in zip(arms, vs, strict=True)} for n in range(10)}
                    for h, vs in enumerate(values, 1)}

        same = (100, 100, 100, 100)
        loss = (100, 100, 115, 115)
        for planted, expected in (([same] * 9, PASS), ([(100, 100, 110, 110)] * 9, PASS),
                                  ([(100, 100, 111, 111)] * 9, MISS), ([loss] * 9, MISS),
                                  ([same] * 18 + [(100, 112, 100, 100)] * 2 + [same], OPEN),
                                  ([same] * 8 + [(100, 112, 100, 100)] * 12, OPEN),
                                  ([same] * 9 + [(100, 125, 115, 143.75)], PASS)):
            self.assertEqual(single_votes(hosts(planted), arm)[0], expected)
        self.assertEqual(single_votes(hosts([(100, 110, 110, 100)] * 9), arm)[0], PASS)
        self.assertEqual(single_votes(hosts([(90, 100, 100, 100)] * 9), arm)[0], OPEN)
        e = Evidence([], SHA, single_slots={key: 11})
        e.samples[key] = hosts([same] * 9 + [(100, 125, 115, 143.75)])
        e.single_models[key][10] = 'Test CPU'
        with redirect_stdout(io.StringIO()) as report:
            self.assertEqual(e.single_p99(key), OPEN)  # A voting pass alone does not clear this CPU.
        self.assertIn('host 10 (Test CPU)', report.getvalue())
        self.assertIn('host 11 (no CPU model receipt)', report.getvalue())
        self.assertIn('present / candidate duplicate disagrees', report.getvalue())
        _, _, cpu = screened(e.samples[key], e.arms, dict(cpu_us=('<', 1.03, 0)), lambda _: True, count=10)
        self.assertEqual(cpu[0][10]['cpu_us'], 1.3)
        with TemporaryDirectory() as folder:
            out = Path(folder)
            (out / 'environment.txt').write_text(f'{SHA}\nrelease: 1.101.0\nhost: x86_64-unknown-linux-gnu\nModel name: Test CPU\n')
            (out / 'baseline-build.json').write_text(json.dumps(dict(group='any', workers=2, rounds=10,
                window=10000, runtimes=SINGLE_ARMS, only=key[3], host=10)))
            (out / 'placement.json').write_text('{"physical_disjoint": true}')
            with (out / 'any.csv').open('w', newline='') as file:
                w = csv.writer(file)
                w.writerow(('scenario', 'runtime', 'round', 'metric', 'value'))
                w.writerows((key[3], a, n, k, v) for n, row in e.samples[key][10].items()
                              for a, values in row.items() for k, v in values.items() if k != 'isolated')
            read = Evidence([out], SHA)
            self.assertEqual(read.single_models[key], {10: 'Test CPU'})
            self.assertEqual(single_votes(read.samples[key], arm)[1][10][:2], ((100, 125, 115, 143.75), 10))
            (out / 'baseline-build.json').write_text(json.dumps(dict(group='any', workers=2, rounds=RESTART_ROUNDS,
                window=WINDOW_MS, runtimes=','.join(arms), only=key[3], host=10)))
            read = Evidence([out], SHA)
            restart = ('restart', *key[1:])
            self.assertEqual(read.restart_models[restart], {10: 'Test CPU'})
            self.assertIn(arm, read.samples[restart][10][0])
            self.assertNotIn(key, read.samples)  # Restart windows cannot qualify the primary screen.
            (out / 'any.csv').unlink()
            self.assertEqual(Evidence([out], SHA).restart_models[restart], {10: 'Test CPU'})

    def test_nonvoter_restart_confirmation_plants_both_losses(self):
        key = ('any', 'x86_64', 2, 'single-5000-64')
        e = Evidence([], SHA)
        arms = e.restart_arms()
        def row(p99):
            return dict(isolated=True, replies=10000, max_us=900, client_lag_us=10, near=.02,
                        per_second=5000, p99_us=p99)

        e.samples[key] = {h: {n: {arm: row(125 if h == 10 and arm == baseline.REPEAT else 100) for arm in arms}
                              for n in range(10)} for h in range(1, 11)}
        e.single_models[key][10] = 'Excluded CPU'
        restart = ('restart', *key[1:])
        for count, median_loss, slow_loss, control_disagrees, expected in (
                (2, False, False, False, OPEN), (3, False, False, False, PASS),
                (3, True, False, False, MISS), (3, False, True, False, MISS), (3, False, False, True, PASS)):
            e.restart_models[restart] = {h: 'Excluded CPU' for h in range(count)}
            e.samples[restart] = {
                h: {n: {a: row(330 if n < (28 if i >= 2 and slow_loss else 14) else
                              115 if i >= 2 and median_loss else 120 if i == 1 and control_disagrees else 100)
                        for i, a in enumerate(arms)} for n in range(MIN_ROUNDS)} for h in range(count)}
            with redirect_stdout(io.StringIO()) as text:
                self.assertEqual(e.single_p99(key), expected)
            if control_disagrees:
                self.assertIn('Excluded CPU unresolved; integrator must take it to the owner', text.getvalue())
        with redirect_stdout(io.StringIO()) as text:
            plan('candidate-ref', SHA, 'stage1', restarts=('ubuntu-24.04', 4, key[3]))
        self.assertIn(f'-f rounds={RESTART_ROUNDS} -f window={WINDOW_MS}', text.getvalue())
        self.assertIn('hosts=[4,5,6]', text.getvalue())
        stats = restart_power(n=MIN_ROUNDS, screens=120, baseline=.02)
        self.assertGreaterEqual(stats['median', 'detected'], 108)
        self.assertGreaterEqual(stats['slow share', 'detected'], 108)

    def test_shutdown_has_an_absolute_limit(self):
        key = ('swap', 'aarch64', 8, 'lifecycle')
        for ours, rounds, expected in ((1000, 5, PASS), (1001, 5, MISS), (1001, 4, OPEN)):
            row = lambda us: dict(cycles='100', start_p99_us='90', start_max_us='99', shutdown_p99_us=str(us), shutdown_max_us='5000')
            e = Evidence([], SHA)
            e.samples[key] = {h: {n: {a: row(ours if a == ARMS[2] else 40) for a in ARMS} for n in range(rounds)} for h in '123'}
            with self.subTest(ours=ours, rounds=rounds), redirect_stdout(io.StringIO()):
                self.assertEqual(e.lifecycle(key), expected)

    def test_confirmation_uses_exact_controls_and_both_series_limits(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            scene = 'blocked-worker-series'
            def artifact(arch, host, *, ours=1500, fixed=800, isolated=True, attributed=True, exact=True):
                out = root / f'{arch}-{host}'
                out.mkdir(exist_ok=True)
                arms = ','.join(baseline.CONFIRMATION_ARMS)
                if not exact:
                    arms = arms.replace(baseline.CONFIRMATION_BASE, 'b' * 64)
                atomic_fixture(out, [f'{kind}/{arm}' for kind in ('server', 'probe') for arm in arms.split(',')], arch=arch,
                               version=ARM_RUST if arch == 'aarch64' else X64_RUST)
                meta = dict(group='any', host=host, workers=2, rounds=8, window=10000,
                            runtimes=arms, only=baseline.CONFIRMATION_CELLS)
                (out / 'baseline-build.json').write_text(json.dumps(meta))
                (out / 'placement.json').write_text(json.dumps(dict(physical_disjoint=isolated)))
                with (out / 'any.csv').open('w', newline='') as f:
                    w = csv.writer(f)
                    w.writerow(('scenario', 'runtime', 'round', 'metric', 'value'))
                    for rnd in range(3):
                        for arm in baseline.CONFIRMATION_ARMS:
                            patrol = arm == baseline.CONFIRMATION_FIXED
                            p99 = fixed if patrol else ours if arm == ARMS[2] else 1200
                            row = dict(p50_us=100, p99_us=p99, p999_us=2600)
                            if rnd == 0 and (attributed or arm != ARMS[2]):
                                row.update(patrol_fraction=int(patrol), call_fraction=int(not patrol))
                            w.writerows((scene, arm, rnd, k, v) for k, v in row.items())
            def status(arm=ARMS[2]):
                with redirect_stdout(io.StringIO()):
                    return confirmation_help(Evidence([root], SHA, arm), scene)
            for arch in ('x86_64', 'aarch64'):
                for host in (1, 2, 3):
                    artifact(arch, host)
            self.assertEqual(status(), PASS)
            artifact('aarch64', 1, ours=1501)
            self.assertEqual((status(ARMS[3]), status()), (OPEN, MISS))
            artifact('aarch64', 1, fixed=700)
            self.assertEqual(status(), MISS)  # Within 1.5 ms, but over twice fixed.
            artifact('aarch64', 1, ours=1501, isolated=False)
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
            baseline.depth_sample('closed-125-64', 'trial@w1', ([0, 1], [2, 3]), server_command=['custom', 'proto'])
            self.assertEqual(sample.call_args.kwargs['server_command'], ['custom', 'proto'])
            sample.return_value = v | {'client_busiest': .90}
            self.assertEqual(baseline.depth_sample('closed-125-64', ARMS[2], ([0, 1], [2, 3]))['counts'], 0)

    def test_depth_gate_checks_both_architectures_and_the_duplicate(self):
        e = Evidence([], SHA)
        good = dict(counts=1, fewest_of_a_connection=1, client_busiest=.8, client_lag_us=0,
                    max_us=100, p99_us=80, cpu_us=8, per_second=10000, isolated=True)
        for arch, scene in itertools.product(('x86_64', 'aarch64'), baseline.DEPTH_ONE):
            for host, rnd, arm in itertools.product(range(10), range(10), baseline.DEPTH_ARMS):
                e.series(('depth', arch, 1, scene), host, rnd, arm).update(good, busy_workers=1)
        def status():
            with redirect_stdout(io.StringIO()):
                return dict(judge_artifacts(e)[1])['Depth calibration before paid runs']
        self.assertEqual(status(), PASS)
        for host, rnd in itertools.product(range(6), range(10)):
            e.series(('depth', 'x86_64', 1, 'closed-83-64'), host, rnd, f'{ARMS[2]}@h32')['cpu_us'] = 7
        self.assertEqual(status(), OPEN)

    def test_depth_power_needs_three_control_hosts_and_eight_common_rounds(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            for h in (1, 2, 3):
                out = root / str(h)
                out.mkdir()
                atomic_fixture(out, [f'server/{arm}' for arm in baseline.DEPTH_CONTROLS])
                meta = dict(group='any', host=h, workers=1, rounds=10, window=10000, only='closed-(83|125)-64',
                            runtimes=','.join(baseline.DEPTH_CONTROLS))
                (out / 'baseline-build.json').write_text(json.dumps(meta))
                placement = dict(server=[0], client=[2, 3], physical_disjoint=True)
                (out / 'placement.json').write_text(json.dumps(placement))
                with (out / 'any.csv').open('w', newline='') as f:
                    w = csv.writer(f)
                    w.writerow(('scenario', 'runtime', 'round', 'metric', 'value'))
                    for scene, rnd, arm in itertools.product(baseline.DEPTH_ONE, range(8), baseline.DEPTH_CONTROLS):
                        row = dict(counts=1, fewest_of_a_connection=1, client_busiest=.89, client_lag_us=0,
                                   max_us=100, p99_us=80, cpu_us=8, per_second=10000, busy_workers=.90)
                        w.writerows((scene, arm, rnd, k, v) for k, v in row.items())
            self.assertFalse(Evidence([root], SHA).samples)
            with patch('replacement_power.resample', return_value=(1, {})) as power, redirect_stdout(io.StringIO()):
                self.assertEqual(DepthControls([root], SHA).report(), 0)
                self.assertEqual(power.call_count, 2)
                self.assertEqual(tuple(power.call_args.args[1][0][0]), baseline.DEPTH_CONTROLS)
                f = root / '3' / 'any.csv'
                f.write_text(f.read_text().replace('closed-83-64,tokio,0,client_busiest,0.89',
                                                   'closed-83-64,tokio,0,client_busiest,0.90'))
                self.assertEqual(DepthControls([root], SHA).report(), 2)

    def test_partial_native_test_log_cannot_pass_delivery(self):
        with TemporaryDirectory() as folder:
            root = Path(folder)
            (root / 'environment.txt').write_text(f'{SHA}\nrelease: {ARM_RUST}\nhost: aarch64-unknown-linux-gnu\n')
            log = root / 'candidate-tests-shared.txt'
            partial = 'lookout-delivery 2 timer 900 1000\ntest result: ok.\n'
            log.write_text(partial)
            self.assertFalse(Evidence([root], SHA).wakes)
            log.write_text(partial + 'replacement-candidate tests passed\n')
            self.assertEqual(Evidence([root], SHA).wakes['aarch64', '2', 'timer'], [(900, 1000)])
            self.assertFalse(Evidence([root], SHA, ARMS[3]).wakes)

    def test_arm_atomic_receipts_gate_pinned_votes_and_keep_stable_separate(self):
        with TemporaryDirectory() as folder:
            out = Path(folder)
            arms = SINGLE_ARMS.split(',')
            names = [f'server/{arm}' for arm in arms]
            meta = dict(group='any', host=1, workers=2, rounds=10, window=10000, runtimes=SINGLE_ARMS,
                        only='single-5000(-64)?')
            (out / 'baseline-build.json').write_text(json.dumps(meta))
            (out / 'placement.json').write_text(json.dumps(dict(physical_disjoint=True)))
            samples = out / 'any.csv'
            with samples.open('w', newline='') as f:
                w = csv.writer(f)
                w.writerow(('scenario', 'runtime', 'round', 'metric', 'value'))
                for scene, arm, rnd in itertools.product(baseline.SINGLE_CELLS, arms, range(10)):
                    metrics = dict(replies=50000, per_second=5000, p99_us=100, max_us=900, client_lag_us=8, near=.02)
                    w.writerows((scene, arm, rnd, name, value) for name, value in metrics.items())
            atomic_fixture(out, names)
            pinned = Evidence([out], SHA)
            self.assertTrue(pinned.samples)
            self.assertFalse(pinned.stable_confirmation)
            receipt = out / ATOMIC_RECEIPT
            good = receipt.read_text()
            for changed in ('unknown', 'off', 'missing'):
                data = json.loads(good)
                if changed == 'missing':
                    del data['arms'][names[-1]]
                else:
                    data['arms'][names[-1]]['mode'] = changed
                receipt.write_text(json.dumps(data))
                self.assertFalse(Evidence([out], SHA).samples, changed)
            receipt.write_text('[]')
            self.assertFalse(Evidence([out], SHA).samples)
            receipt.unlink()
            self.assertFalse(Evidence([out], SHA).samples)
            atomic_fixture(out, names, version=X64_RUST)
            self.assertFalse(Evidence([out], SHA).samples)
            atomic_fixture(out, names, version=X64_RUST, channel='stable')
            stable = Evidence([out], SHA)
            self.assertTrue(stable.stable_confirmation)
            self.assertFalse(stable.samples)
            samples.write_text('\n'.join(samples.read_text().splitlines()[:-18]) + '\n')
            self.assertFalse(Evidence([out], SHA).stable_confirmation)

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
                        toolchain = ARM_RUST if arch == 'aarch64' else X64_RUST
                        atomic_fixture(out, ('present', 'tokio', 'candidate'), arch=arch, version=toolchain, revision=revision)
                        meta = dict(candidate=revision, present=revision, mode='prototype', layout='shared', smoke=False,
                                    arch=arch, toolchain=toolchain, rounds=5, server_cpus='0,1', client_cpu='2',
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
