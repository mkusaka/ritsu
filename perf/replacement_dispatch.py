"""Print (never submit) the ordered GitHub Actions commands for the opt-in candidate. Needs Python 3.10 or newer."""
import argparse
import re
import shlex

from baseline import (
    CANDIDATE, CANDIDATES, CONFIRMATION_ARMS, CONFIRMATION_CELLS, DEPTH_ARMS, REPEAT, SCREEN_ROUNDS, STAGE1_HOSTS,
    SINGLE_CELLS, SINGLE_MAX_HOSTS, SINGLE_VOTES, STAGE2_HOSTS, TAIL_BUSY_HOSTS, TAILS,
)

from replacement_restarts import MIN_HOSTS, RESTART_ROUNDS, WINDOW_MS

ARMS = ','.join(('ritsu', 'tokio', CANDIDATE))  # Own queues are an arm of the paid cells only.
SINGLE_ARMS = f'{ARMS},{REPEAT},{CANDIDATE}@again'
SINGLE_ONLY = 'single-5000(-64)?'
SOAK_ARMS = '["candidate"]'
RUNNERS = ('ubuntu-24.04', 'github-arm64')  # Unconditionally free hosted runners.
STAGES = ('correctness', 'smoke', 'stage1', 'stage2', 'diagnostics', 'paid', 'endurance')
TAIL = '|'.join(case[0] for case in TAILS if case[0] != 'tail-busy')


def hosts(count):
    return str(list(range(1, count + 1))).replace(' ', '')


def plan(ref, sha, stage, *, top_up=None, restarts=None):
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
        if restarts:
            runner, first, scene = restarts
            if runner not in RUNNERS or first < 1 or scene not in SINGLE_CELLS:
                raise ValueError('restart confirmation needs a free runner, next unused confirmation slot and single-arrival cell')
            screen(runner, '["any"]', runtimes=f'ritsu,{REPEAT},{CANDIDATE},{CANDIDATE}@again', only=scene,
                   hosts=str(list(range(first, first + MIN_HOSTS))).replace(' ', ''), rounds=RESTART_ROUNDS, window=WINDOW_MS)
            return
        if top_up:
            runner, start, votes_short, votes_wide = top_up
            if runner not in RUNNERS or not STAGE1_HOSTS < start <= SINGLE_MAX_HOSTS + 1 or not all(
                    0 <= n < start for n in (votes_short, votes_wide)):
                raise ValueError('use the next unused host slot and both cells’ vote counts on that runner')
            deficits = {scene: SINGLE_VOTES - n for scene, n in zip(SINGLE_CELLS, (votes_short, votes_wide), strict=True)
                        if n < SINGLE_VOTES}
            needed = min(SINGLE_MAX_HOSTS + 1 - start, min(deficits.values(), default=0))
            if needed > 0:
                screen(runner, '["any"]', runtimes=SINGLE_ARMS, only='|'.join(deficits),
                       hosts=str(list(range(start, start + needed))).replace(' ', ''), rounds=SCREEN_ROUNDS)
            else:
                print('# No more hosts: both cells have nine votes or the 20-host cap was reached.')
            return
        for runner in RUNNERS:
            paired(runner, '["any"]', STAGE1_HOSTS, only='burst-5000(-64)?')
            paired(runner, '["any"]', STAGE1_HOSTS, runtimes=SINGLE_ARMS, only=SINGLE_ONLY)
            paired(runner, '["any"]', STAGE1_HOSTS, runtimes=','.join(DEPTH_ARMS), workers=1, only='closed-(83|125)-64')
        paired('github-arm64', '["any"]', 1, runtimes=SINGLE_ARMS, only=SINGLE_ONLY, arm_stable_confirmation='true')
        print('# If fewer than nine votes in either single cell, print a follow-up with --stage stage1 --top-up RUNNER NEXT_SLOT VOTES VOTES_64.')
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
        print('# ARM64 spread remains open: the workflow refuses qualifying many-core ARM64; see docs/multicore.md.')
        for layout in CANDIDATES.values():
            job('multicore', work='set', machines='x64', candidate='true', candidate_layout=layout, commit=sha)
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
    parser.add_argument('--top-up', nargs=4, metavar=('RUNNER', 'NEXT_SLOT', 'VOTES', 'VOTES_64'),
                        help='plan only the missing single-arrival host slots on one runner')
    parser.add_argument('--restart-confirm', nargs=3, metavar=('RUNNER', 'FIRST_SLOT', 'CELL'),
                        help='print three fresh-process confirmation jobs; the judge retains hosts by exact model')
    args = parser.parse_args()
    if (args.top_up or args.restart_confirm) and (args.stage != 'stage1' or (args.top_up and args.restart_confirm)):
        parser.error('choose at most one of --top-up and --restart-confirm, only for stage1')
    if not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', args.sha):
        parser.error('expected a full 40- or 64-digit lowercase commit ID')
    for stage in STAGES if args.stage == 'all' else (args.stage,):
        print(f'\n# === {stage} / {args.sha} ===')
        try:
            top_up = (args.top_up[0], *map(int, args.top_up[1:])) if args.top_up else None
            restart = args.restart_confirm
            restarts = (restart[0], int(restart[1]), restart[2]) if restart else None
            plan(args.ref, args.sha, stage, top_up=top_up, restarts=restarts)
        except ValueError as error:
            parser.error(str(error))


if __name__ == '__main__':
    main()
