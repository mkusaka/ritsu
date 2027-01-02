#!/usr/bin/env python3
"""Compare the TLS waker candidate using the pinned costgate collector."""
import argparse
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parent.parent
BASE = "4297a1fca664b3e6622ec037b0ab884199b9cd1119aa64ff9fe19e6930615f6d"
GATE = "e3da1d8125df037ea75bf113491922a29f5cfaed70c0b7da01c11bd04c64a76a"
CONNMEM = Path("perf/connmem")
FILES = (Path("perf/costgate.py"), Path("perf/cost-map.py"), CONNMEM / "Cargo.toml",
         CONNMEM / "Cargo.lock", CONNMEM / "src/bin/cost_work.rs", CONNMEM / "src/cost_gate.rs")


def run(*args, **kw):
    return subprocess.run(args, cwd=ROOT, check=True, **kw)


def change(text, old, new, count=1):
    if text.count(old) != count:
        raise ValueError(f"pinned costgate text changed: {old}")
    return text.replace(old, new)


def stage(directory, revision):
    directory.mkdir()
    with tempfile.TemporaryFile() as archive:
        run("git", "archive", revision, stdout=archive)
        archive.seek(0)
        run("tar", "-xf", "-", "-C", directory, stdin=archive)
    _, tls = (directory / "Cargo.lock").read_text().split('name = "ritsu-tls"\n', 1)
    tls = tls.split("[[package]]", 1)[0]
    for path in FILES:
        with (directory / path).open("wb") as dst:
            run("git", "show", f"{GATE}:{path}", stdout=dst)
    if ' "futures-task",' in tls:
        file = directory / CONNMEM / "Cargo.lock"
        old = 'name = "ritsu-tls"\nversion = "0.1.0"\ndependencies = [\n'
        file.write_text(change(file.read_text(), old, old + ' "futures-task",\n'))
    source = directory / CONNMEM / "src/cost_gate.rs"
    old = '        "tls-record" => {'
    extra = (ROOT / "perf/tls-waker-setup.rs").read_text()
    source.write_text(change(source.read_text(), old, '        "tls-setup" => tls_setup(&owner, n),\n' + old)
                      + "\n" + extra)
    allocator = directory / CONNMEM / "src/bin/cost_work.rs"
    text = allocator.read_text()
    old = '    pub static BYTES: AtomicU64 = AtomicU64::new(0);'
    text = change(text, old, old + '''
    #[cfg(feature = "cost-gate")]
    pub static LIVE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);''')
    for method in ("alloc", "alloc_zeroed"):
        call = f"unsafe {{ System.{method}(l) }}"
        text = change(text, call, f'''let ptr = {call};
            #[cfg(feature = "cost-gate")]
            if !ptr.is_null() {{ LIVE.fetch_add(l.size() as i64, Relaxed); }}
            ptr''')
    text = change(text, "unsafe { System.dealloc(p, l) }", '''#[cfg(feature = "cost-gate")]
            LIVE.fetch_sub(l.size() as i64, Relaxed);
            unsafe { System.dealloc(p, l) }''')
    text = change(text, "unsafe { System.realloc(p, l, n) }", '''let ptr = unsafe { System.realloc(p, l, n) };
            #[cfg(feature = "cost-gate")]
            if !ptr.is_null() { LIVE.fetch_add(n as i64 - l.size() as i64, Relaxed); }
            ptr''')
    allocator.write_text(text)


def build(source, target):
    gate = runpy.run_path(str(source / "perf/costgate.py"))
    os.environ["COST_TOOLCHAIN"] = gate["RUST"]
    m = gate["MAP"]
    binary = m["build"](source, target, gate=True)
    # The pinned Callgrind reader attributes instructions by executable basename.
    ordinary = target / "ordinary" / binary.name
    ordinary.parent.mkdir()
    shutil.copy2(binary, ordinary)
    counted = m["build"](source, target, counted=True, gate=True)
    disassembly = gate["text"]("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", ordinary)
    return gate, ordinary, counted, m["disassemble"](disassembly.splitlines())


def once(arm, scratch, op, core):
    gate, ordinary, counted, code = arm
    values, _ = gate["capture"](ordinary, counted, code, scratch, op, core)
    if op == "tls-setup":
        n = gate["N"]
        out = gate["text"](counted, core, "gate-tls-setup", str(n), timeout=45).splitlines()
        if out[-1:] != [f"ok,{core},gate-tls-setup,{n}"]:
            raise ValueError(f"missing TLS setup receipt for {core}")
        [idle] = [row for row in out if row.startswith(f"idle,{n},")]
        _, _, retained, pair_size = idle.split(",")
        values.update({"idle-heap": int(retained), "idle-pair-size": int(pair_size)})
    return values


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--group", choices=("tls", "other"), default="tls")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="tls-waker-") as tmp:
        work = Path(tmp)
        head = run("git", "rev-parse", "HEAD", capture_output=True, text=True).stdout.strip()
        print(f"# base={BASE} candidate={head} costgate={GATE}", flush=True)
        arms = []
        for label, rev in (("base", BASE), ("candidate", head)):
            source = work / label
            stage(source, rev)
            arms.append(build(source, work / (label + "-target")))
        gate = arms[0][0]
        scratch = work / "sample"
        scratch.mkdir()
        (scratch / "input").write_bytes(b"test")
        ops = ("tls-setup", "tls-record") if args.group == "tls" else tuple(op for op in gate["OPERATIONS"] if op != "tls-record")
        columns = (*gate["UNITS"], "idle-heap", "idle-pair-size")
        print("round", "operation", "core", "arm", *columns, sep="\t", flush=True)
        misses = set()
        for repeat in range(3):
            for op in ops:
                for core in gate["CORES"]:
                    samples = {}
                    labels = [("base", 0), ("candidate", 1), ("duplicate", 0)]
                    for label, index in (reversed(labels) if repeat % 2 else labels):
                        result = once(arms[index], scratch, op, core)
                        samples[label] = result
                        print(repeat + 1, op, core, label, *(result.get(k, "-") for k in columns), sep="\t", flush=True)
                    baseline, candidate, duplicate = (samples[k] for k in ("base", "candidate", "duplicate"))
                    for unit in ("instructions", "idle-heap", "idle-pair-size"):
                        if unit not in baseline:
                            continue
                        if baseline[unit] != duplicate[unit]:
                            misses.add(f"{op}/{core}: inconclusive duplicate {unit}")
                        elif candidate[unit] > baseline[unit]:
                            misses.add(f"{op}/{core}: increased {unit}")
                    if op == "tls-record" and candidate["rmw"] >= min(baseline["rmw"], duplicate["rmw"]):
                        misses.add(f"{op}/{core}: steady-state RMW saving not reproduced")
        if misses:
            raise SystemExit("\n".join(sorted(misses)))


if __name__ == "__main__":
    main()
