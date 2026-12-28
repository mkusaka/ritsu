"""Run the predeclared Linux refill comparison with two release test binaries."""
import math
import os
from pathlib import Path
import re
import signal
from statistics import median
import subprocess
import sys
import time

OLD, NEW = sys.argv[1:]
TEST = 'uring::refill_tests::refill_measurement'
CPUS = sorted(os.sched_getaffinity(0))
PERF = os.environ.get('RITSU_PERF')


def pin(pid):
    tasks = list(Path(f'/proc/{pid}/task').iterdir())
    owner, = [t for t in tasks if (t / 'comm').read_text().strip() == 'ritsu-uring']
    for task in tasks:
        os.sched_setaffinity(int(task.name), [CPUS[-1] if task == owner else CPUS[0]])
    return int(owner.name)


def sample(exe, depth, counter=False):
    env = dict(os.environ, RITSU_REFILL_CONTROL='1', RITSU_REFILL_DEPTH=str(depth))
    with subprocess.Popen([exe, '--exact', TEST, '--ignored', '--nocapture'], env=env,
                          stdout=subprocess.PIPE, stdin=subprocess.PIPE, text=True) as child:
        def sync(stage):
            for line in child.stdout:
                if 'refill:' + stage in line:
                    return
            raise RuntimeError(f'missing barrier: {stage}')

        def resume():
            child.stdin.write('go\n')
            child.stdin.flush()

        sync('pin')
        owner = pin(child.pid)
        resume()
        sync('start')
        if counter:
            perf = subprocess.Popen([PERF, 'stat', '-x,', '-e', 'instructions:u', '-t', str(owner)],
                                    stderr=subprocess.PIPE, text=True)
            time.sleep(.1)  # owner blocked until the counter is attached
        resume()
        result = next(line for line in child.stdout if 'elapsed_ns=' in line)
        reads, ns = map(int, re.search(r'reads=(\d+) warmup=256 elapsed_ns=(\d+)', result).groups())
        assert ns >= 500_000_000 and reads > 0
        sync('stop')
        resume()
        assert child.wait(timeout=5) == 0
        if counter:
            if perf.poll() is None:
                perf.send_signal(signal.SIGINT)
            report = perf.communicate(timeout=10)[1]
            count = re.search(r'^(\d+),', report, re.M)
            if not count or int(count[1]) == 0:
                print('NO_COUNTER', report[:400], flush=True)
                return None
            return int(count[1]) / reads
        return reads, ns


def run(depth):
    scores, noise = [], []
    for i in range(25):
        order = 'ANB'[i % 3:] + 'ANB'[:i % 3]
        samples = {k: sample(NEW if k == 'N' else OLD, depth) for k in order}
        a, n, b = (samples[k][0] * 1e9 / samples[k][1] for k in 'ANB')
        scores.append(n / math.sqrt(a * b))
        noise.append(b / a)
        print('TRIPLE', depth, i, samples, flush=True)
    print('RESULT', depth, median(noise), median(scores), flush=True)
    if PERF:
        values = {'A': [], 'N': []}
        for key in 'ANNAAN':
            value = sample(OLD if key == 'A' else NEW, depth, True)
            if value is None:
                return
            values[key].append(value)
        print('INSTRUCTIONS', depth, median(values['A']), median(values['N']), flush=True)


print('CPUS caller owner', CPUS[0], CPUS[-1], flush=True)
for width in (1, 32):
    run(width)
