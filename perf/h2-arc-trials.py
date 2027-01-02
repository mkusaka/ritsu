#!/usr/bin/env python3
"""Measure each H2 product commit with one pinned, checked 16 KiB upload harness."""
import argparse
import hashlib
from pathlib import Path
import runpy
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
BASE = "36b4b857f976ed75a72353c28b630877315ae7d50ca3cbb159b15b7ab87589b4"
TOOLS = "ee9d3e743b2b98a60439cc1170c47c7de943bba0a4f7adb4981f7d3fd017a7bf"
PRODUCT = ("crates/ritsu-http/src/h2", "crates/ritsu/src/primitives.rs", "crates/ritsu/src/sync.rs")
HARNESS = ("perf/connmem/Cargo.toml", "perf/connmem/Cargo.lock",
           "perf/connmem/src/bin/cost_work.rs", "perf/connmem/src/body_work.rs")


def run(*args, **kw):
    return subprocess.run(args, cwd=ROOT, check=True, **kw)


def overlay(directory, paths):
    for name in paths:
        file = directory / name
        file.parent.mkdir(parents=True, exist_ok=True)
        with file.open("wb") as out:
            run("git", "show", f"{TOOLS}:{name}", stdout=out)


def stage(directory, rev):
    directory.mkdir()
    with tempfile.TemporaryFile() as archive:
        run("git", "archive", rev, stdout=archive)
        archive.seek(0)
        run("tar", "-xf", "-", "-C", directory, stdin=archive)
    overlay(directory, HARNESS)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("arcs", "copies", "plain"))
    args = parser.parse_args()
    chain = run("git", "log", "--first-parent", "--reverse", "--format=%H", f"{BASE}..HEAD", "--", *PRODUCT,
                capture_output=True, text=True).stdout.splitlines()
    if not chain:
        raise ValueError("no H2 product changes after the pinned repair")
    with tempfile.TemporaryDirectory(prefix="h2-arc-trials-") as tmp:
        work = Path(tmp)
        overlay(work, ("perf/copy-sites.py", "perf/copy_sites.c", "perf/cost-map.py"))
        probe = runpy.run_path(str(work / "perf/copy-sites.py"))
        images = {}
        n = 32
        for rev in (BASE, *chain):
            src = work / rev
            stage(src, rev)
            binary = probe["build"](src / "probe", args.mode, src)
            asm = run("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", binary,
                      capture_output=True, text=True).stdout.splitlines()
            code = probe["MAP"]["disassemble"](asm)
            if not code:
                raise ValueError(f"no linked code for {rev}")
            with binary.open("rb") as image:
                print(f"# arm={rev} mode={args.mode} sha256={hashlib.file_digest(image, 'sha256').hexdigest()} n={n}", flush=True)
            if args.mode == "plain":
                images[rev] = binary, code, None, {}
            else:
                frames = {pc: name for name, body in code.values() for pc in body}
                images[rev] = binary, None, probe["callers"](code), frames
        images["base-duplicate"] = images[BASE]
        if args.mode == "plain":
            print("round\tcore\top\tarm\tfunction\tinstructions/op\trmw/op")
        else:
            print("round\tcore\top\tarm\tfunction\tthread\tevent\treturn-pc\tcall-pc\tclone-site\tclone-return-pc\tcalls/op\tbytes/op")
        for turn in range(3):
            arms = reversed(images) if turn % 2 else iter(images)
            sizes = (2 * n, n) if turn % 2 else (n, 2 * n)
            for arm in arms:
                probe["measure"](images[arm], work / "events", turn + 1, "ritsu", "h2-native", arm, sizes, n)


if __name__ == "__main__":
    main()
