"""Plan and authorize the bounded paid public-core qualification reservation."""
import argparse
from decimal import Decimal, ROUND_UP
import json
import os
from pathlib import Path
import re
import subprocess

REVIEW = Path('.github/qualification-free.json')
STANDARD_RATE = Decimal('.01875')
BUDGET = {'arm64': (60, 59, STANDARD_RATE), 'x64': (25, 24, Decimal('.03000'))}
CAPACITY = {
    'arm64': (('h1', 'upload'), ('h1-tls', 'fresh')),
    'x64': (('h2', '64'), ('h1', 'upload'), ('ws-tls', 'download'), ('h1-tls', 'fresh')),
}
# Price only: fixed-load measurements are outside the approval and the paid matrix.
FIXED_PROPOSAL = {'arm64': ('h2/64',), 'x64': ('h2/64', 'h1/upload')}
MAX_JOBS, MAX_MINUTES = 6, 255
FREE = {
    'correctness': {'ci.yml', 'macos.yml', 'prototype.yml', 'system-models.yml', 'fuzz.yml', 'deep-checks.yml'},
    'stage1': {'prototype.yml'},
    'stage2': {'prototype.yml'},
}


def plan(jobs, minutes):
    if jobs != MAX_JOBS or minutes != MAX_MINUTES:
        raise ValueError(f'fixed reservation needs {MAX_JOBS} jobs and {MAX_MINUTES} machine-minutes; no top-ups')
    matrix = [dict(arch=arch, host=host, minutes=cap) for arch, (cap, _, _) in BUDGET.items() for host in (1, 2, 3)]
    cap = sum(job['minutes'] * BUDGET[job['arch']][2] for job in matrix)
    if len(matrix) != jobs or sum(job['minutes'] for job in matrix) != minutes or cap > Decimal('5.70'):
        raise ValueError('matrix exceeds the approved job, minute or price envelope')
    return matrix, planned_minutes() * STANDARD_RATE, cap


def planned_minutes():
    return sum(3 * nominal for _, nominal, _ in BUDGET.values())


def run_ids(groups):
    if not isinstance(groups, dict) or groups.keys() != FREE.keys():
        raise ValueError('need run IDs for correctness, stage1 and stage2')
    found = set()
    for stage, ids in groups.items():
        if not isinstance(ids, list) or not ids:
            raise ValueError(f'missing {stage} receipts')
        for id in ids:
            if type(id) is not int or not 0 < id < 10**16 or id in found:
                raise ValueError('free run IDs must be positive, distinct integers')
            found.add(id)
    if len(found) > 128:
        raise ValueError('free receipt inventory exceeds 128 runs')


def verify(candidate, groups, review, fetch):
    run_ids(groups)
    if review.get('candidate') != candidate:
        raise ValueError('free review is missing or for another candidate SHA')
    if review.get('passing_runs') != groups:
        raise ValueError('free receipts do not match the reviewed passing inventory')
    for stage, ids in groups.items():
        paths, labels = set(), set()
        for id in ids:
            run, jobs = fetch(id)
            if run.get('head_sha') != candidate:
                raise ValueError(f'{stage} run {id} is for another candidate SHA')
            path = run.get('path', '').removeprefix('.github/workflows/')
            if path not in FREE[stage] or run.get('event') != 'workflow_dispatch':
                raise ValueError(f'{stage} run {id} is not a free-stage workflow')
            ran = [j for j in jobs if j.get('conclusion') != 'skipped']
            if run.get('status') != 'completed' or run.get('conclusion') != 'success' or not ran or any(
                    j.get('status') != 'completed' or j.get('conclusion') != 'success' for j in ran):
                raise ValueError(f'{stage} run {id} is red, unfinished or empty')
            if any(j.get('runner_group_name') != 'GitHub Actions' or 'self-hosted' in j.get('labels', []) for j in ran):
                raise ValueError(f'{stage} run {id} used a non-free runner')
            paths.add(path)
            labels.update(label for job in ran for label in job.get('labels', []))
        if paths != FREE[stage]:
            raise ValueError(f'{stage} is missing required workflow receipts')
        if stage != 'correctness' and not {'ubuntu-24.04', 'ubuntu-24.04-arm'} <= labels:
            raise ValueError(f'{stage} is missing a free Linux judge architecture')


def api_receipt(repo, id):
    def api(route, *flags):
        return json.loads(subprocess.check_output(['gh', 'api', *flags, f'repos/{repo}/{route}'], text=True))
    route = f'actions/runs/{id}'
    run = api(route)
    pages = api(f'{route}/attempts/{int(run["run_attempt"])}/jobs?per_page=100', '--paginate', '--slurp')
    jobs = [job for page in pages for job in page['jobs']]
    if not pages or len(jobs) != pages[0]['total_count'] or len({job['id'] for job in jobs}) != len(jobs):
        raise ValueError(f'incomplete job receipt for run {id}')
    return run, jobs


def source(candidate, present):
    def git(*args):
        return subprocess.check_output(['git', *args], text=True).strip()
    if candidate == present or any(not re.fullmatch(r'[0-9a-f]{40}|[0-9a-f]{64}', sha)
                                   or git('rev-parse', '--verify', sha + '^{commit}') != sha for sha in (candidate, present)):
        raise ValueError('need distinct full public candidate and predecessor commit hashes')
    if git('diff', '--name-only', present, 'HEAD', '--', 'crates', 'Cargo.toml', 'Cargo.lock', '.cargo'):
        raise ValueError('the workflow ref must carry the exact predecessor product sources')


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('command', choices=('plan', 'approve'))
    p.add_argument('--jobs', type=int, default=MAX_JOBS)
    p.add_argument('--minutes', type=int, default=MAX_MINUTES)
    p.add_argument('--candidate')
    p.add_argument('--present')
    p.add_argument('--free-runs', type=json.loads)
    a = p.parse_args(argv)
    try:
        matrix, estimate, cap = plan(a.jobs, a.minutes)
        print('Architecture | Job slots | Planned minutes/job | Hard minutes/job | Work')
        print('--- | --- | ---: | ---: | ---')
        for arch, (limit, nominal, _) in BUDGET.items():
            work = '8/12-worker spread and set, then capacity' if arch == 'arm64' else 'capacity'
            labels = ', '.join(f'{p}/{c}' for p, c in CAPACITY[arch])
            print(f'{arch} | 1, 2, 3 | {nominal} | {limit} | {work}: {labels}')
        print(f'{a.jobs} paid jobs, {planned_minutes()} planned, ≤{a.minutes} machine-minutes; '
              f'about ${estimate:.2f}, capped plan ${cap.quantize(Decimal(".01"), rounding=ROUND_UP)} at reference rates.', flush=True)
        if a.command == 'plan':
            extra = 0
            for arch, cells in FIXED_PROPOSAL.items():
                minutes = 3 * 10 * len(cells)
                extra += minutes
                print(f'Not approved: {arch} fixed load {", ".join(cells)} on slots 1–3: +{minutes} machine-minutes')
            print(f'Fixed-load proposal only: +{extra} minutes, +${extra * STANDARD_RATE:.2f} at standard rates.')
        if a.command == 'approve':
            run_ids(a.free_runs)
            if os.environ['GITHUB_RUN_ATTEMPT'] != '1':
                raise ValueError('paid qualification cannot be rerun')
            source(a.candidate or '', a.present or '')
            review = json.loads(REVIEW.read_text()) if REVIEW.is_file() else {}
            if not isinstance(review, dict) or review.get('present') != a.present:
                raise ValueError('missing free review for this predecessor')
            verify(a.candidate, a.free_runs, review, lambda id: api_receipt(os.environ['GITHUB_REPOSITORY'], id))
            approval = dict(candidate=a.candidate, present=a.present, free_runs=a.free_runs,
                            harness=os.environ['GITHUB_SHA'], run=os.environ['GITHUB_RUN_ID'])
            with open(os.environ['GITHUB_OUTPUT'], 'a') as out:
                print('matrix=' + json.dumps({'include': matrix}), 'approval=' + json.dumps(approval), sep='\n', file=out)
    except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
        p.exit(2, f'Refused: {error}\n')


if __name__ == '__main__':
    main()
