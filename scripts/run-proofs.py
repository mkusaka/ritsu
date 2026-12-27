"""Run independent Verus roots concurrently and keep each diagnostic log together."""
from concurrent.futures import ThreadPoolExecutor, as_completed
import os
from pathlib import Path
import subprocess
import sys
import time


def command(path):
    # These templates receive their executable bodies from Rust source.
    if path.parent == Path("crates/ritsu/proofs") and path.stem in {
        "process", "vacancy", "shutdown"
    }:
        return [sys.executable, f"scripts/{path.stem}-proof.py"]
    return [os.environ.get("VERUS") or ".tools/verus-x86-linux/verus", str(path)]


def verify(path):
    start = time.monotonic()
    result = subprocess.run(command(path), stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return result.returncode, result.stdout, time.monotonic() - start


def run(paths, jobs):
    if not paths or jobs < 1:
        raise ValueError("Expected proof roots and a positive job count")
    start = time.monotonic()
    failures = []
    with ThreadPoolExecutor(max_workers=jobs) as pool:
        runs = {pool.submit(verify, path): path for path in paths}
        for task in as_completed(runs):
            path = runs[task]
            code, log, elapsed = task.result()
            print(f"Checking {path}", flush=True)
            sys.stdout.buffer.write(log)
            sys.stdout.buffer.flush()
            print(f"Finished {path} in {elapsed:.2f}s (exit {code})", flush=True)
            if code:
                failures.append(path)
    print(f"Verified {len(paths) - len(failures)}/{len(paths)} roots in "
          f"{time.monotonic() - start:.2f}s with {jobs} workers")
    for path in sorted(failures):
        print(f"Failed proof root: {path}", file=sys.stderr)
    return int(bool(failures))


if __name__ == "__main__":
    default = "2" if os.getenv("GITHUB_ACTIONS") == "true" else "1"
    sys.exit(run([Path(arg) for arg in sys.argv[1:]], int(os.getenv("RITSU_PROOF_JOBS", default))))
