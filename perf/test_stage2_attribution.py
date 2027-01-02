import unittest

from stage2_attribution import order, perf_totals, phase, socket_totals


class AttributionTests(unittest.TestCase):
    def test_same_binary_labels(self):
        self.assertCountEqual(order(('one', 'two', 'three'), 11),
                              [(arm, label) for arm in ('one', 'two', 'three') for label in 'AB'])

    def test_socket_bytes_exclude_non_tcp_and_failed_calls(self):
        peer = '4<TCP:[127.0.0.1:40000->127.0.0.1:50000]>'
        totals = socket_totals([f'recvfrom({peer}, ""..., 1024, 0, NULL, NULL) = 888',
                                f'read({peer}, 0xabcd, 1024) = -1 EAGAIN (Resource temporarily unavailable)',
                                f'writev({peer}, [{{iov_base=""..., iov_len=64}}], 1) = 64',
                                'write(1<pipe:[42]>, ""..., 64) = 64'])
        self.assertEqual((totals['socket_read_calls'], totals['socket_read_bytes'],
                          totals['socket_write_calls'], totals['socket_write_bytes']), (2, 888, 1, 64))
        self.assertEqual(totals['read_errors'], 1)

    def test_stack_labels_are_exclusive_and_can_be_unknown(self):
        self.assertEqual(phase([('tcp_sendmsg', 'kernel'), ('runtime::spawn', 'bench')]), 'reply')
        self.assertEqual(phase([('[unknown]', 'kernel')]), 'unassigned')

    def test_perf_does_not_turn_unavailable_or_multiplexed_events_into_zero(self):
        values = perf_totals('# comment\n\n0,,cpu-migrations,100,100.00,\n'
                             '<not supported>,,cycles,0,0.00,\n100,,instructions,82,82.00,\n')
        self.assertEqual(values['cpu-migrations'], 0)
        self.assertIsNone(values['cycles'])
        self.assertIsNone(values['instructions'])


if __name__ == '__main__':
    unittest.main()
