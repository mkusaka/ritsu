"""Paid allocation checks with GitHub API receipts represented by fixtures."""
from contextlib import redirect_stderr, redirect_stdout
from decimal import Decimal
import io
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from qualification import CAPACITY, FREE, main, plan, verify
from qualified_run import CAPACITY_ARMS
from protocells import REPRESENTATIVES
from replacement_judge import paid_capacity_vote as capacity_vote

SHA = 'a' * 64


class Qualification(unittest.TestCase):
    def setUp(self):
        self.groups, self.runs = {}, {}
        for stage, paths in FREE.items():
            self.groups[stage] = []
            for path in sorted(paths):
                run_id = len(self.runs) + 1
                self.groups[stage].append(run_id)
                self.runs[run_id] = (dict(head_sha=SHA, status='completed', conclusion='success', event='workflow_dispatch',
                                          path=f'.github/workflows/{path}'),
                                     [dict(status='completed', conclusion='success', runner_group_name='GitHub Actions',
                                           labels=[label]) for label in ('ubuntu-24.04', 'ubuntu-24.04-arm')])
        self.review = dict(candidate=SHA, passing_runs=self.groups)

    def verify(self):
        verify(SHA, self.groups, self.review, self.runs.__getitem__)

    def test_reviewed_green_run_ids(self):
        self.verify()
        with self.assertRaisesRegex(ValueError, 'reviewed passing inventory'):
            verify(SHA, self.groups, dict(candidate=SHA, passing_runs={}), self.runs.__getitem__)

    def test_no_receipts(self):
        self.groups['stage1'] = []
        with self.assertRaisesRegex(ValueError, 'missing stage1 receipts'):
            self.verify()

    def test_other_sha(self):
        self.runs[self.groups['stage2'][0]][0]['head_sha'] = 'b' * 64
        with self.assertRaisesRegex(ValueError, 'another candidate SHA'):
            self.verify()

    def test_red_stage_and_job(self):
        run, jobs = self.runs[self.groups['stage1'][0]]
        run['conclusion'] = 'failure'
        with self.assertRaisesRegex(ValueError, 'red, unfinished or empty'):
            self.verify()
        run['conclusion'] = 'success'
        jobs[0]['conclusion'] = 'cancelled'
        with self.assertRaisesRegex(ValueError, 'red, unfinished or empty'):
            self.verify()

    def test_no_paid_pilot_or_missing_workflow_in_free_review(self):
        self.runs[self.groups['stage1'][0]][1][0]['runner_group_name'] = 'Other'
        with self.assertRaisesRegex(ValueError, 'non-free runner'):
            self.verify()
        self.runs[self.groups['stage1'][0]][1][0]['runner_group_name'] = 'GitHub Actions'
        self.groups['correctness'].pop()
        with self.assertRaisesRegex(ValueError, 'missing required workflow receipts'):
            self.verify()

    def test_approval_writes_matrix_only_after_receipts_pass(self):
        with TemporaryDirectory() as temp:
            root = Path(temp)
            review, output = root / 'free.json', root / 'outputs'
            review.write_text(json.dumps(self.review | dict(present='b' * 64)))
            args = ['approve', '--candidate', SHA, '--present', 'b' * 64, '--free-runs', json.dumps(self.groups)]
            env = dict(GITHUB_OUTPUT=str(output), GITHUB_RUN_ATTEMPT='1', GITHUB_SHA='c' * 64,
                       GITHUB_REPOSITORY='test/ritsu', GITHUB_RUN_ID='99')
            with patch('qualification.REVIEW', review), patch('qualification.source'), patch.dict(os.environ, env), \
                    patch('qualification.api_receipt', side_effect=lambda _repo, id: self.runs[id]), \
                    redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as refused:
                    main([*args, '--minutes', '256'])
                self.assertEqual(refused.exception.code, 2)
                self.assertFalse(output.exists())
                red = self.runs[self.groups['stage2'][0]][0]
                red['conclusion'] = 'failure'
                with self.assertRaises(SystemExit):
                    main(args)
                self.assertFalse(output.exists())
                red['conclusion'] = 'success'
                main(args)
                matrix, approval = [json.loads(line.split('=', 1)[1]) for line in output.read_text().splitlines()]
                self.assertEqual(len(matrix['include']), 6)
                self.assertEqual(approval['free_runs'], self.groups)

    def test_free_performance_stages_need_both_architectures(self):
        self.runs[self.groups['stage1'][0]][1].pop()
        with self.assertRaisesRegex(ValueError, 'missing a free Linux judge architecture'):
            self.verify()

    def test_repair_routes_only_unqualified_capacity_to_paid_hosts(self):
        self.assertEqual(set(CAPACITY['x64']), set(REPRESENTATIVES))
        self.assertEqual(set(CAPACITY['arm64']), {('h1', 'upload'), ('h1-tls', 'fresh')})
        with redirect_stdout(io.StringIO()) as output:
            main(['plan'])
        self.assertIn('about $4.67, capped plan $5.63', output.getvalue())
        self.assertIn('proposal only: +90 minutes, +$1.69', output.getvalue())

    def test_bounded_matrix(self):
        matrix, _, cap = plan(6, 255)
        self.assertEqual(len(matrix), 6)
        self.assertEqual(sum(job['minutes'] for job in matrix), 255)
        self.assertLessEqual(cap, Decimal('5.70'))
        for limits in ((7, 255), (6, 256), (5, 255), (6, 254)):
            with self.subTest(limits=limits), self.assertRaisesRegex(ValueError, 'no top-ups'):
                plan(*limits)

    def test_capacity_needs_paired_valid_controls_and_detects_rate_loss(self):
        row = dict(valid='1', errors='0', requests='200', client_cpu='.7', lag99_ns='0', elapsed_ns='1000000000',
                   cpu_ns_per_request='5000000', rps='200', upload_Bps='200', download_Bps='200')
        rounds = {r: {a: row.copy() for a in CAPACITY_ARMS} for r in range(10)}
        self.assertEqual(capacity_vote('64', rounds)[:2], ('pass', 10))
        for block in rounds.values():
            block['candidate']['rps'] = '179'
        self.assertEqual(capacity_vote('64', rounds)[:2], ('miss', 10))
        for r in range(3):
            rounds[r]['present-again']['client_cpu'] = '.91'
        self.assertEqual(capacity_vote('64', rounds)[:2], ('no verdict', 7))


if __name__ == '__main__':
    unittest.main()
