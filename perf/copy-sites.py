#!/usr/bin/env python3
"""Count linked copy calls and their requested bytes, not their runtime cost."""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import re
import runpy
import subprocess
import tempfile

MAP = runpy.run_path(str(Path(__file__).with_name("cost-map.py")))
ROOT = MAP["ROOT"]
OPS = ("spawn", "wake", "h1", "h2", "ws")
CORES = ("ritsu", "proto-lazy")
WRAPPER = re.compile(r"<__wrap_(memcpy|memmove)>")


def rows(lines):
    lines = [line.rstrip("\n") for line in lines]
    if lines[:1] != ["copy-sites-v1"] or lines[-1:] != ["complete"]:
        raise ValueError("missing complete copy trace")
    result = {}
    for line in lines[1:-1]:
        op, thread, addr, calls, size = line.split(",")
        key = op, thread, int(addr, 16)
        value = int(calls), int(size)
        if (op not in ("memcpy", "memmove") or thread not in ("main", "other")
                or key[2] <= 0 or key in result or value[0] <= 0 or value[1] < 0):
            raise ValueError(f"invalid copy record: {line}")
        result[key] = value
    return result


def callers(disassembly):
    direct = {}
    for name, body in MAP["disassemble"](disassembly).values():
        insns = list(body.values())
        for call, following in zip(insns, insns[1:]):
            if call.call and (match := WRAPPER.search(call.args)):
                direct[match[1], following.address] = name, call.address
    return direct


def slopes(before, after, n):
    for key in sorted(before.keys() | after.keys()):
        start = before.get(key, (0, 0))
        end = after.get(key, (0, 0))
        yield key, (end[0] - start[0]) / n, (end[1] - start[1]) / n


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, cwd=ROOT, **kwargs)


def build(work):
    hook = work / "copy_sites.o"
    run("cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread", "-c",
        ROOT / "perf/copy_sites.c", "-o", hook)
    target = ROOT / "target/copy-sites"
    env = os.environ | {"CARGO_INCREMENTAL": "0", "CARGO_PROFILE_RELEASE_DEBUG": "line-tables-only"}
    run("cargo", "+" + MAP["toolchain"](), "rustc", "--locked", "--release", "--manifest-path", MAP["MANIFEST"],
        "--target-dir", target, "--no-default-features", "--features", "cost-map", "--bin", "cost-work", "--",
        "-C", "relocation-model=static", "-C", "link-arg=-no-pie", "-C", f"link-arg={hook}",
        "-C", "link-arg=-Wl,--wrap=memcpy", "-C", "link-arg=-Wl,--wrap=memmove", env=env, stdout=2)
    return target / "release/cost-work"


def capture(binary, path, core, op, n):
    path.unlink(missing_ok=True)
    output = run(binary, core, op, str(n), timeout=120, stdout=subprocess.PIPE,
                 env=os.environ | {"RITSU_COPY_SITES": str(path)}).stdout.splitlines()
    if output != [f"ok,{core},{op},{n}"]:
        raise ValueError(f"missing completion receipt for {core}/{op}/{n}")
    with path.open() as trace:
        return rows(trace)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--operation", choices=OPS, action="append")
    parser.add_argument("--core", choices=CORES, action="append")
    parser.add_argument("--n", type=int, default=200)
    parser.add_argument("--rounds", type=int, default=3)
    opts = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() not in ("x86_64", "aarch64"):
        parser.error("requires Linux x86-64 or ARM64 with a GNU-compatible linker and objdump")
    if min(opts.n, opts.rounds) < 1:
        parser.error("N and rounds must be positive")
    with tempfile.TemporaryDirectory(prefix="copy-sites-") as directory:
        work = Path(directory)
        binary = build(work)
        asm = run("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", binary,
                  stdout=subprocess.PIPE).stdout
        direct = callers(asm.splitlines())
        if not direct:
            raise ValueError("no direct wrapper callers found in linked executable")
        with binary.open("rb") as image:
            print(f'# sha256={hashlib.file_digest(image, "sha256").hexdigest()} n={opts.n}')
        print("round\tcore\top\tfunction\tthread\tcopy\treturn-pc\tcall-pc\tcalls/op\tbytes/op")
        for repeat in range(opts.rounds):
            for core in opts.core or CORES:
                for op in opts.operation or OPS:
                    # Alternate the order of process starts, retaining signed deltas.
                    sizes = (2 * opts.n, opts.n) if repeat % 2 else (opts.n, 2 * opts.n)
                    samples = {n: capture(binary, work / "calls", core, op, n) for n in sizes}
                    for (symbol, thread, addr), calls, size in slopes(samples[opts.n], samples[2 * opts.n], opts.n):
                        name, call = direct.get((symbol, addr), ("unresolved", 0))
                        print(repeat + 1, core, op, name, thread, symbol, hex(addr), hex(call) if call else "?",
                              calls, size, sep="\t")
                    print(f"# complete: {repeat + 1} {core}/{op} {opts.n}/{2 * opts.n}", flush=True)


if __name__ == "__main__":
    main()
