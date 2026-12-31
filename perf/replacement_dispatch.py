"""Print (never submit) the ordered GitHub Actions commands for the opt-in candidate. Needs Python 3.10 or newer."""
import argparse
import re
import shlex

from baseline import (
    CANDIDATE, CANDIDATES, CONFIRMATION_ARMS, CONFIRMATION_CELLS, DEPTH_ARMS, REPEAT, SCREEN_ROUNDS, STAGE1_HOSTS,
    STAGE2_HOSTS, TAIL_BUSY_HOSTS, TAILS,
)

ARMS = ','.join(('ritsu', 'tokio', CANDIDATE))  # Own queues are an arm of the paid cells only.
SOAK_ARMS = '["candidate"]'
RUNNERS = ('ubuntu-24.04', 'github-arm64')  # Unconditionally free hosted runners.
STAGES = ('correctness', 'smoke', 'stage1', 'stage2', 'diagnostics', 'paid', 'endurance')
TAIL = '|'.join(case[0] for case in TAILS if case[0] != 'tail-busy')


def hosts(count):
    return str(list(range(1, count + 1))).replace(' ', '')


def plan(ref, sha, stage):
    def job(workflow, **inputs):
        fields = [arg for key, value in inputs.items() for arg in ('-f', f'{key}={value}')]
        print(shlex.join(['gh', 'workflow', 'run', f'{workflow}.yml', '--ref', ref, *fields]))

    def screen(runner, groups, **kwargs):
        inputs = dict(checks='false', runtimes=ARMS, runner=runner, groups=groups, rounds=5, window=10000)
        job('prototype', **(inputs | kwargs))

    def paired(runner, groups, count, **kwargs):
        screen(runner, groups, hosts=hosts(count), rounds=SCREEN_ROUNDS, **kwargs)

    def protocol(work, **kwargs):
        return dict(protocol_candidate=sha, protocol_prototype='true', protocol_work=work, candidate_layout='shared', **kwargs)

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
            screen(runner, '[]', **protocol('smoke', hosts='[1]', rounds=1))
        job('multicore', work='rehearse', candidate='true', candidate_layout='shared', commit=sha)
        job('core-soak', arms=SOAK_ARMS, seconds=60)
    elif stage == 'stage1':
        print('# After the smokes. Small load and depth, shared queues only. At most six free jobs at a time.')
        print('# Before reading ARM64: python3 perf/replacement_power.py on its own rounds.')
        for runner, workers in zip(RUNNERS, (1, 2), strict=True):
            paired(runner, '["any"]', STAGE1_HOSTS, only='(single|burst)-5000(-64)?')
            paired(runner, '["any"]', STAGE1_HOSTS, runtimes=','.join(DEPTH_ARMS), workers=workers,
                   only='closed-(83|125)-64' if workers == 1 else 'closed-(166|250)-64')
    elif stage == 'stage2':
        print('# Only after stage 1 has passed on both architectures.')
        for runner, workers in zip(RUNNERS, (1, 2), strict=True):
            print(f'# {runner}: tail, CPU quota (check throttle counters) and protocols.')
            paired(runner, '["any"]', TAIL_BUSY_HOSTS, only='tail-busy')
            paired(runner, '["any"]', STAGE2_HOSTS, only=TAIL)
            paired(runner, '["swap"]', STAGE2_HOSTS, only='burst-after-rest')
            paired(runner, '["quota"]', STAGE2_HOSTS, runtimes=f'{ARMS},{REPEAT}')
            paired(runner, '[]', STAGE2_HOSTS, **protocol('protocol'))
            print(f'# {runner}: bounds of every repetition, resources and reports, on three hosts.')
            for width in (2, 8):
                screen(runner, '["swap"]', workers=width, only='idle-.*|lifecycle')
            screen(runner, '["micro"]', only='memory-.*|spawn-.*|ping-pong-.*|channel-.*')
            screen(runner, '["any"]', only='even-paced|busy-worker(-paced)?|blocked-worker(-first|-series)?|closed-(64|5000)-64')
            screen(runner, '["any"]', runtimes=','.join(CONFIRMATION_ARMS), rounds=8, only=CONFIRMATION_CELLS)
            screen(runner, '["overload"]', hosts='[1]', rounds=1, workers=workers)
            for work in ('memory', 'overload'):
                screen(runner, '[]', **protocol(work))
        print('# Also replay native H2 smoke, protocol regressions, duplex write deadline, WS handoff and local executor tests.')
    elif stage == 'diagnostics':
        print('# Follow a confirmed miss; traced windows do not pass the timing gates.')
        job('dissect', runtimes=ARMS, only='one-long-in-200|busy-worker|blocked-worker|one-worker-paced|one-worker-closed', rounds=5)
        for runner in RUNNERS:
            screen(runner, '["quota-trace","busy-trace"]', rounds=1, window=2000)
        print('# Reserve separate artifact directories for the one-CPU and ARM tail follow-ups.')
    elif stage == 'paid':
        print('# Cost: after the free screens; require approval. Own queues take part here. Only if they win at 8 and 12')
        print('# workers do they get smokes and free screens of their own.')
        job('multicore', work='rehearse', candidate='true', candidate_layout='owned', commit=sha)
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
