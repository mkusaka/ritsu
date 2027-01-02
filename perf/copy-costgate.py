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
HTTP = ("h1-reuse-1", "h1-reuse-10", "h1-reuse-body")
CELLS = {
    "h1-borrow-shutdown": HTTP,
    "h1-borrow-monitor": HTTP,
    "ws-short-unmask": ("ws-message",),
    "tls-cache-writer-waker": ("tls-record",),
    "tls-inline-write-future": ("tls-record",),
    "h1-inline-handler": HTTP,
    "h1-direct-parsed-head": HTTP,
    "ws-encode-four": ("ws-message",),
    "tls-keep-equivalent-waker": ("tls-record",),
    "tls-defer-header-copy": ("tls-record",),
    "proto-borrow-waker": ("task-spawn",),
}


def archive(directory):
    directory.mkdir()
    with tempfile.TemporaryFile() as tar:
        PROBE["run"]("git", "archive", "HEAD", stdout=tar)
        tar.seek(0)
        PROBE["run"]("tar", "-xf", "-", "-C", directory, stdin=tar)
    for name in GATE_FILES:
        with (directory / name).open("wb") as stream:
            PROBE["run"]("git", "show", f"{GATE_REF}:{name}", stdout=stream)


def add_task_spawn(source):
    path = source / "perf/connmem/src/cost_gate.rs"
    text = path.read_text()
    anchor = "    match name {\n        \"h1-first-1\""
    if text.count(anchor) != 1:
        raise ValueError("costgate operation dispatch changed")
    call = '    if name == "task-spawn" {\n        measure(|| task_spawn(n));\n        return;\n    }\n'
    path.write_text(text.replace(anchor, call + anchor) + "\n"
                    + (ROOT / "perf/copy-trials/gate-task-spawn.rs").read_text())


def build(directory, work):
    gate = runpy.run_path(str(directory / "perf/costgate.py"))
    os.environ["COST_TOOLCHAIN"] = gate["RUST"]
    m = gate["MAP"]
    binary = m["build"](directory, work, gate=True)
    plain = binary.parent / "plain" / binary.name
    plain.parent.mkdir(exist_ok=True)
    shutil.copyfile(binary, plain)
    plain.chmod(0o755)
    counted = m["build"](directory, work, counted=True, gate=True)
    code = m["disassemble"](gate["text"]("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", plain).splitlines())
    return gate, plain, counted, code


def compare(control, scratch, trial, work):
    variant = work / trial
    archive(variant)
    if trial == "proto-borrow-waker":
        add_task_spawn(variant)
    patch = ROOT / "perf/copy-trials" / f"{trial}.patch"
    subprocess.run(["git", "apply", patch], cwd=variant, check=True)
    arms = {"control": control, "intervention": build(variant, work / "variant-target")}
    for index in range(3):
        for op in CELLS[trial]:
            for core in (("proto-lazy",) if op == "task-spawn" else ("ritsu", "proto-lazy")):
                labels = reversed(arms) if index % 2 else iter(arms)
                for label in labels:
                    gate, plain, counted, code = arms[label]
                    values, _ = gate["capture"](plain, counted, code, scratch, op, core)
                    print(trial, index + 1, label, op, core, *(values[u] for u in gate["UNITS"]),
                          sep="\t", flush=True)
    shutil.rmtree(variant)


def arm_events(source):
    path = source / "perf/connmem/src/cost_gate.rs"
    text = path.read_text()
    anchor = "    gate_window(f);"
    if text.count(anchor) != 1:
        raise ValueError("costgate window hook changed")
    # Compile the same workload once more in the instrumented sysroot; do not price that build.
    path.write_text(text.replace(anchor, "    gate_events(f, &mut stdout);") + "\n"
                    + (ROOT / "perf/copy-trials/gate-window-events.rs").read_text())


def event_receipts(source, work):
    gate = runpy.run_path(str(source / "perf/costgate.py"))
    arm_events(source)
    os.environ["COST_TOOLCHAIN"] = gate["RUST"]
    command = PROBE["build"](work / "events", "gate-events", source)
    units = ("linked-copy-bytes", "arc-increments")

    def once(op, core, size, control=""):
        env = {k: v for k, v in os.environ.items() if k not in ("RITSU_COPY_SITES", "COPYGATE_CONTROL")}
        env["COST_GATE_CONTROL"] = "channel" if control == "arc" else ""
        if control == "copy":
            env["COPYGATE_CONTROL"] = "1"
        output = PROBE["run"](command, core, "gate-" + op, str(size), env=env,
                              timeout=45, stdout=subprocess.PIPE).stdout.splitlines()
        if output[-1:] != [f"ok,{core},gate-{op},{size}"]:
            raise ValueError(f"incomplete costgate execution: {core}/{op}")
        [record] = [line for line in output if line.startswith("copygate,")]
        _, copies, arcs = record.split(",")
        return int(copies), int(arcs)

    n = gate["N"]
    for core in gate["CORES"]:
        normal = once("channel", core, n)
        copied = once("channel", core, n, "copy")
        cloned = once("channel", core, n, "arc")
        if copied != (normal[0] + 32, normal[1]) or cloned != (normal[0], normal[1] + n):
            raise ValueError(f"copygate planted faults differed on {core}: {normal}, {copied}, {cloned}")
    print("round\top\tcore\t" + "\t".join(units), flush=True)
    for repeat in range(3):
        for op in ("spawn", "wake", "channel", "h1-reuse-1", "h1-reuse-body", "h2-stream", "ws-message", "tls-record"):
            for core in gate["CORES"]:
                counts = once(op, core, n)
                if op.startswith("h1-reuse-"):
                    long = once(op, core, 2 * n)
                    counts = tuple(b - a for a, b in zip(counts, long, strict=True))
                    if min(counts) < 0:
                        raise ValueError(f"inconclusive negative slope: {core}/{op}")
                print(repeat + 1, op, core, *counts, sep="\t", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("trial", choices=(*CELLS, "all", "event-receipts"))
    args = parser.parse_args()
    revision = PROBE["run"]("git", "rev-parse", "HEAD", stdout=subprocess.PIPE).stdout.strip()
    print(f"# product={revision} costgate={GATE_REF}", flush=True)
    with tempfile.TemporaryDirectory(prefix="copy-costgate-") as temporary:
        work = Path(temporary)
        base = work / "base"
        archive(base)
        if args.trial == "event-receipts":
            event_receipts(base, work)
            return
        if args.trial == "proto-borrow-waker":
            add_task_spawn(base)
        control = build(base, work / "base-target")
        scratch = work / "sample"
        scratch.mkdir()
        (scratch / "input").write_bytes(b"test")
        print("trial\tround\tarm\top\tcore\tinstructions\trmw\tsyscalls\tallocations\treallocations\tbytes")
        trials = (name for name in CELLS if name != "proto-borrow-waker") if args.trial == "all" else (args.trial,)
        for trial in trials:
            compare(control, scratch, trial, work)


if __name__ == "__main__":
    main()
