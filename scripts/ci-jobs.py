"""Snapshot all failed, cancelled, and expected-but-missing jobs in one Actions run."""
import argparse
import json
import re
import subprocess

GOOD = {'success', 'neutral', 'skipped'}
TIMESTAMP = re.compile(r'^\d{4}-\d\d-\d\dT\S+ ')
ESCAPES = re.compile(r'\x1b(?:\[[\x30-\x3f]*[\x20-\x2f]*[\x40-\x7e]|\][^\x07\x1b]*(?:\x07|\x1b\\))|[\x00-\x1f\x7f-\x9f]')
DECISIVE = re.compile(r'##\[error\]|(?:^|\s)(?:error(?:\[[^\]]+\])?:|fatal:|FAIL(?:ED)?\b|panicked at|assertion failed|Traceback \(|cancelled\b|timed out\b)', re.I)
WRAPPER = re.compile(r'Process completed with exit code|The operation was cancel[l]?ed', re.I)


def api(route, *args):
    return subprocess.check_output(['gh', 'api', *args, route], text=True, errors='replace')


def decisive(text):
    first, wrapper = [], []
    for raw in text.splitlines():
        line = TIMESTAMP.sub('', ESCAPES.sub('', raw)).strip()
        if not DECISIVE.search(line) or line.startswith(('##[group]', '##[command]', 'test result: ok.')):
            continue
        found = wrapper if WRAPPER.search(line) else first
        if line not in found and len(found) < 3:
            found.append(line)
        if len(first) == 3:
            break
    return first or wrapper


def report(route, expected, fetch=api):
    pages = json.loads(fetch(route, '--paginate', '--slurp'))
    jobs = {job['id']: job for page in pages for job in page['jobs']}
    if len(jobs) < max((page['total_count'] for page in pages), default=0):
        print('Incomplete job listing: API returned fewer distinct jobs than total_count')
        incomplete = True
    else:
        incomplete = False
    seen, pending, failed = set(), [], 0
    for job in jobs.values():
        name, conclusion = job['name'], job['conclusion']
        if conclusion != 'skipped':
            seen.add(name)
        if conclusion in GOOD:
            continue
        if job['status'] != 'completed':
            pending.append(name)
            continue
        failed += 1
        print(f'{conclusion or "no conclusion"}: {name} (job {job["id"]})')
        steps = [s['name'] for s in job.get('steps', []) if s['conclusion'] not in GOOD | {None}]
        if steps:
            print('  Steps: ' + ', '.join(steps))
        try:
            lines = decisive(fetch(route.split('/actions/')[0] + f'/actions/jobs/{job["id"]}/logs', '--allow-escape-sequences'))
        except subprocess.CalledProcessError:
            lines = []
        for line in lines or ['No decisive line in retained logs; see the job/step conclusion.']:
            print('  ' + line)
    missing = sorted(set(expected) - seen)
    for name in missing:
        print(f'missing: {name} (absent or skipped; no job log)')
    if pending:
        print('Not complete at snapshot: ' + ', '.join(pending))
    print(f'{len(jobs)} listed; {failed} unsuccessful, {len(missing)} missing against expectations, {len(pending)} unfinished.')
    return 2 if incomplete or pending else int(bool(failed or missing))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('run', type=int)
    parser.add_argument('--expect', action='append', default=[], metavar='JOB', help='expected job/matrix name from the dispatch ledger; repeat as needed')
    parser.add_argument('--repo', default='{owner}/{repo}')
    args = parser.parse_args()
    try:
        return report(f'repos/{args.repo}/actions/runs/{args.run}/jobs?per_page=100', args.expect)
    except (subprocess.CalledProcessError, OSError, ValueError, KeyError) as error:
        print(f'Could not read the job listing: {error}')
        return 2


if __name__ == '__main__':
    raise SystemExit(main())
