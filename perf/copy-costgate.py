#!/usr/bin/env python3
"""Use the costgate lane's pinned capture code for paired copy/clone trials."""
import argparse
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

PROBE = runpy.run_path(str(Path(__file__).with_name("copy-sites.py")))
ROOT = PROBE["ROOT"]
GATE_REF = "e3da1d8125df037ea75bf113491922a29f5cfaed70c0b7da01c11bd04c64a76a"
GATE_FILES = ("perf/costgate.py", "perf/cost-map.py", "perf/connmem/Cargo.toml",
              "perf/connmem/Cargo.lock", "perf/connmem/src/bin/cost_work.rs",
              "perf/connmem/src/cost_gate.rs")
CELLS = {"h1-borrow-shutdown": ("h1-reuse-1", "h1-reuse-10", "h1-reuse-body")}


def archive(directory):
    directory.mkdir()
    with tempfile.TemporaryFile() as tar:
        PROBE["run"]("git", "archive", "HEAD", stdout=tar)
        tar.seek(0)
        PROBE["run"]("tar", "-xf", "-", "-C", directory, stdin=tar)
    for name in GATE_FILES:
        with (directory / name).open("wb") as stream:
            PROBE["run"]("git", "show", f"{GATE_REF}:{name}", stdout=stream)


def build(directory, work):
    gate = runpy.run_path(str(directory / "perf/costgate.py"))
    os.environ["COST_TOOLCHAIN"] = gate["RUST"]
    m = gate["MAP"]
    binary = m["build"](directory, work, gate=True)
    plain = binary.parent / "plain" / binary.name
    plain.parent.mkdir()
    shutil.copyfile(binary, plain)
    plain.chmod(0o755)
    counted = m["build"](directory, work, counted=True, gate=True)
    code = m["disassemble"](gate["text"]("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", plain).splitlines())
    return gate, plain, counted, code


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trial", choices=CELLS)
    args = parser.parse_args()
    revision = PROBE["run"]("git", "rev-parse", "HEAD", stdout=subprocess.PIPE).stdout.strip()
    print(f"# product={revision} costgate={GATE_REF}", flush=True)
    with tempfile.TemporaryDirectory(prefix="copy-costgate-") as temporary:
        work = Path(temporary)
        base, variant = work / "base", work / "variant"
        archive(base)
        archive(variant)
        patch = ROOT / "perf/copy-trials" / f"{args.trial}.patch"
        subprocess.run(["git", "apply", patch], cwd=variant, check=True)
        arms = {label: build(directory, work / label) for label, directory in
                (("control", base), ("intervention", variant))}
        scratch = work / "sample"
        scratch.mkdir()
        (scratch / "input").write_bytes(b"test")
        print("round\tarm\top\tcore\tinstructions\trmw\tsyscalls\tallocations\treallocations\tbytes")
        for index in range(3):
            for op in CELLS[args.trial]:
                for core in ("ritsu", "proto-lazy"):
                    labels = reversed(arms) if index % 2 else iter(arms)
                    for label in labels:
                        gate, plain, counted, code = arms[label]
                        values, _ = gate["capture"](plain, counted, code, scratch, op, core)
                        print(index + 1, label, op, core, *(values[u] for u in gate["UNITS"]),
                              sep="\t", flush=True)


if __name__ == "__main__":
    main()
