"""Record runner provenance and machine minutes; paid ARM64 is not qualifying evidence."""
import argparse
import json
import os
import platform
from pathlib import Path
import time


def report(root, patterns, pilot):
    samples = {path for pattern in patterns for path in root.rglob(pattern)}
    if not samples:
        raise SystemExit('No sample files to review')
    seconds = 0.0
    for folder in sorted({path.parent for path in samples}):
        record = json.loads((folder / 'runner.json').read_text())
        print(f'{folder.name}: {record["arch"]} {record["environment"]}; {record["seconds"] / 60:.2f} machine minutes')
        if not pilot and record['environment'] != 'github-hosted':
            raise SystemExit(f'{folder.name}: non-GitHub runner cannot qualify')
        seconds += record['seconds']
    print(f'Total for these hosts: {seconds / 60:.2f} machine minutes (job steps).')
    if pilot:
        print('Pilot only: no qualifying verdict.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest='command', required=True)
    for name in ('start', 'finish'):
        command = commands.add_parser(name)
        command.add_argument('folder', type=Path)
    review = commands.add_parser('review')
    review.add_argument('folder', type=Path)
    review.add_argument('patterns', nargs='+')
    review.add_argument('--pilot', action='store_true')
    args = parser.parse_args()
    record = args.folder / 'runner.json'
    if args.command == 'start':
        args.folder.mkdir(parents=True, exist_ok=True)
        record.write_text(json.dumps(dict(environment=os.environ['RUNNER_ENVIRONMENT'],
                                          arch=platform.machine(), start=time.monotonic())))
    elif args.command == 'finish':
        data = json.loads(record.read_text())
        data['seconds'] = time.monotonic() - data.pop('start')
        record.write_text(json.dumps(data))
        with open(os.environ['GITHUB_STEP_SUMMARY'], 'a') as summary:
            print(f'Runner: {data["arch"]}, {data["environment"]}; {data["seconds"] / 60:.2f} machine minutes (job steps).',
                  file=summary)
    else:
        report(args.folder, args.patterns, args.pilot)


if __name__ == '__main__':
    main()
