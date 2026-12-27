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
    inlining = sys.argv[1:] == ["inlining"]
    checkpoints = sys.argv[1:] == ["checkpoints"]
    if sys.argv[1:] and not (edges or checkpoints or inlining):
        raise ValueError("expected no arguments, edges, checkpoints or inlining")
    intervals = [50, "inline"] if edges else [50, 25, 100]
    if checkpoints:
        intervals = [50, "inner"]
    if inlining:
        intervals = [50, "inlined"]
    for micros in intervals:
        if micros == "inlined":
            for name, methods in [
                ("io.rs", ("read(", "write(", "read_exact(", "write_all(")),
                ("io/readiness.rs", ("run<R>(", "read_with<R>(", "write_with<R>(")),
                ("io/transfer.rs", ("read_exact<", "write_all<")),
            ]:
                path = root / "crates/ritsu/src" / name
                lines = path.read_text().splitlines(keepends=True)
                output = []
                for line in lines:
                    if any("async fn " + method in line for method in methods):
                        output.append("#[inline]\n")
                    output.append(line)
                path.write_text("".join(output))
        if micros == "inner":
            # Only the benchmark's native streams have a guaranteed inner
            # checkpoint. Generic AsyncRead/Write still need both in production.
            transfer = root / "crates/ritsu/src/io/transfer.rs"
            code = transfer.read_text()
            statement = "            crate::coop::checkpoint().await;\n"
            if code.count(statement) != 2:
                raise ValueError("review transfer checkpoints")
            transfer.write_text(code.replace(statement, ""))
        value = micros if isinstance(micros, int) else 50
        worker.write_text(source.replace(original, original.replace("50", str(value))))
        build(root, target, micros == "inline")
        directory = root / str(micros)
        directory.mkdir()
        for binary in ("defaults_server", "defaults_client"):
            shutil.copy2(target / "release" / binary, directory / binary)
    variants = [*intervals, "tokio"]
    for n in range(9 if len(intervals) == 2 else 8):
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
