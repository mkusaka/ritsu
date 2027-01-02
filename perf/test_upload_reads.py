import unittest

import protocells as p
from upload_reads import ratios, read_sizes, validate_control


class PilotTests(unittest.TestCase):
    def test_control_accepts_the_repositories_object_format_but_not_an_abbreviation(self):
        base = p.git(p.ROOT, 'rev-parse', 'HEAD^')
        validate_control(base)
        with self.assertRaises(ValueError):
            validate_control(base[:12])

    def test_only_completed_server_tcp_reads_are_counted(self):
        seen = read_sizes([
            'read(3<pipe:[6]>, "", 64) = 12',
            'recvfrom(5<TCP:[127.0.0.1:89->127.0.0.1:123]>, ""..., 8192, 0, NULL, NULL) = 8192',
            'recvfrom(5<TCP:[127.0.0.1:89->127.0.0.1:123]>, ""..., 8192, 0, NULL, NULL) = 11',
            'recvfrom(5<TCP:[127.0.0.1:89->127.0.0.1:123]>, "", 8192, 0, NULL, NULL) = -1 EAGAIN',
            'read(5<TCP:[127.0.0.1:89->127.0.0.1:123]>,  <unfinished ...>',
        ])
        self.assertEqual(seen, {0: 1, 11: 1, 8192: 1})

    def test_pairs_must_share_round_and_pass_the_client_check(self):
        arms = dict(present=dict(cost=10, valid=True), repeat=dict(cost=11, valid=True),
                    candidate=dict(cost=8, valid=True))
        windows = dict.fromkeys(range(4), arms)
        windows[4] = {**arms, 'candidate': dict(cost=100, valid=False)}
        self.assertEqual(ratios(windows, 'cost'), (.8, 1.1))
        del windows[0]
        self.assertIsNone(ratios(windows, 'cost'))


if __name__ == '__main__':
    unittest.main()
