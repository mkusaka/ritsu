"""Untimed fixtures for the replacement dispatcher, provenance, pairing and soft failures."""
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import shlex
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import baseline
from replacement_dispatch import ARMS as DISPATCH_ARMS, STAGES, plan
from replacement_judge import ARMS, Evidence, MISS, OPEN, PASS, arrival_screen, paired, small_load_ok

SHA = 'a' * 64


class Replacement(unittest.TestCase):
    def test_dispatch_preserves_order_and_one_literal_arm(self):
        output = io.StringIO()
        with redirect_stdout(output):
            for stage in STAGES:
                plan('candidate-ref', SHA, stage)
        commands = [shlex.split(line) for line in output.getvalue().splitlines() if line.startswith('gh ')]
        self.assertTrue(all(c[:3] == ['gh', 'workflow', 'run'] and c[4:6] == ['--ref', 'candidate-ref'] for c in commands))
        self.assertEqual(commands[0][3], 'ci.yml')
        self.assertTrue(all('runtimes=' + DISPATCH_ARMS in c for c in commands if c[3] == 'prototype.yml'))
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
        self.assertNotIn('PROTO_OWN_EVENT_QUEUES=1', baseline.program('server', baseline.CANDIDATE))
        with patch.object(baseline, 'run') as run:
            baseline.build_prototypes((baseline.CANDIDATE,), counters=True, trace=True)
        self.assertIn('proto-candidate,proto-counters,quota-trace', run.call_args.args)
        self.assertIn('--bin', run.call_args.args)

    def test_medians_use_common_rounds_and_choose_controls_only(self):
        limits = dict(p99_us=('<', 1.03, 0))
        hosts = {host: {n: {a: {'p99_us': v} for a, v in zip(ARMS, (100 + host, 200, 102), strict=True)}
                        for n in range(5)} for host in (1, 2, 3)}
        judge = lambda: paired(hosts, ARMS, limits, lambda _: True, best=True)
        verdict, medians, n = judge()
        self.assertEqual((verdict, medians, n), (PASS, {'p99_us': (102, 200, 102)}, 3))
        for row in hosts[1].values():
            row[ARMS[2]]['p99_us'] = 106
        self.assertEqual(judge()[0], MISS)
        del hosts[1][0][ARMS[1]]
        self.assertEqual(judge()[0], OPEN)
        hosts[1][0][ARMS[1]] = {'p99_us': 10}
        hosts[1][1][ARMS[1]] = {'p99_us': 50}
        self.assertEqual(judge()[0], OPEN)  # Reference IQR, not a vote for the candidate.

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


if __name__ == '__main__':
    unittest.main()
