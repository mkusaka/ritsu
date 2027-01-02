"""Two-CPU companion to quota_trace. Diagnostic only, not the replacement gate."""
from contextlib import contextmanager
import csv
import json
import os
import re
import subprocess

from defaults import Failure
from multicore.measure import numbers
from quota_trace import Trace, analyze

CONTROLS = {
    'busy-worker': ('5000', (), None),
    'busy-worker-paced': ('=5000', (), None),
    'busy-worker-short': ('5000', ('BASELINE_BUSY_US=50',), None),
    'busy-worker-no-idle': ('5000', (), None),
    'busy-worker-tokio-default': ('5000', ('BASELINE_TOKIO_EVENT_INTERVAL=61',), 'tokio'),
    'busy-worker-tokio-interval': ('5000', ('BASELINE_TOKIO_EVENT_INTERVAL=1',), 'tokio'),
    'busy-worker-tokio-no-lifo': ('5000', ('BASELINE_TOKIO_NO_LIFO=1',), 'tokio'),
}


@contextmanager
def keep_guest_cpus_awake(cpus):
    burners = []
    try:
        for cpu in cpus:
            burners.append(subprocess.Popen(['taskset', '-c', str(cpu), 'chrt', '--idle', '0',
                                             'bash', '-c', 'while :; do :; done']))
        yield
        if any(burner.poll() is not None for burner in burners):
            raise Failure('SCHED_IDLE control failed')
    finally:
        for burner in burners:
            burner.kill()
            burner.wait()


def qualified(control, traced, paced):
    return (abs(control['near'] - traced['near']) <= .10
            and all(4950 <= row['per_second'] <= 5050 and row['p99_us'] > 0 for row in (control, traced))
            and (not paced or all(0 <= row['launch_p99_us'] <= 100 and row['near'] <= .01
                                  for row in (control, traced)))
            and .85 <= traced['p99_us'] / control['p99_us'] <= 1.15)


def measure(baseline, options):
    if not baseline.LINUX or baseline.WORKERS != 2 or options.window != 2000:
        raise SystemExit('busy-trace requires Linux, two workers and a 2000 ms window')
    if any('@' in arm or '+' in arm or arm not in ('ritsu', 'tokio', *baseline.PROTOTYPES)
           for arm in options.runtimes):
        raise SystemExit('busy-trace requires current ritsu, tokio or prototype arms, without placement suffixes')
    cells = [(scene, *config) for scene, config in CONTROLS.items() if re.fullmatch(options.only, scene)]
    if not cells or any(only and only not in options.runtimes for _, _, _, only in cells):
        raise SystemExit('busy-trace needs selected scenarios and Tokio for its scheduler controls')
    cpus = baseline.processors()
    if len(cpus[0]) != 2 or len(cpus[1]) != 2 or set(cpus[0]) & set(cpus[1]):
        raise SystemExit('busy-trace needs two separate server and two separate client CPUs')
    print(f'server CPUs {cpus[0]}, client CPUs {cpus[1]}', flush=True)
    cargo = ('cargo', f'+{baseline.RUST}', 'build', '--locked', '--release')
    server = ('--bin', 'server', '--bin', 'multicore_client')
    baseline.run(*cargo, *server, cwd=baseline.HOME)
    baseline.run(*cargo, '--bin', 'defaults_client', cwd=baseline.ROOT)
    baseline.build_prototypes(options.runtimes)
    flags = os.environ.get('RUSTFLAGS', '')
    os.environ['RUSTFLAGS'] = f'{flags} --cfg tokio_unstable'
    try:
        baseline.run(*cargo, *server, '--features', 'quota-trace', '--target-dir', baseline.TRACE_BUILD,
                     cwd=baseline.HOME)
        baseline.build_prototypes(options.runtimes, counters=True, trace=True)
        baseline.build_prototypes(options.runtimes, trace=True)
        baseline.run(*cargo, '--bin', 'defaults_client', '--features', 'quota-trace',
                     '--target-dir', baseline.TRACE_BUILD / 'burst', cwd=baseline.ROOT)
    finally:
        if flags:
            os.environ['RUSTFLAGS'] = flags
        else:
            del os.environ['RUSTFLAGS']
    options.out.mkdir(parents=True, exist_ok=True)
    (options.out / 'placement.json').write_text(json.dumps(dict(server=cpus[0], client=cpus[1])) + '\n')
    failed = False
    with (options.out / 'busy-trace.csv').open('w', newline='') as file:
        output = csv.writer(file)
        output.writerow(('scenario', 'runtime', 'round', 'metric', 'value'))
        for scene, load, settings, only in cells:
            arms = (only,) if only else options.runtimes
            case = (scene, 64, baseline.SMALL, load, 'busy')
            for number in range(options.rounds):
                start = (options.host + number) % len(arms)
                for arm in arms[start:] + arms[:start]:
                    # The fourth CPU shares the burst client, but not the paced client or server.
                    place = cpus if load == '5000' else (cpus[0], cpus[1][:1])
                    path = options.out / f'trace-{scene}-{arm}-{number}'
                    try:
                        with keep_guest_cpus_awake(place[0] if scene == 'busy-worker-no-idle' else ()):
                            control = baseline.socket_sample(case, arm, place, settings=settings)
                            trace = Trace(path, *place, cpus[1][-1])
                            (path / 'untraced.json').write_text(json.dumps(control) + '\n')
                            traced = baseline.socket_sample(case, arm, place, settings=settings, trace=trace)
                        (path / 'traced.json').write_text(json.dumps(traced) + '\n')
                        if any(set(numbers(info['allowed'])) != set(place[0])
                               for stage in ('before', 'after')
                               for info in json.loads((path / f'{stage}-threads.json').read_text()).values()):
                            raise Failure('server thread affinity changed')
                        traced.update(analyze(path, traced['latency_samples'], cpus=place[0]))
                        traced['untraced_p99_us'] = control['p99_us']
                        traced['trace_p99_ratio'] = traced['p99_us'] / control['p99_us']
                        traced['trace_qualified'] = int(qualified(control, traced, load.startswith('=')))
                        failed |= not traced['trace_qualified']
                        output.writerows((scene, arm, number, key, value) for key, value in traced.items())
                        file.flush()
                        print(f'{scene} {arm}: p99 {control["p99_us"]:.1f} -> {traced["p99_us"]:.1f} us; '
                              f'joins {traced["trace_joined"]}/{traced["latency_samples"]}; '
                              f'qualified={traced["trace_qualified"]}', flush=True)
                    except (Failure, subprocess.SubprocessError) as error:
                        failed = True
                        print(f'FAILED {scene} {arm} round {number}: {error}', flush=True)
    return failed
