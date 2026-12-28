"""Run guarded iRC11 storage checks in isolated scratch trees."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "crates/verus-memory/check-controls.sh"
# The controls edit their copies in place, and macOS wants a suffix after -i.
PORTABLE = """if [[ $(uname) == Darwin ]]; then
    sed() { if [[ $1 == -i ]]; then shift; command sed -i '' "$@"; else command sed "$@"; fi; }
fi
"""
GUARD = 'if [[ -n "${IRC11_VERUS:-}" ]]; then'


def cases(source):
    result = []
    block = None
    for index, line in enumerate(source.splitlines(), 1):
        if block is None:
            if line == GUARD:
                block = []
                start = index
            elif "IRC11_VERUS" in line:
                raise ValueError(f"unrecognized weak check at {index}")
        elif line == "fi":
            body = "\n".join(block) + "\n"
            if '"$IRC11_VERUS"' not in body:
                raise ValueError(f"missing verifier at {start}")
            result.append((start, body))
            block = None
        elif line and not line.startswith(" "):
            raise ValueError(f"unexpected top-level statement at {index}")
        else:
            block.append(line)
    if block is not None or not result:
        raise ValueError("missing or unterminated storage checks")
    return result


def partition(groups, shard):
    if shard == "all":
        return groups
    if shard not in ("even", "odd") or len(groups) < 2:
        raise ValueError("Expected even and odd storage shards with at least one case each")
    return groups[int(shard == "odd")::2]


def run(case):
    line, body = case
    start = time.monotonic()
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as tmp:
        # Older cases copy only the file they mutate. Seed a clean
        # fixture instead of inheriting mutations from a preceding case.
        if 'cp -r crates/verus-memory/{src,proofs,irc11}' not in body:
            body = 'cp -r crates/verus-memory/{src,proofs,irc11} "$tmp/"\n' + body
        env = dict(os.environ, tmp=tmp)
        # Debug iRC11 needs a larger compiler thread stack to diagnose
        # the measured_cycle negative control. Keep the proof limits.
        env.setdefault("RUST_MIN_STACK", str(64 * 1024 * 1024))
        result = subprocess.run(
            ["bash", "-euo", "pipefail", "-c", PORTABLE + body], cwd=ROOT,
            env=env, text=True,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        )
    return line, result.returncode, result.stdout, time.monotonic() - start


def check(groups, workers):
    failed = []
    with ThreadPoolExecutor(max_workers=workers) as pool:
        for line, status, output, elapsed in pool.map(run, groups):
            print(f"Storage guard at line {line} ({elapsed:.2f}s, exit {status})")
            print(output, end="", flush=True)
            if status:
                failed.append(line)
    print(f"Checked {len(groups)} storage groups. Failed lines: {failed}")
    return int(bool(failed))


if __name__ == "__main__":
    if not os.access(os.environ.get("IRC11_VERUS", ""), os.X_OK):
        raise SystemExit("Set IRC11_VERUS to the executable weak verifier")
    (ROOT / ".tools").mkdir(exist_ok=True)
    groups = cases(SOURCE.read_text())
    share = os.getenv("RITSU_WEAK_SHARD", "all")
    selected = partition(groups, share)
    print(f"Shard {share}: {len(selected)} of {len(groups)} storage groups", flush=True)
    raise SystemExit(check(selected, int(os.getenv("RITSU_STORAGE_JOBS", "2"))))
