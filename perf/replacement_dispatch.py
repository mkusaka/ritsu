"""Print (never submit) the ordered GitHub Actions commands for the opt-in candidate."""
import argparse
import re
import shlex

from baseline import CANDIDATES, CONFIRMATION_ARMS, CONFIRMATION_CELLS, DEPTH_ARMS, TAILS

ARMS = ','.join(('ritsu', 'tokio', *CANDIDATES))
SOAK_ARMS = '["candidate","candidate-owned"]'
RUNNERS = ('ubuntu-24.04', 'github-arm64')  # Unconditionally free hosted runners.
STAGES = ('correctness', 'smoke', 'screens', 'diagnostics', 'paid', 'endurance')
TAIL = '|'.join(case[0] for case in TAILS)
SMALL = 'even-paced|busy-worker|busy-worker-paced|(single|burst)-5000(-64)?'


def plan(ref, sha, stage):
    def job(workflow, **inputs):
        fields = [arg for key, value in inputs.items() for arg in ('-f', f'{key}={value}')]
        print(shlex.join(['gh', 'workflow', 'run', f'{workflow}.yml', '--ref', ref, *fields]))

    def screen(runner, groups, **kwargs):
        inputs = dict(checks='false', runtimes=ARMS, runner=runner, groups=groups, rounds=5, window=10000)
        job('prototype', **(inputs | kwargs))

    def protocol(runner, work, **kwargs):
        for layout in CANDIDATES.values():
            screen(runner, '[]', protocol_candidate=sha, protocol_prototype='true', protocol_work=work,
                   candidate_layout=layout, **kwargs)

    if stage == 'correctness':
        print('# First: verify the workflow checkout SHA, API, admission/shutdown, and the rollback prerequisite.')
        job('ci', full='true', audit='true')
        job('macos')
        for runner in RUNNERS:
            screen(runner, '[]', checks='true')
        job('system-models')
        job('fuzz', seconds=60)
        for part in range(7):
            job('deep-checks', part=part)
        print('# Review both audits, native x64/ARM ring and Windows fallback, source/proof gaps and API summaries.')
        print('# Public-only: repeat API, admission/shutdown and exact non-merge rollback on the public replacement.')
    elif stage == 'smoke':
        print('# Only after correctness. Plumbing only; do not use these runs for verdicts.')
        for runner in RUNNERS:
            screen(runner, '["swap","quota"]', hosts='[1]', rounds=1, window=1000)
            protocol(runner, 'smoke', hosts='[1]', rounds=1)
        for layout in CANDIDATES.values():
            job('multicore', work='rehearse', candidate='true', candidate_layout=layout, commit=sha)
        job('core-soak', arms=SOAK_ARMS, seconds=60)
    elif stage == 'screens':
        print('# After the smokes; finish and review x64 before starting ARM64. Shared is the main candidate.')
        print('# Owned is a separate 8+ worker alternative. Smaller runs probe correctness or calibrate depth.')
        for runner, overload_workers in zip(RUNNERS, (1, 2), strict=True):
            print(f'# {runner}: tail, 2-worker quiet/lifecycle, and actual CPU quota (check throttle counters).')
            screen(runner, '["swap","quota"]')
            screen(runner, '["swap"]', workers=8, only='idle-.*|lifecycle')
            screen(runner, '["micro"]', only='memory-.*|spawn-.*|ping-pong-.*|channel-.*')
            screen(runner, '["any"]', only=f'{TAIL}|{SMALL}|blocked-worker(-first|-series)?|closed-(64|5000)-64')
            screen(runner, '["any"]', runtimes=','.join(CONFIRMATION_ARMS), rounds=8, only=CONFIRMATION_CELLS)
            screen(runner, '["any"]', runtimes=','.join(DEPTH_ARMS), rounds=8, workers=overload_workers,
                   only='closed-(83|125)-64' if overload_workers == 1 else 'closed-(166|250)-64')
            for arm in CANDIDATES:
                screen(runner, '["overload"]', hosts='[1]', rounds=1, workers=overload_workers,
                       runtimes=f'ritsu,tokio,{arm}')
            for work in ('protocol', 'memory', 'overload'):
                protocol(runner, work)
        print('# Also replay native H2 smoke, protocol regressions, duplex write deadline, WS handoff and local executor tests.')
    elif stage == 'diagnostics':
        print('# Follow a confirmed miss; traced windows do not pass the timing gates.')
        job('dissect', runtimes=ARMS, only='one-long-in-200|busy-worker|blocked-worker|one-worker-paced|one-worker-closed', rounds=5)
        for runner in RUNNERS:
            screen(runner, '["quota-trace","busy-trace"]', rounds=1, window=2000)
        print('# Reserve separate artifact directories for the one-CPU and ARM tail follow-ups.')
    elif stage == 'paid':
        print('# Cost: only for the independently qualified layout, after free screens and depth calibration; require approval.')
        for layout in CANDIDATES.values():
            job('multicore', work='spread', machines='arm64', candidate='true', candidate_layout=layout, commit=sha)
            job('multicore', work='set', machines='both', candidate='true', candidate_layout=layout, commit=sha)
    elif stage == 'endurance':
        print('# After earlier gates; restart from correctness if scheduler or driver source changes.')
        job('core-soak', arms=SOAK_ARMS, seconds=9000)
        print('# Following commands are public-path replays; the opt-in ref exercises the present runtime here.')
        job('duplex', seconds=360)
        job('demo', seconds=300, clients=4, restarts=10)
        job('native-soak')
        job('recovery-soak')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('ref', help='immutable published candidate ref')
    parser.add_argument('sha', help='full SHA of that ref')
    parser.add_argument('--stage', choices=(*STAGES, 'all'), default='all')
    args = parser.parse_args()
    if not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', args.sha):
        parser.error('expected a full 40- or 64-digit lowercase commit ID')
    for stage in STAGES if args.stage == 'all' else (args.stage,):
        print(f'\n# === {stage} / {args.sha} ===')
        plan(args.ref, args.sha, stage)


if __name__ == '__main__':
    main()
