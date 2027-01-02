#!/usr/bin/env python3
"""Count the archived H2 trials; keep counting and residency separate from timing."""
import argparse
import json
import os
from pathlib import Path
import runpy
import shutil
import signal
import subprocess
import tempfile

import h2_upload2 as upload

ROOT = Path(__file__).resolve().parent.parent
BASE = "63360bf360618b0932c86aa1c71b24955517ad4943296eeb58e1cd3393017b37"
LAST = "ca2b760fdd4a2983de3698273e5c723b4b56a8e1b8f342f07bc539ff033ba4ba"
TOOLS = "ee9d3e743b2b98a60439cc1170c47c7de943bba0a4f7adb4981f7d3fd017a7bf"
HARNESS = ("perf/connmem/Cargo.toml", "perf/connmem/Cargo.lock",
           "perf/connmem/src/bin/cost_work.rs", "perf/connmem/src/body_work.rs")
LABELS = ("base", "join", "cancel", "inline", "notify")
UNITS = ("arc_increments", "rmw", "instructions", "allocations", "requested_bytes")


def run(*args, **kw):
    return subprocess.run(args, cwd=ROOT, check=True, **kw)


def overlay(directory, paths):
    for name in paths:
        file = directory / name
        file.parent.mkdir(parents=True, exist_ok=True)
        with file.open("wb") as out:
            run("git", "show", f"{TOOLS}:{name}", stdout=out)


def subjects():
    revisions = upload.git('rev-list', '--first-parent', '--reverse', f'{BASE}..{LAST}').decode().splitlines()
    return dict(zip(LABELS, (BASE, *revisions), strict=True))


def checked(output, n):
    if output.splitlines()[-1:] != [f"ok,ritsu,h2-native,{n}"]:
        raise ValueError("missing verified native upload receipt")


def allocations(binary, trace, n):
    trace.unlink(missing_ok=True)
    out = run("valgrind", "-q", "--tool=dhat", "--error-exitcode=97", f"--dhat-out-file={trace}",
              binary, "ritsu", "h2-native", str(n), capture_output=True, text=True, timeout=120)
    checked(out.stdout, n)
    data = json.loads(trace.read_text())
    if data["mode"] != "heap" or not data["pps"]:
        raise ValueError("missing DHAT allocation profile")
    return {name: sum(row[key] for row in data["pps"]) for name, key in
            (("allocations", "tbk"), ("requested_bytes", "tb"))}


def keep_image(image, directory):
    directory.mkdir()
    return Path(shutil.copy2(image, directory / image.name))


def counts(work, output, revisions):
    overlay(work, ("perf/copy-sites.py", "perf/copy_sites.c", "perf/cost-map.py"))
    probe = runpy.run_path(str(work / "perf/copy-sites.py"))
    images = {}
    for arm, rev in revisions.items():
        src = work / arm
        upload.prepare(src, arm, "plain")
        overlay(src, HARNESS)
        plain = probe["build"](src / "plain", "plain", src)
        arc = probe["build"](src / "arc", "arcs", src)
        asm = run("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", plain,
                  capture_output=True, text=True).stdout.splitlines()
        code = probe["MAP"]["disassemble"](asm)
        if not code:
            raise ValueError(f"missing ordinary-release code for {rev}")
        images[arm] = (keep_image(plain, work / (arm + "-plain")),
                       keep_image(arc, work / (arm + "-arc")), code)
        shutil.rmtree(src)
    images["duplicate"] = images["base"]
    n = 32
    trace = work / "events"
    with (output / "counts.jsonl").open("w", buffering=1) as out:
        for turn in range(3):
            arms = reversed(images) if turn % 2 else iter(images)
            for arm in arms:
                plain, arc, code = images[arm]
                for size in ((2 * n, n) if turn % 2 else (n, 2 * n)):
                    events = probe["capture"](arc, trace, "ritsu", "h2-native", size, None)
                    clones = sum(v[0] for k, v in events.items() if k[0] == "arc-clone")
                    if not clones:
                        raise ValueError("Arc hook collected no clones")
                    work_counts = probe["capture"](plain, trace, "ritsu", "h2-native", size, code)
                    row = dict(round=turn + 1, n=size, arm=arm, revision=revisions.get(arm, BASE),
                               arc_increments=clones, instructions=sum(v[0] for v in work_counts.values()),
                               rmw=sum(v[1] for v in work_counts.values()), **allocations(plain, trace, size))
                    print(json.dumps(row), file=out)
    with (output / "counts.jsonl").open() as report, (output / "deltas.tsv").open("w") as out:
        receipts = {(r["round"], r["arm"], r["n"]): r for r in map(json.loads, report)}
        print("round", "arm", "compared_to", *UNITS, sep="\t", file=out)
        for turn in (1, 2, 3):
            for arm, previous in zip((*LABELS[1:], "duplicate"), LABELS[:-1] + ("base",), strict=True):
                delta = [receipts[turn, arm, 64][u] - receipts[turn, arm, 32][u]
                         - receipts[turn, previous, 64][u] + receipts[turn, previous, 32][u]
                         for u in UNITS]
                print(turn, arm, previous, *delta, sep="\t", file=out)


def residency(work, output):
    signal.signal(signal.SIGALRM, upload.timeout)
    images = {}
    for arm in ("cancel", "inline"):
        src = work / f"residency-{arm}"
        upload.prepare(src, arm, "heap")
        manifest = src / "perf/h2-gate/Cargo.toml"
        target = src / "target"
        env = os.environ | {"RUSTC_BOOTSTRAP": "1", "RUST_BACKTRACE": "1",
                            "RUSTFLAGS": "-Z emit-stack-sizes -Z print-type-sizes -C force-unwind-tables=yes"}
        with (output / f"{arm}-types.txt").open("w") as out:
            run("cargo", "+1.101.0", "build", "--locked", "--release", "--manifest-path", manifest,
                "--target-dir", target, env=env, stdout=out)
        image = target / "release/h2gate"
        with (output / f"{arm}-stack.txt").open("w") as out:
            run("llvm-readelf", "--stack-sizes", "--demangle", image, stdout=out)
        images[arm] = keep_image(image, work / arm)
        shutil.rmtree(src)
    with (output / "parked.jsonl").open("w", buffering=1) as out:
        failed = False
        for slots in (1, 16, 100):
            for tls in (False, True):
                for arm, image in images.items():
                    data = upload.measured(lambda: upload.plateau(image, images["cancel"], "h2", tls, 4, slots, True))
                    failed |= "error" in data
                    print(json.dumps(dict(arm=arm, tls=tls, slots=slots, **data)), file=out)
        if failed:
            raise ValueError("incomplete parked-stream heap receipts")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    revisions = subjects()
    (output / "revisions.json").write_text(json.dumps(revisions, indent=2) + "\n")
    upload.REVISIONS.update(revisions)
    os.environ["RUST_BACKTRACE"] = "1"
    with tempfile.TemporaryDirectory(prefix="h2-arcs-2-") as tmp:
        counts(Path(tmp), output, revisions)
    with tempfile.TemporaryDirectory(prefix="h2-inline-layout-") as tmp:
        residency(Path(tmp), output)


if __name__ == "__main__":
    main()
