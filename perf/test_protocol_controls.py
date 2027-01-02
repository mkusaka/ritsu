"""Probe the inventory, physical placement and the controls-only judge."""
from argparse import Namespace
from contextlib import redirect_stdout
import csv
import io
import itertools
import json
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from protocells import (CELLS, CONTROL_ARMS, FIELDS, OPEN_CELLS, PACER_LEAD_US, SHIPPED,
                        calibration_cells, control_placement, distribute, measure, repair_window, request_count, split_placement)
from protocol_controls import fit, report, screen
from replacement_atomic import X64_RUST
from replacement_judge import MISS, OPEN, PASS


class Controls(unittest.TestCase):
    def test_inventory_and_width(self):
        self.assertEqual([sum(bool(re.fullmatch(regex, '/'.join(k))) for k in itertools.product(SHIPPED, CELLS, ('closed', 'paced')))
                          for regex in OPEN_CELLS.values()], [20, 8, 10, 1])
        cores = list(map(str, range(10)))
        for arch, workers, clients in (('x86_64', 1, 4), ('aarch64', 2, 8)):
            server, placed, width = control_placement(cores, arch, 'closed')
            self.assertEqual((width, len(placed)), (workers, clients))
            self.assertTrue(fit(dict(server_cpus=server, client_cpus={'closed': placed}, workers=width), arch, 'closed'))
            self.assertFalse(fit(dict(server_cpus=server, client_cpus={'closed': placed[:-1]}, workers=width), arch, 'closed'))
        self.assertEqual(control_placement(cores[:3], 'aarch64', 'paced'), ('0,1', ['2'], 2))
        shards = distribute(['0', '1', '2'], 16, 201)
        self.assertEqual(shards, [('0', 6, 67), ('1', 5, 67), ('2', 5, 67)])

    def test_repair_only_lengthens_unqualified_cells(self):
        for arch in ('aarch64', 'x86_64'):
            fixed = calibration_cells(arch, 'moderate', repair=True)
            self.assertEqual(fixed, calibration_cells(arch, 'moderate'))
            self.assertEqual([request_count(*key, repair_window('moderate')) for key in fixed], [16000, 800, 800, 4000])
        closed = calibration_cells('aarch64', 'capacity', repair=True)
        self.assertEqual([p for p, _, _ in closed], ['h2', 'h1', 'h1-tls'])
        self.assertEqual([request_count(*key, repair_window('capacity')) for key in closed], [256000, 8192, 16384])
        with self.assertRaises(ValueError):
            calibration_cells('aarch64', 'paced', repair=True)

    def test_split_placement_and_capacity_witness(self):
        groups = [['0'], ['1'], ['2'], ['3']]
        self.assertEqual(split_placement(groups, 'aarch64', 'moderate'), ('0', ['1', '2'], 1))
        self.assertEqual(split_placement(groups, 'aarch64', 'capacity'), ('0', ['1', '2', '3'], 1))
        with self.assertRaises(ValueError):
            split_placement(groups, 'x86_64', 'moderate')  # No siblings.
        with self.assertRaises(ValueError):
            split_placement(groups, 'x86_64', 'capacity')
        row = dict(valid='1', errors='0', requests='8192', client_cpu='.9', lag99_ns='0', elapsed_ns='1000000000',
                   cpu_ns_per_request=950000000 / 8192, rps='8192', upload_Bps='524288', download_Bps='524288',
                   accepted_per_s='8192', replied_connections_per_s='8192')
        rounds = {r: {a: row.copy() for a in CONTROL_ARMS} for r in range(10)}
        equal, plants, _, _ = screen({'1': rounds}, 'fresh', 1, 'capacity')
        self.assertEqual(equal, PASS)
        self.assertEqual(plants, dict.fromkeys(('rps', 'upload_Bps', 'download_Bps', 'accepted_per_s',
                                                'replied_connections_per_s'), MISS))
        for invalid in (dict(cpu_ns_per_request=949999999 / 8192), dict(elapsed_ns='999999999'), dict(client_cpu='.91')):
            for r in range(3):
                rounds[r]['tokio'] = row | invalid
            self.assertEqual(screen({'1': rounds}, 'fresh', 1, 'capacity')[0], OPEN)

    def test_fixed_load_judges_cost_and_tail_not_capacity(self):
        row = dict(valid='1', errors='0', requests='4000', client_cpu='.9', lag99_ns='100000',
                   rps='2000', cpu_ns_per_request='5000', p99_ns='40000')
        rounds = {r: {a: row.copy() for a in CONTROL_ARMS} for r in range(10)}
        equal, plants, _, _ = screen({'1': rounds}, '64', 1, 'moderate')
        self.assertEqual((equal, plants), (PASS, dict(cpu_ns_per_request=MISS, p99_ns=MISS)))
        for invalid in (dict(rps='1979'), dict(lag99_ns='100001'), dict(client_cpu='.91')):
            for r in range(3):
                rounds[r]['present-again'] = row | invalid
            self.assertEqual(screen({'1': rounds}, '64', 1, 'moderate')[0], OPEN)

    def test_split_control_receipts_and_per_host_plants(self):
        cells = calibration_cells('x86_64', 'moderate')
        self.assertEqual([(p, c) for p, c, _ in cells], [('h2', '64'), ('h1', 'upload'),
                                                       ('ws-tls', 'download'), ('h1-tls', 'fresh')])

        def sample(built, arm, protocol, cell, load, cpus, smoke, seconds, *, headroom, stall=False):
            self.assertEqual((load, cpus, headroom), ('moderate', ('0', ['1', '3'], 1), True))
            rate = CELLS[cell][2]
            connections = rate * seconds if cell == 'fresh' else 0
            return dict(requests=rate * seconds, accepted=connections, replied_connections=connections, errors=0,
                        valid=int(not stall), cpu_ns_per_request=1000, p99_ns=10000, client_cpu=.4,
                        rps=rate, lag99_ns=120000000 if stall else 5000)

        built = dict.fromkeys(CONTROL_ARMS, Path(__file__))
        built['tokio'] = Path(__file__).with_name('protocells.py')
        with TemporaryDirectory() as temp, patch('protocells.git', side_effect=['present', ''] * 8), \
                patch('protocells.platform.machine', return_value='x86_64'), patch('protocells.sample', sample), \
                patch('protocells.core_groups', return_value=[['0', '2'], ['1', '3']]), patch('replacement_atomic.record'), \
                patch('protocells.build', return_value=built), \
                patch.dict('os.environ', BASELINE_RUST=X64_RUST), redirect_stdout(io.StringIO()):
            root = Path(temp)
            for n in range(1, 5):
                out = root / str(n) / 'moderate'
                args = Namespace(stage2_paced=False, controls=True, candidate=None, smoke=False,
                                 calibration_load='moderate', target_dir=root, out=out, host=str(n), rounds=10, seconds=2)
                self.assertEqual(measure(args), 0)
                (out.parent / 'runner.json').write_text(json.dumps(dict(environment='github-hosted', arch='x86_64', seconds=60)))
            replay = ([root], 'present', 'x86_64', 'moderate')
            self.assertEqual(report(*replay), 0)
            with self.assertRaisesRegex(ValueError, 'calibration profile'):
                report(*replay, repair=True)
            path = out / 'protocol-cells.csv'
            with path.open() as f:
                rows = list(csv.DictReader(f))
            for row in rows:
                if row['arm'] == 'present-again':
                    row['cpu_ns_per_request'] = '940'  # One host hides a 15% loss, fleet median does not.
            with path.open('w', newline='') as f:
                writer = csv.DictWriter(f, FIELDS)
                writer.writeheader()
                writer.writerows(rows)
            self.assertEqual(report(*replay), 2)
            (out / 'client-stall.json').unlink()
            with self.assertRaisesRegex(ValueError, 'client stall'):
                report(*replay)
            for n in range(1, 5):
                args.host = str(n)
                args.out = root / str(n) / 'moderate'
                self.assertEqual(measure(args, repair=True), 0)
            self.assertEqual(report(*replay, repair=True), 0)
            with self.assertRaisesRegex(ValueError, 'calibration profile'):
                report(*replay)

    def test_stage2_candidate_and_controls_use_the_same_isolated_cell(self):
        with TemporaryDirectory() as temp, patch('protocells.git', side_effect=['present', ''] * 2), \
                patch('protocells.revision', return_value=(None, 'candidate')), patch('protocells.build'), \
                patch('protocells.platform.machine', return_value='aarch64'), \
                patch('protocells.physical_cores', return_value=['0', '1', '2', '3']), \
                patch('replacement_atomic.record'), patch('protocells.sample', return_value={}) as sample, \
                redirect_stdout(io.StringIO()):
            for controls in (True, False):
                args = Namespace(stage2_paced=True, controls=controls, candidate=None if controls else 'candidate',
                                 smoke=False, calibration_load=None, only=re.compile('.*'), target_dir=Path(temp),
                                 out=Path(temp) / str(controls), host='1', rounds=10, seconds=2)
                self.assertEqual(measure(args), 0)
                self.assertEqual(sample.call_count, 30)
                self.assertEqual({call.args[1] for call in sample.call_args_list},
                                 set(CONTROL_ARMS) if controls else {'present', 'tokio', 'candidate'})
                for call in sample.call_args_list:
                    self.assertEqual(call.args[2:6], ('ws-tls', 'download', 'paced', ('0,1', ['2', '3'], 2)))
                    self.assertTrue(call.kwargs['headroom'])
                sample.reset_mock()

    def test_replay_requires_each_host_and_the_wide_placement(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            sha = 'a' * 64
            cells = [(p, c, 'closed') for p, c in itertools.product(SHIPPED, CELLS)
                     if re.fullmatch(OPEN_CELLS['x86_64', 'closed'], f'{p}/{c}/closed')]
            for n in range(1, 4):
                out = root / str(n) / 'closed'
                out.mkdir(parents=True)
                (out.parent / 'runner.json').write_text(json.dumps(dict(environment='github-hosted', arch='x86_64', seconds=60)))
                meta = dict(host=str(n), present=sha, candidate=None, toolchain=X64_RUST, arch='x86_64', rounds=10,
                            lanes=16, seconds=2, calibration=True, workers=1, server_cpus='0',
                            client_cpus={'closed': ['1', '2', '3', '4']}, pacer_lead_us=PACER_LEAD_US)
                receipt = out / 'protocol-build.json'
                receipt.write_text(json.dumps(meta))
                with (out / 'protocol-cells.csv').open('w', newline='') as f:
                    w = csv.DictWriter(f, FIELDS)
                    w.writeheader()
                    for (p, c, load), r, arm in itertools.product(cells, range(1, 11), CONTROL_ARMS):
                        req = CELLS[c][2] * 2
                        conns = req if c == 'fresh' else 0
                        w.writerow(dict(host=n, protocol=p, cell=c, load=load, round=r, arm=arm, offered=req, requests=req,
                                        accepted=conns, replied_connections=conns, valid=1, errors=0, client_cpu=.8,
                                        lag99_ns=0, cpu_ns_per_request=1, p99_ns=1, rps=1, upload_Bps=1, download_Bps=1,
                                        accepted_per_s=1, replied_connections_per_s=1))
            with redirect_stdout(io.StringIO()):
                self.assertEqual(report([root], sha, 'x86_64', 'closed'), 0)
                receipt.write_text(json.dumps(meta | dict(client_cpus={'closed': ['1', '2', '3']})))
                self.assertEqual(report([root], sha, 'x86_64', 'closed'), 2)
                self.assertEqual(report([root / '1', root / '2'], sha, 'x86_64', 'closed'), 2)

    def test_equal_controls_reject_plants_and_void_invalid_cells(self):
        row = dict(valid='1', errors='0', requests='200', client_cpu='.9', lag99_ns='100000',
                   cpu_ns_per_request='1', p99_ns='1', rps='1', upload_Bps='1', download_Bps='1')
        hosts = {h: {r: {a: row.copy() for a in CONTROL_ARMS} for r in range(10)} for h in range(3)}
        equal, plants, rounds, _ = screen(hosts, 'upload', 3)
        self.assertEqual((equal, set(plants.values()), rounds), (PASS, {MISS}, [10, 10, 10]))
        for r in range(3):
            hosts[0][r]['tokio']['client_cpu'] = '.90001'
        self.assertEqual(screen(hosts, 'upload', 3)[0], OPEN)
        for r in range(3):
            hosts[0][r]['tokio'].update(client_cpu='.9', lag99_ns='100001')
        self.assertEqual(screen(hosts, 'upload', 3)[0], OPEN)
        for r in range(3):
            hosts[0][r]['tokio'].update(lag99_ns='100000', p99_ns='2')
        self.assertEqual(screen(hosts, 'upload', 3)[0], OPEN)


if __name__ == '__main__':
    unittest.main()
