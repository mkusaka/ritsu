#!/usr/bin/env python3
"""Count linked copies or trace Arc traffic in separate diagnostic builds."""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import re
import runpy
import shutil
import subprocess
import tempfile

MAP = runpy.run_path(str(Path(__file__).with_name("cost-map.py")))
ROOT = MAP["ROOT"]
OPS = ("spawn", "wake", "h1", "h1-body", "h1-chunked", "h2", "h2-native", "tls", "ws", "ws-body")
CORES = ("ritsu", "proto-lazy")
WRAPPER = re.compile(r"<__wrap_(memcpy|memmove)>")
COPY = ("memcpy", "memmove")
ARC = ("arc-clone", "arc-drop", "arc-pair")
ARC_UP = "let old_size = self.inner().strong.fetch_add(1, Relaxed);"
ARC_DOWN = "if self.inner().strong.fetch_sub(1, Release) != 1 {"
ARC_NOTE = '''
#[inline(always)]
fn ritsu_note_arc(increment: u32, identity: *mut (), old: usize) {
    unsafe extern "C" {
        fn ritsu_arc_site(increment: u32, identity: *mut (), old: usize);
    }
    // SAFETY: the diagnostic executable supplies this C ABI; the probe never dereferences identity.
    unsafe { ritsu_arc_site(increment, identity, old) };
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
}
'''


def rows(lines):
    lines = [line.rstrip("\n") for line in lines]
    if lines[:1] != ["hot-sites-v1"] or lines[-1:] != ["complete"]:
        raise ValueError("missing complete site trace")
    result = {}
    for line in lines[1:-1]:
        op, thread, addr, from_addr, calls, size = line.split(",")
        key = op, thread, int(addr, 16), int(from_addr, 16)
        value = int(calls), int(size)
        if (op not in COPY + ARC or thread not in ("main", "other")
                or key[2] <= 0 or key in result or value[0] <= 0 or value[1] < 0
                or key[3] < 0 or bool(key[3]) != (op == "arc-pair")
                or (op in ARC and value[1] != 0)):
            raise ValueError(f"invalid site record: {line}")
        result[key] = value
    return result


def callers(disassembly):
    direct = {}
    for name, body in MAP["disassemble"](disassembly).values():
        insns = list(body.values())
        for call, following in zip(insns, insns[1:]):
            if not call.call:
                continue
            if match := WRAPPER.search(call.args):
                direct[match[1], following.address] = name, call.address
            elif "<ritsu_arc_site>" in call.args:
                for op in ARC:
                    direct[op, following.address] = name, call.address
    return direct


def slopes(before, after, n):
    for key in sorted(before.keys() | after.keys(), key=str):
        start = before.get(key, (0, 0))
        end = after.get(key, (0, 0))
        yield key, (end[0] - start[0]) / n, (end[1] - start[1]) / n


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, cwd=ROOT, **kwargs)


def patch_arc(text):
    if any(text.count(anchor) != 1 for anchor in (ARC_UP, ARC_DOWN)):
        raise ValueError("Arc::clone/Arc::drop hook anchors changed; inspect the pinned rust-src")
    return (text.replace(ARC_UP, ARC_UP + "\n        ritsu_note_arc(1, self.ptr.as_ptr().cast(), old_size);")
            .replace(ARC_DOWN, """let identity = self.ptr.as_ptr().cast();
        let old_size = self.inner().strong.fetch_sub(1, Release);
        ritsu_note_arc(0, identity, old_size);
        if old_size != 1 {""") + ARC_NOTE)


def build(work, mode):
    toolchain = "+" + MAP["toolchain"]()
    env = os.environ | {"CARGO_INCREMENTAL": "0", "CARGO_PROFILE_RELEASE_DEBUG": "line-tables-only"}
    flags = ("-C", "relocation-model=static", "-C", "link-arg=-no-pie")
    if mode != "plain":
        hook = work / "copy_sites.o"
        defines = ("-DRITSU_ARC_SITES",) if mode == "arcs" else ()
        run("cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread", *defines, "-c",
            ROOT / "perf/copy_sites.c", "-o", hook)
        flags += ("-C", f"link-arg={hook}")
    if mode == "arcs":
        sysroot = Path(run("rustc", toolchain, "--print", "sysroot", stdout=subprocess.PIPE).stdout.strip())
        library = work / "library"
        shutil.copytree(sysroot / "lib/rustlib/src/rust/library", library)
        arc = library / "alloc/src/rcs/arc.rs"
        arc.write_text(patch_arc(arc.read_text()))
        env |= {"RUSTC_BOOTSTRAP": "1", "__CARGO_TESTS_ONLY_SRC_ROOT": str(library)}
        # Keep this sysroot and all its Cargo artifacts disposable and away from normal releases.
        target = work / "arc-target"
        triple = f"{platform.machine()}-unknown-linux-gnu"
        cargo_flags = ("--target", triple, "-Zbuild-std=std,panic_unwind")
        binary = target / triple / "release/cost-work"
    else:
        target = ROOT / "target/copy-sites"
        cargo_flags = ()
        if mode == "copies":
            flags += ("-C", "link-arg=-Wl,--wrap=memcpy", "-C", "link-arg=-Wl,--wrap=memmove")
        binary = target / "release/cost-work"
    run("cargo", toolchain, "rustc", "--locked", "--release", "--manifest-path", MAP["MANIFEST"],
        "--target-dir", target, "--no-default-features", "--features", "cost-sites", "--bin", "cost-work",
        *cargo_flags, "--", *flags, env=env, stdout=2)
    return binary


def capture(binary, path, core, op, n, code):
    path.unlink(missing_ok=True)
    argv = (binary, core, op, str(n))
    env = os.environ.copy()
    if code is None:
        env["RITSU_COPY_SITES"] = str(path)
    else:
        env.pop("RITSU_COPY_SITES", None)
        argv = ("valgrind", "-q", "--tool=callgrind", "--dump-instr=yes", "--error-exitcode=97",
                f"--callgrind-out-file={path}", *argv)
    output = run(*argv, timeout=120, stdout=subprocess.PIPE, env=env).stdout.splitlines()
    if output != [f"ok,{core},{op},{n}"]:
        raise ValueError(f"missing completion receipt for {core}/{op}/{n}")
    with path.open() as trace:
        if code is None:
            return rows(trace)
        own, _, atomics, _ = MAP["callgrind"](trace, code)
        return {name: (own[name], atomics[name]) for name in own.keys() | atomics.keys()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--operation", choices=OPS, action="append")
    parser.add_argument("--core", choices=CORES, action="append")
    parser.add_argument("--n", type=int, default=200)
    parser.add_argument("--rounds", type=int, default=3)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--arcs", action="store_true", help="build a disposable sysroot and count Arc events instead")
    modes.add_argument("--plain", action="store_true", help="count instructions and RMWs with uninstrumented Rust")
    opts = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() not in ("x86_64", "aarch64"):
        parser.error("requires Linux x86-64 or ARM64 with a GNU-compatible linker and objdump")
    if min(opts.n, opts.rounds) < 1:
        parser.error("N and rounds must be positive")
    if set(opts.operation or OPS) == {"h2-native"} and set(opts.core or CORES) == {"proto-lazy"}:
        parser.error("native H2 needs the public runtime spawner")
    with tempfile.TemporaryDirectory(prefix="copy-sites-") as directory:
        work = Path(directory)
        mode = "plain" if opts.plain else "arcs" if opts.arcs else "copies"
        binary = build(work, mode)
        asm = run("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", binary,
                  stdout=subprocess.PIPE).stdout.splitlines()
        code = MAP["disassemble"](asm) if opts.plain else None
        direct = None if opts.plain else callers(asm)
        if not (code or direct):
            raise ValueError("no linked bodies for this diagnostic mode")
        with binary.open("rb") as image:
            print(f'# mode={mode} sha256={hashlib.file_digest(image, "sha256").hexdigest()} n={opts.n}')
        if opts.plain:
            print("round\tcore\top\tfunction\tinstructions/op\trmw/op")
        else:
            print("round\tcore\top\tfunction\tthread\tevent\treturn-pc\tcall-pc\tclone-site\tclone-return-pc\tcalls/op\tbytes/op")
        for repeat in range(opts.rounds):
            for core in opts.core or CORES:
                for op in opts.operation or OPS:
                    if op == "h2-native" and core == "proto-lazy":
                        continue
                    # Alternate the order of process starts, retaining signed deltas.
                    sizes = (2 * opts.n, opts.n) if repeat % 2 else (opts.n, 2 * opts.n)
                    samples = {n: capture(binary, work / "events", core, op, n, code) for n in sizes}
                    for key, first, second in slopes(samples[opts.n], samples[2 * opts.n], opts.n):
                        if code is not None:
                            name = code[key][0] if isinstance(key, int) else key
                            print(repeat + 1, core, op, name, first, second, sep="\t")
                            continue
                        symbol, thread, addr, clone = key
                        name, call = direct.get((symbol, addr), ("unresolved", 0))
                        clone_name, _ = direct.get(("arc-clone", clone), ("unresolved" if clone else "-", 0))
                        print(repeat + 1, core, op, name, thread, symbol, hex(addr), hex(call) if call else "?",
                              clone_name, hex(clone) if clone else "-", first, second, sep="\t")
                    print(f"# complete: {repeat + 1} {core}/{op} {opts.n}/{2 * opts.n}", flush=True)


if __name__ == "__main__":
    main()
