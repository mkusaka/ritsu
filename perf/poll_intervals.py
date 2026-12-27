"""Compare busy-worker polling intervals on disposable Linux release builds."""
import json
import shutil
import sys
import subprocess
import tempfile
from pathlib import Path

import defaults


def build(root, target, inline):
    subprocess.run([
        "cargo", "+stable", "build", "--locked", "--release",
        "--manifest-path", "perf/Cargo.toml", "--target-dir", str(target),
        *(["--features", "inline-readiness"] if inline else []),
        "--bin", "defaults_server", "--bin", "defaults_client",
    ], cwd=root, check=True)


def run(root):
    cpus = defaults.cpu_sets()
    print(f"Server CPUs {cpus[0]}, client CPUs {cpus[1]}", flush=True)
    worker = root / "crates/ritsu/src/io/worker.rs"
    source = worker.read_text()
    original = "const PATIENCE: Duration = Duration::from_micros(50);"
    if source.count(original) != 1:
        raise ValueError("review default polling interval")
    target = root / "poll-build"
    edges = sys.argv[1:] == ["edges"]
    if sys.argv[1:] and not edges:
        raise ValueError("expected no arguments or edges")
    intervals = [50, "inline"] if edges else [50, 25, 100]
    for micros in intervals:
        value = 50 if micros == "inline" else micros
        worker.write_text(source.replace(original, original.replace("50", str(value))))
        build(root, target, micros == "inline")
        directory = root / str(micros)
        directory.mkdir()
        for binary in ("defaults_server", "defaults_client"):
            shutil.copy2(target / "release" / binary, directory / binary)
    variants = [*intervals, "tokio"]
    for n in range(9 if edges else 8):
        cases = [c for c in defaults.GROUPS["throughput"] if c["conns"] == 1000]
        if n % 2:
            cases.reverse()
        for case in cases:
            for interval in variants:
                tokio = interval == "tokio"
                defaults.BIN = root / ("50" if tokio else str(interval))
                label = "tokio" if tokio else "mutex-worker"
                row = defaults.sample(case, label, cpus, 500, 2000)
                if not tokio and row["polling"] != 2:
                    raise RuntimeError("worker driver unavailable")
                record = dict(case, variant=str(interval), round=n, **row)
                print("POLL_SAMPLE", json.dumps(record, sort_keys=True), flush=True)
        variants.append(variants.pop(0))


if __name__ == "__main__":
    repo = Path(__file__).resolve().parents[1]
    with tempfile.TemporaryDirectory() as directory:
        archive = Path(directory) / "src.tar"
        subprocess.run(["git", "archive", "-o", str(archive), "HEAD"], cwd=repo, check=True)
        subprocess.run(["tar", "-xf", str(archive)], cwd=directory, check=True)
        run(Path(directory))
