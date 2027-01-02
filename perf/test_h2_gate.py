import unittest

import h2_gate as gate


class GateTest(unittest.TestCase):
    def test_shape_and_rotating_pairs(self):
        burst = next(row for row in gate.QUICK if row[0] == 'burst100')
        self.assertEqual(gate.variant('h1', burst)[1:3], (100, 1))
        self.assertEqual(gate.variant('h2', burst)[1:3], (1, 100))
        orders = list(gate.orders(gate.ARMS))
        self.assertEqual(len(orders), 7)
        for order in orders:
            self.assertCountEqual(order, gate.ARMS)
        self.assertEqual(orders[1], orders[0][::-1])
        self.assertNotEqual(orders[2], orders[0])

    def test_intervals_that_cross_a_limit_are_not_misses(self):
        self.assertEqual(gate.limit(1, 1.03, 1.03), 'pass')
        self.assertEqual(gate.limit(1, 1.04, 1.03), 'uncertain')
        self.assertEqual(gate.limit(1.04, 1.05, 1.03), 'miss')
        self.assertEqual(gate.limit(.96, .98, .97, higher=True), 'uncertain')
        self.assertEqual(gate.limit(.97, 1, .97, higher=True), 'pass')
        self.assertEqual(gate.limit(.94, .96, .97, higher=True), 'miss')

    def test_pair_before_combining_and_require_all_rounds(self):
        rows = {}
        for i in range(1, 8):
            for arm, scale in [('h2', 1), ('duplicate', 1), ('plant', 2)]:
                rows[i, arm] = {'error': '', 'cpu_ns': i * 10 * scale, 'p99_ns': i * scale}
        for metric in ('cpu_ns', 'p99_ns'):
            self.assertEqual(gate.paired(rows, metric, 'duplicate', 'h2'), 1)
            self.assertGreater(gate.paired(rows, metric, 'plant', 'h2'), 1.03)
        rows[1, 'h2']['error'] = 'peer CPU'
        self.assertIsNone(gate.paired(rows, 'cpu_ns', 'plant', 'h2'))
        rows[1, 'h2'].update(error='', cpu_ns='nan')
        self.assertIsNone(gate.paired(rows, 'cpu_ns', 'plant', 'h2'))
        del rows[1, 'h2']
        self.assertIsNone(gate.paired(rows, 'cpu_ns', 'plant', 'h2'))


if __name__ == '__main__':
    unittest.main()
