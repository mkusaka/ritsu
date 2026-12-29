"""Build baseline's debug multicore_client first. No performance measurements."""
import argparse
import contextlib
import csv
import io
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import baseline  # noqa: E402
from multicore import measure  # noqa: E402


class Capacity(unittest.TestCase):
    def exchange(self, load, corrupt=None):
        # Zero warm-up and window: only setup and drain the initial closed requests.
        binary = baseline.HOME / 'target/debug/multicore_client'
        with socket.create_server(('127.0.0.1', 0)) as server, contextlib.ExitStack() as sockets:
            server.settimeout(5)
            address = '127.0.0.1:%d' % server.getsockname()[1]
            with subprocess.Popen([binary, address, '2', '16384', load, '0', '0', '1'],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as client:
                try:
                    peers = []
                    for _ in range(2):
                        peer = sockets.enter_context(server.accept()[0])
                        peer.settimeout(5)
                        peer.sendall(peer.recv(16384, socket.MSG_WAITALL))
                        peers.append(peer)
                    client.stdin.write(b'go\n')
                    client.stdin.flush()
                    frames = [bytearray(p.recv(16384, socket.MSG_WAITALL)) for p in peers]
                    for index, frame in enumerate(frames):
                        self.assertEqual(len(frame), 16384)
                        self.assertEqual(int.from_bytes(frame[8:16], 'little'), (index << 32) + 1)
                        frame[0] = 1
                    if corrupt is not None:
                        frames[0][corrupt] ^= 1
                    peers[0].sendall(frames[0][:12])
                    peers[1].sendall(frames[1])
                    peers[0].sendall(frames[0][12:])
                    out, err = client.communicate(timeout=5)
                    self.assertEqual(client.returncode == 0, corrupt is None, err)
                    self.assertEqual(b'done\n' in out, corrupt is None)
                    if corrupt is not None:
                        self.assertIn(b'misrouted reply' if corrupt == 8 else b'assertion failed', err)
                finally:
                    client.kill()

    def test_fragmented_echo_and_corruption(self):
        for load in baseline.CAPACITY:
            for corrupt in (None, 8, 16383):
                with self.subTest(load=load, corrupt=corrupt):
                    self.exchange(load, corrupt)

    def test_sample(self):
        lines = ['replies 1000 1 1', 'latency 1000 1 2 3 4', 'average 1 2',
                 'halves 500 500', 'arrivals 1000 1', 'busy 0.2 0.9']
        with (patch.object(measure.defaults, 'Child') as child, patch.object(baseline, 'cpu_time') as cpu,
              patch.object(measure, 'ticks', return_value={'all': [0]*3, 'server': [0]*3}),
              patch.object(measure, 'split_time', return_value=(0, 0))):
            for busy, used, valid in [('0.9', 18, 1), ('0.90001', 18, 0), ('0.8', 17, 0)]:
                cpu.side_effect = [0, used * 10**9]
                lines[-1] = 'busy 0.2 ' + busy
                child.return_value.expect.return_value = (['addr'], [line.split() for line in lines])
                row = baseline.capacity_sample(('capacity-reuse',), 'tokio', ([0, 1], [2, 3]))
                child.assert_called_with([2, 3], measure.CLIENT, 'addr', 1000, 16384, 'capacity-reuse', 1500, 10000, 2)
                self.assertEqual(row['counts'], valid)
                self.assertEqual(row['per_second'], 100)

    def test_capacity_diagnostics(self):
        options = argparse.Namespace(only='capacity-reuse', runtimes=('proto-lazy@w3:c1', 'tokio'), rounds=1)
        normal = list(baseline.diagnostic_cases('lone', baseline.LONE))
        self.assertEqual(normal, [(*baseline.LONE[0], baseline.WINDOW)])
        with (patch.object(baseline, 'build'), patch.object(baseline, 'build_prototypes'),
              patch.object(baseline, 'run', return_value='1 copy\n'),
              patch.object(baseline.defaults, 'cpu_sets', return_value=([0, 1], [2, 3])),
              patch.object(baseline.defaults, 'Child') as child, patch.object(baseline, 'cpu_time', return_value=0),
              patch.object(baseline, 'ran', return_value={7: 1}), patch.object(subprocess, 'run'),
              patch.object(subprocess, 'Popen') as trace, contextlib.redirect_stdout(io.StringIO()) as output):
            child.return_value.expect.return_value = (['addr'], [['replies', '400', '1', '2']])
            trace.return_value.returncode = 0
            trace.return_value.communicate.return_value = ('@calls[7, 45]: 200\n@recv_eagain[7]: 100\n', None)
            for group in (baseline.threads, baseline.profile):
                child.reset_mock()
                group(options)
                child.assert_any_call([0], *baseline.program('server', options.runtimes[0]), 3, 16384, 'plain')
                child.assert_any_call([0, 1], *baseline.program('server', 'tokio'), baseline.WORKERS, 16384, 'plain')
                child.assert_called_with([2, 3], measure.CLIENT, 'addr', 1000, 16384, 'capacity-reuse', 1500, 10000, 2)
            self.assertIn('interval:ms:2500', trace.call_args.args[0][-1])
            self.assertIn('recv_eagain 1.000', output.getvalue())
            self.assertIn('copy', output.getvalue())
            trace.return_value.returncode = 1
            with self.assertRaisesRegex(RuntimeError, 'missing capacity counts'):
                baseline.threads(options)

    def test_three_hosts_common_rounds_and_control(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            for hosts, rounds, control, valid in [(2, 5, 100, False), (3, 2, 100, False),
                                                  (3, 3, 103, True), (3, 5, 104, False)]:
                for host in range(1, hosts + 1):
                    directory = root / f'baseline-capacity-{host}'
                    directory.mkdir(exist_ok=True)
                    with (directory / 'capacity.csv').open('w', newline='') as file:
                        writer = csv.writer(file)
                        writer.writerow(['scenario', 'runtime', 'round', 'metric', 'value'])
                        for n in range(5):
                            for arm in baseline.CAPACITY_ARMS:
                                key = ['capacity-reuse', arm, n]
                                writer.writerow([*key, 'counts', int(host != 3 or arm != 'ritsu' or n < rounds)])
                                writer.writerow([*key, 'per_second', control if arm.endswith('@w2') else 100])
                with contextlib.redirect_stdout(io.StringIO()) as output:
                    baseline.compare(argparse.Namespace(root=root, runtimes=baseline.CAPACITY_ARMS))
                self.assertEqual('capacity-reuse: qualified' in output.getvalue(), valid)
                self.assertIn('capacity-private: no verdict', output.getvalue())


if __name__ == '__main__':
    unittest.main()
