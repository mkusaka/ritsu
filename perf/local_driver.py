"""Linux CI only: compare local_driver_counts on stable, with the peer outside tracing."""
import json
import os
from pathlib import Path
import socketserver
import sys
from statistics import median
import subprocess
import tempfile
from threading import Thread

from socket_calls import counts


class Echo(socketserver.BaseRequestHandler):
    def handle(self):
        while data := self.request.recv(1):
            self.request.sendall(data)


def measure(binary, peer, output, counter, arm, work, n):
    if counter == 'calls':
        command = ['strace', '-f', '-qq', '-c', '-o', output]
    elif counter == 'user-instructions':
        command = ['valgrind', '-q', '--tool=callgrind', f'--callgrind-out-file={output}']
    else:
        command = ['perf', 'stat', '-x', ';', '-e', 'instructions', '-o', output, '--']
    env = dict(os.environ, LC_ALL='C', ARM=arm, WORK=work, COUNT=str(n), PEER=peer)
    result = subprocess.run([*command, binary, '--ignored', '--exact', 'sample'],
                            env=env, check=True, timeout=60, stdout=subprocess.PIPE)
    if b'1 passed;' not in result.stdout:
        raise RuntimeError(result.stdout)
    if counter == 'calls':
        value = sum(calls for calls, _ in counts(output).values())
    elif counter == 'user-instructions':
        value, = [int(line.split()[1]) for line in output.read_text().splitlines()
                  if line.startswith('totals: ')]
    else:
        value, = [int(line.split(';')[0]) for line in output.read_text().splitlines()
                  if ';instructions;' in line]
    if value <= 0:
        raise RuntimeError(output.read_text())
    return value


def main():
    command = ['cargo', '+stable', 'test', '--release', '--locked', '-p', 'ritsu-core-proto',
               '--test', 'local_driver_counts', '--no-run', '--message-format=json']
    artifacts = map(json.loads, subprocess.check_output(command).splitlines())
    binary, = [a['executable'] for a in artifacts if a.get('executable') and
               a['target']['name'] == 'local_driver_counts']
    with socketserver.TCPServer(('127.0.0.1', 0), Echo) as server, tempfile.TemporaryDirectory() as tmp:
        Thread(target=server.serve_forever, daemon=True).start()
        peer = '%s:%d' % server.server_address
        for counter in ('calls', 'instructions' if '--retired' in sys.argv else 'user-instructions'):
            for work in ('tcp', 'sleep', 'root', 'spawn'):
                arms = ['default', 'worker', 'caller']
                if work in ('tcp', 'sleep'):
                    arms.append('foreign')
                samples = {arm: [] for arm in arms}
                for _ in range(5):
                    for arm in arms:
                        zero, full = (measure(binary, peer, Path(tmp) / 'counts', counter,
                                              arm, work, n) for n in (0, 1000))
                        samples[arm].append((full - zero) / 1000)
                    arms.reverse()
                for arm, values in samples.items():
                    print(counter, work, arm, median(values), values, flush=True)


if __name__ == '__main__':
    main()
