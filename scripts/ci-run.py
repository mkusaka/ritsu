"""Run several CI suites in one job and report each of them by name.

    python3 scripts/ci-run.py [--full] [--audit] [--red] SUITE...

Every suite runs, even if another one fails. Suites of a group that may share the
processors run at the same time, the other groups one after another. A suite that
passed with the same inputs since the decision is skipped. The results go into
the output "record", which names the cache entry that stores them.
See docs/ci.md and scripts/ci-select.py.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import runpy
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import threading

ROOT = Path(__file__).resolve().parents[1]
MINUTES = 45


def groups(suites, rules):
    """The suites in the order of their groups."""
    found = {}
    for suite in suites:
        found.setdefault(rules["SUITES"][suite]["group"], []).append(suite)
    return found


def execute(command, environment, log=None, minutes=MINUTES, root=ROOT):
    """Run one suite. A suite that hangs must not take the results of the others with it."""
    start = time.monotonic()
    process = subprocess.Popen(command, cwd=root, env=environment, stdout=log, stderr=subprocess.STDOUT if log else None,
                               start_new_session=os.name == "posix")
    try:
        code = process.wait(minutes * 60)
    except subprocess.TimeoutExpired:
        if os.name == "posix":
            os.killpg(process.pid, signal.SIGKILL)
        else:
            process.kill()
        process.wait()
        code = "timeout"
    return code, time.monotonic() - start


def command(suite, audit, opened):
    # Windows would look for a bash of its own first.
    run = [shutil.which("bash") or "bash", "scripts/check.sh", suite]
    if not audit:
        return run
    return ["strace", "-f", "-y", "-qq", "--seccomp-bpf", "-e", "trace=open,openat", "-e", "status=successful", "-o", str(opened), *run]


def run_all(suites, rules, options, environment):
    """Run the suites and return the exit code and the seconds of each."""
    results = {}
    with tempfile.TemporaryDirectory() as folder:
        def one(suite, shared):
            own, log = dict(environment, RITSU_SUITE=suite), None
            if rules['SUITES'][suite].get('proves'):
                # Parallel suites share one machine, not a CPU pool per suite.
                own['RITSU_PROOF_JOBS'] = str(max(1, (os.cpu_count() or 1) // width))
            if rules["SUITES"][suite]["group"] == "miri":
                # Cargo lets only one build at a time use a target directory.
                own["CARGO_TARGET_DIR"] = str(ROOT / ".tools" / f"target-{suite}")
            if not suite.startswith("weak-"):
                # With this verifier other suites would repeat every weak-memory check.
                own.pop("IRC11_VERUS", None)
            traced = options.audit and suite in rules["AUDITED"]
            opened = Path(folder) / f"{suite}.opened"
            if shared:
                log = open(Path(folder) / f"{suite}.log", "wb")
            else:
                print(f"::group::{suite}", flush=True)
            code, seconds = execute(command(suite, traced, opened), own, log)
            if traced and code == 0:
                code = subprocess.run([sys.executable, "scripts/ci-select.py", "--audit", suite, str(opened)], cwd=ROOT,
                                      stdout=log, stderr=subprocess.STDOUT if log else None).returncode
            if log:
                log.close()
            return code, seconds

        for group, names in groups(suites, rules).items():
            width = min(rules["width"](group, options.full), len(names))
            if width == 1:
                for suite in names:
                    results[suite] = one(suite, False)
                    print(f"::endgroup::\n{line(suite, *results[suite])}", flush=True)
                continue
            print(f"Running {width} at a time: {', '.join(names)}", flush=True)
            with ThreadPoolExecutor(width) as pool:
                for suite, task in [(s, pool.submit(one, s, True)) for s in names]:
                    results[suite] = task.result()
                    print(f"::group::{suite}", flush=True)
                    with open(Path(folder) / f"{suite}.log", "rb") as log:
                        shutil.copyfileobj(log, sys.stdout.buffer)
                    print(f"\n::endgroup::\n{line(suite, *results[suite])}", flush=True)
    return results


def line(suite, code, seconds):
    return f"{suite} {'passed' if code == 0 else f'FAILED (exit {code})'} in {seconds:.0f} s"


def publish(name, text):
    if path := os.environ.get(name):
        with open(path, "a") as file:
            file.write(text + "\n")


def resident():
    """Linux RSS in pages, summed over each process and its descendants."""
    children, rss = {}, {}
    for path in Path('/proc').glob('[0-9]*/stat'):
        try:
            fields = path.read_text(errors='replace').rsplit(')', 1)[1].split()
        except OSError:  # Processes can exit during a sample.
            continue
        pid = int(path.parent.name)
        children.setdefault(int(fields[1]), []).append(pid)
        rss[pid] = int(fields[21])

    def total(pid):
        return rss.get(pid, 0) + sum(total(child) for child in children.get(pid, ()))
    return total


def monitor(events, stop, report):
    """Follow verifier processes even when the suite buffers its output."""
    peak, active, counts, rest = 0, {}, {}, ''
    pages = 1048576 // os.sysconf('SC_PAGE_SIZE')
    with events.open() as stream, report.open('w') as log:
        def emit(line):
            print(line, flush=True)
            print(line, file=log, flush=True)
            publish('GITHUB_STEP_SUMMARY', line)

        emit('| Check | Seconds | Exit | Peak tree RSS MiB | Job peak so far MiB |\n|---|---:|---:|---:|---:|')
        while True:
            done = stop.wait(0.1)
            total = resident()
            peak = max(peak, total(os.getpid()) // pages)
            for line in stream:
                # Linux shows an append page by page, so a read can end inside of a line.
                line, rest = rest + line, ''
                if not line.endswith('\n'):
                    rest = line
                    continue
                pid, action, info = line.strip().split(' ', 2)
                if action == 'start':
                    counts[info] = counts.get(info, 0) + 1
                    active[int(pid)] = (f'{info} #{counts[info]}', 0)
                else:
                    name, high = active.pop(int(pid))
                    seconds, code = info.split()
                    emit(f'| `{name}` | {seconds} | {code} | {high or "unsampled"} | {peak} |')
            for pid, (name, high) in active.items():
                active[pid] = name, max(high, total(pid) // pages)
            if done:
                if rest:
                    raise ValueError(f'unfinished verifier record: {rest!r}')
                emit(f'\nJob peak summed RSS: {peak} MiB (100 ms samples; shared pages count per process).\n')
                return


def main(arguments, rules):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("suites", nargs="+")
    parser.add_argument("--full", action="store_true", help="repeat suites that passed with the same inputs")
    parser.add_argument("--audit", action="store_true", help="compare the files that a suite opens with its inputs")
    parser.add_argument("--red", action="store_true", help="say since when a failed suite fails")
    options = parser.parse_args(arguments)
    source = rules["Tree"](rules["tree"](), lambda path: (ROOT / path).read_text(errors="replace"))
    # The job may test a newer commit than the one that chose its suites.
    suites = [s for s in options.suites if s in rules["SUITES"]]
    for suite in set(options.suites) - set(suites):
        print(f"::notice::This commit has no suite {suite}")
    if not suites:
        return 0
    keys = rules["keys"](source)
    known = rules["known_passes"]({s: keys[s] for s in suites})
    skipped = [s for s in suites if s in known and not options.full and not rules["SUITES"][s].get("always")]
    output = ROOT / ".tools/ci-out"
    output.mkdir(parents=True, exist_ok=True)
    # The suites do not need the token.
    environment = {k: v for k, v in os.environ.items() if k not in ("GITHUB_TOKEN", "GH_TOKEN")} | {"RITSU_CI_OUT": str(output)}
    if options.full:
        environment["RITSU_PROOF_FRESH"] = "1"
    pending = [s for s in suites if s not in skipped]
    if sys.platform == 'linux' and any(rules['SUITES'][s].get('proves') for s in pending):
        with tempfile.TemporaryDirectory() as folder, ThreadPoolExecutor(1) as pool:
            events, stop = Path(folder) / 'events', threading.Event()
            events.touch()
            environment['RITSU_VERUS_EVENTS'] = str(events)
            watcher = pool.submit(monitor, events, stop, output / 'verus-times.md')
            try:
                results = run_all(pending, rules, options, environment)
            finally:
                stop.set()
                watcher.result()
    else:
        results = run_all(pending, rules, options, environment)
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout.strip()
    rows = [f"| {s} | {'passed' if results[s][0] == 0 else '**failed**'} | {results[s][1]:.0f} |" if s in results
            else f"| {s} | passed before with the same inputs | |" for s in suites]
    publish("GITHUB_STEP_SUMMARY", "\n".join([f"Tested {commit[:12]}", "", "| Suite | Result | Seconds |", "| --- | --- | ---: |", *rows]) + "\n")
    if results:
        job = "-".join(os.environ.get(n, "0") for n in ("GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT")) + f"-{suites[0]}"
        publish("GITHUB_OUTPUT", "record=" + rules["record_name"](commit, job, {s: (code == 0, keys[s]) for s, (code, _) in results.items()}))
    failed = [s for s, (code, _) in results.items() if code != 0]
    for suite in failed:
        print(f"::error title={suite} failed::{line(suite, *results[suite])}")
        if suite in known:
            message = f"{suite} failed with inputs that passed before. Add the missing input to scripts/ci-select.py, or fix the unstable check."
            print(f"::error title=Selection would have skipped this failure::{message}")
            publish("GITHUB_STEP_SUMMARY", f"- {message}")
    if failed and options.red:
        try:
            subprocess.run(["git", "fetch", "-q", "--unshallow", "--filter=blob:none", "origin", commit], cwd=ROOT)
            publish("GITHUB_STEP_SUMMARY", report := rules["red"](source, failed))
            print(report)
        except (OSError, KeyError, ValueError, subprocess.CalledProcessError) as error:
            print(f"No history of the failures: {error}", file=sys.stderr)
    return int(bool(failed))


if __name__ == "__main__":
    sys.path.insert(0, str(ROOT / "scripts"))
    sys.exit(main(sys.argv[1:], runpy.run_path(str(ROOT / "scripts/ci-select.py"))))
