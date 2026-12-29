"""Run with OVERLOAD_BIN set to include the bounded socket checks."""
import os
import select
import socket
import subprocess
import unittest
from contextlib import ExitStack

import overload


class Accounting(unittest.TestCase):
    def test_recovery_needs_two_complete_windows(self):
        self.assertEqual(overload.recovery(10, [9, None, 11.11, 11.1, 9]), 5)
        self.assertIsNone(overload.recovery(10, [11.11, 9]))
        self.assertEqual(overload.recovery(.1, [.2, .2]), 2)
        self.assertIsNone(overload.recovery(None, [1, 2]))

    def test_tails_exclude_refusals_but_do_not_hide_a_late_client(self):
        def sample(lag, cpu, busy):
            return overload.summarize(dict(seconds=1, rate=1010, cpu=cpu,
                outcomes={'ok': 1000, 'busy': busy}, lag=lag, ms=list(range(1, 1001))))
        good = sample([1] * 1010, .5, 10)
        self.assertFalse(good['void'])
        self.assertEqual((good['p99'], good['p999']), (990, 999))
        self.assertTrue(sample([1] * 1009 + [101], .5, 10)['void'])
        self.assertTrue(sample([1] * 1010, .9, 10)['void'])
        self.assertTrue(sample([1] * 1010, .1, 9)['void'])

    def test_cpu_accounting_and_probe_stalls(self):
        def sample(lag=5_000_000, busy=1):
            return overload.cpu_stream(50, 1, .5,
                [49, busy, 123, lag, 6_000_000, 200_000, 300_000, 400_000])
        good = sample()
        self.assertFalse(good['void'])
        self.assertEqual(good['refused_ns'], 123)
        self.assertEqual((good['wait99'], good['p99'], good['p999']), (.2, .3, .4))
        self.assertTrue(sample(5_000_001)['void'])
        self.assertTrue(sample(busy=0)['void'])
        self.assertIsNone(overload.cpu_stream(50, 1, .1, [0, 50, 800] + [0]*5)['p99'])

    def test_striped_clients_cannot_mask_one_stalled_sender(self):
        def stripe(lag):
            return dict(seconds=1, rate=400, cpu=.4, lag=lag, ms=[5] * 200,
                        outcomes=overload.Counter(ok=200))
        merged = overload.merge([stripe([1] * 200), stripe([1] * 197 + [6] * 3)])
        self.assertEqual(merged['lag99'], 1)
        self.assertTrue(merged['void'])
        self.assertEqual(merged['outcomes']['ok'], 400)

    def test_cleanup_requires_every_gauge_and_bounds_retention(self):
        base = dict(tasks=0, places=0, sources=0, timers=0, fds=8, VmRSS=1200, VmHWM=1200)
        self.assertTrue(overload.returned(base, dict(base, VmRSS=2224, VmHWM=4000)))
        for key in ('tasks', 'places', 'sources', 'timers', 'fds'):
            self.assertFalse(overload.returned(base, dict(base, **{key: base[key]+1})))
        self.assertFalse(overload.returned(base, dict(base, VmRSS=2225)))

    @unittest.skipUnless(os.getenv('OVERLOAD_BIN'), 'build overload first')
    def test_capacity_cancellation_and_shutdown(self):
        for arm in overload.ARMS:
            with self.subTest(arm=arm), ExitStack() as stack:
                server = stack.enter_context(subprocess.Popen([os.environ['OVERLOAD_BIN'], arm, '1'],
                    stdin=subprocess.PIPE, stdout=subprocess.PIPE))

                def stop():
                    server.stdin.close()
                    try:
                        self.assertEqual(server.wait(timeout=5), 0)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        raise

                stack.callback(stop)
                self.assertTrue(select.select([server.stdout], [], [], 5)[0])
                address = ('127.0.0.1', int(server.stdout.readline()))
                peers = []
                for i in range(9):
                    peer = stack.enter_context(socket.create_connection(address, timeout=5))
                    peers.append(peer)
                    self.assertEqual(peer.recv(1), b'A' if i < 8 else b'B')
                peers[0].sendall(b'S')
                peers[0].close()
                peers[1].sendall(b'S')
                self.assertEqual(peers[1].recv(1), b'T')
                peers[2].sendall(b'N')
                self.assertEqual(peers[2].recv(1), b'O')


if __name__ == '__main__':
    unittest.main()
