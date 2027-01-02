"""Same-binary controls for one ARM64 runner, not a qualification run."""
import hashlib
import json
import os
from pathlib import Path
import statistics

import baseline
from swap_checks import burst


def main():
    assert baseline.ARM and baseline.LINUX
    cpus = baseline.processors()
    assert cpus[0] and cpus[1] and not set(cpus[0]) & set(cpus[1])
    siblings = Path(f'/sys/devices/system/cpu/cpu{cpus[0][0]}/topology/thread_siblings_list')
    assert all(Path(f'/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list').read_text() != siblings.read_text()
               for cpu in cpus[1])
    baseline.run('cargo', f'+{baseline.RUST}', 'build', '--locked', '--release', '--bin', 'server', cwd=baseline.HOME)
    baseline.run('cargo', f'+{baseline.RUST}', 'build', '--locked', '--release', '--bin', 'multicore_client', cwd=baseline.HOME)
    runtime = 'ritsu@w1'
    binary = baseline.program('server', runtime)[0]
    print('Server SHA-256:', hashlib.sha256(binary.read_bytes()).hexdigest(), 'CPU sets:', cpus, flush=True)
    case = next(case for case in baseline.BALANCE if case[0] == 'single-5000-64')
    ratio = {'burst last p99': [], 'single p99': [], 'single CPU/reply': []}
    for pair in range(5):
        rows = []
        valid = True
        for arm in ('AB' if pair % 2 == 0 else 'BA'):
            wave = burst(baseline.program('server', runtime), cpus, 1, False)
            single = baseline.socket_sample(case, runtime, cpus)
            print(json.dumps(dict(pair=pair, arm=arm, burst=wave, single=single)), flush=True)
            valid &= wave['burst_send_p99_us'] <= 1000 and single['replies'] == 5 * baseline.PACED_WINDOW
            rows.append((wave['burst_last_p99_us'], single['p99_us'], single['cpu_us']))
        if not valid:
            print(f'Pair {pair}: incomplete single arrivals or burst send span above 1 ms')
            continue
        a, b = rows if pair % 2 == 0 else reversed(rows)
        for values, x, y in zip(ratio.values(), a, b, strict=True):
            values.append(y / x)
    print(f'\nSame-binary B/A ratios (min / median / max), {len(ratio["single p99"])} valid pairs of 5:')
    if not ratio['single p99']:
        raise SystemExit('No valid same-binary pairs')
    for name, values in ratio.items():
        print(f'{name}: {min(values):.3f} / {statistics.median(values):.3f} / {max(values):.3f}')


if __name__ == '__main__':
    if os.getenv('GITHUB_ACTIONS') != 'true':
        raise SystemExit('Run the ARM64 calibration in Actions')
    main()
