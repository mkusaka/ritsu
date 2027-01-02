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

from protocells import CELLS, CONTROL_ARMS, FIELDS, OPEN_CELLS, PACER_LEAD_US, SHIPPED, control_placement, distribute, measure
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
