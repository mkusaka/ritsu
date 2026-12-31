"""Dry-run the quota cells and the help, light and two-CPU guards."""
from collections import Counter
from contextlib import redirect_stdout
from io import StringIO
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import baseline as bench
from few_cpus import replay

ARMS = ('ritsu', 'tokio', 'proto-lazy', bench.SHARDS, bench.FEW, bench.FEW_SHARDS)


class Trial(unittest.TestCase):
    def test_build_and_attribution(self):
        with patch.object(bench, 'run') as run:
            bench.build_prototypes(ARMS)
            features = [call.args[call.args.index('--features') + 1] for call in run.call_args_list]
            self.assertEqual(features, ['proto-lazy', 'proto-shards', 'proto-lazy,ritsu-core-proto/few-cpus',
                                        'proto-shards,ritsu-core-proto/few-cpus'])
            for arm in ARMS[-2:]:
                shards = arm == bench.FEW_SHARDS
                self.assertEqual('PROTO_OWN_EVENT_QUEUES=1' in bench.program('server', arm), shards)
                run.return_value = '1,2,3,0,500' if shards else '1,2,3,500,0'
                bench.rescue_probe('blocked-worker-first', arm + '@c1', [0, 1], True)
                self.assertEqual(run.call_args.args[:3], ('taskset', '-c', '0'))

    def test_dispatch(self):
        with TemporaryDirectory() as folder, patch.dict(os.environ, BASELINE_SERVER_CGROUP=folder), \
                patch.object(bench, 'run'), patch.object(bench, 'processors', return_value=([0, 1], [2, 3])), \
                patch('swap_checks.burst', return_value={'replies': 1}) as smoke, \
                patch('swap_checks.help_sample', return_value={'checked': 1}) as short, \
                patch.object(bench, 'socket_sample', return_value={'checked': 1}) as socket, \
                patch.object(bench, 'rescue_probe', return_value={'checked': 1}) as help_probe:
            path = Path(folder)
            (path / 'cpu.max').write_text('50000 100000')
            opts = SimpleNamespace(group='quota', runtimes=ARMS, only='.*', rounds=5, host=1, out=path, window=10000)
            self.assertFalse(bench.measure(opts))
            helped = Counter()
            for call in short.call_args_list:
                probe, plant, cpus, workers, blocks, raw, quota, work = call.args
                self.assertEqual((cpus, workers, blocks), ([0], 2, 200))
                self.assertEqual('PROTO_WATCH_US=0' in (plant or ()), 'proto' in probe)
                helped[raw.name[:raw.name.index('-proto' if 'proto' in probe else f'-{probe[-1]}')], quota, work] += 1
            self.assertEqual(helped, Counter(dict.fromkeys((
                ('help-one-cpu', None, 'help'), ('help-half-cpu', path, 'help'), ('help-one-cpu-bare', None, 'help-bare')), 5 * len(ARMS))))
            self.assertEqual(smoke.call_count, len(ARMS))
            cells = Counter()
            for call in socket.call_args_list:
                case, arm, cpus, *quota = call.args
                two = case[0] == 'quota-two-cpus'
                self.assertEqual(cpus, ([0, 1] if two else [0], [2, 3]))
                self.assertEqual(bench.placed(arm, cpus[0]), (cpus[0], 4 if two else 2))
                self.assertEqual(quota, [] if two else [path if case[0] == 'quota-half-cpu' else None])
                arm = arm.partition('@')[0]
                cells[case[0], arm] += 1
            self.assertEqual(cells, Counter({(c, a): 5 for c in ['quota-one-cpu', 'quota-half-cpu', 'quota-two-cpus'] for a in ARMS}))
            opts.group = 'any'
            opts.only = 'tail-busy|tail-block|single-5000(-64)?|blocked-worker-(first|series)'
            opts.runtimes = tuple(a + '@c' + c for c in '12' for a in ARMS)
            socket.reset_mock()
            self.assertFalse(bench.measure(opts))
            for call in socket.call_args_list:
                case, arm, cpus = call.args
                own, workers = bench.placed(arm, cpus[0])
                self.assertEqual((len(own), workers), (int(arm[-1]), 2))
            self.assertEqual(Counter((c.args[0][0], c.args[1]) for c in socket.call_args_list),
                             Counter({(c, a): 5 for c in ('tail-busy', 'tail-block', 'single-5000', 'single-5000-64') for a in opts.runtimes}))
            self.assertEqual(Counter((c.args[0], c.args[1]) for c in help_probe.call_args_list),
                             Counter({(c, a): 6 for c in bench.BLOCKED_HELP for a in opts.runtimes if a.startswith('proto')}))

    def test_compare_uses_the_same_placement_and_layout(self):
        with TemporaryDirectory() as folder, redirect_stdout(StringIO()) as output:
            root = Path(folder)
            host = root / 'baseline-any-1'
            host.mkdir()
            arms = tuple(a + '@c1' for a in ARMS)
            (host / 'any.csv').write_text('scenario,runtime,round,metric,value\n' + ''.join(
                f'tail-busy,{arm},0,p99_us,{value}\n' for arm, value in zip(arms, [1, 2, 4, 8, 1, 1])))
            bench.compare(SimpleNamespace(root=root, runtimes=arms))
            self.assertIn('(control 0.25-0.25)', output.getvalue())
            self.assertIn('(control 0.12-0.12)', output.getvalue())
            self.assertEqual(output.getvalue().count('(t 0.50-0.50)'), 2)

    def test_replay_retains_residuals_and_unmatched_waits(self):
        rows = {1: (100, 50, 10, 20, 15, 0, 5, 1, 2, 0, 40),
                2: (100, 0, 0, 20, 0, 75, 3, None, 2, 2, 45)}
        self.assertEqual(replay(rows, [(50, 0, 1, 'E')]), (1, [100, 100], [60, 100], [40, 100]))


if __name__ == '__main__':
    unittest.main()
