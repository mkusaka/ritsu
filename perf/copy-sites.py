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
TRIALS = {
    "h1-collect": ("h1-body", "h1-chunked"),
    "h2-collect": ("h2-native",),
    "proto-borrow-waker": ("spawn", "wake", "ws-body"),
}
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
    if not lines or lines[0] not in ("hot-sites-v1", "hot-sites-v2") or lines[-1] != "complete":
        raise ValueError("missing complete site trace")
    width = 10 if lines[0] == "hot-sites-v2" else 6
    result = {}
    for line in lines[1:-1]:
        fields = line.split(",")
        if len(fields) != width:
            raise ValueError(f"invalid site record: {line}")
        op, thread, addr, from_addr, calls, size, *stack = fields
        chain = tuple(int(pc, 16) for pc in stack)
        key = op, thread, int(addr, 16), int(from_addr, 16), *chain
        value = int(calls), int(size)
        if (op not in COPY + ARC or thread not in ("main", "other")
                or key[2] <= 0 or key in result or value[0] <= 0 or value[1] < 0
                or key[3] < 0 or bool(key[3]) != (op == "arc-pair")
                or (op in ARC and value[1] != 0)
                or any(pc < 0 for pc in chain)
                or (chain and (chain[1] and not chain[0] or chain[3] and not chain[2]
                               or not key[3] and any(chain[2:])))):
            raise ValueError(f"invalid site record: {line}")
        result[key] = value
    return result


def callers(code):
    direct = {}
    for name, body in code.values():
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


def trial_source(work, change):
    dest = work / "trial"
    dest.mkdir()
    with tempfile.TemporaryFile() as tar:
        run("git", "archive", "HEAD", stdout=tar)
        tar.seek(0)
        run("tar", "-xf", "-", "-C", dest, stdin=tar)
    subprocess.run(["git", "apply", ROOT / "perf/copy-trials" / f"{change}.patch"],
                   cwd=dest, check=True)
    return dest


def build(work, mode, source=ROOT, arc_stacks=False):
    work.mkdir(parents=True, exist_ok=True)
    toolchain = "+" + MAP["toolchain"]()
    env = os.environ | {"CARGO_INCREMENTAL": "0", "CARGO_PROFILE_RELEASE_DEBUG": "line-tables-only"}
    flags = ("-C", "relocation-model=static", "-C", "link-arg=-no-pie")
    arc_hooks = mode in ("arcs", "gate-events")
    if mode != "plain":
        hook = work / "copy_sites.o"
        defines = ("-DRITSU_ARC_SITES",) if arc_hooks else ()
        if mode == "gate-events":
            defines += ("-DRITSU_COPY_GUARD",)
        if arc_stacks:
            defines += ("-DRITSU_ARC_STACKS", "-funwind-tables")
        run("cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread", *defines, "-c",
            ROOT / "perf/copy_sites.c", "-o", hook)
        # The C hook uses atexit from glibc's nonshared archive. Search libc after the object.
        flags += ("-C", f"link-arg={hook}", "-C", "link-arg=-lc")
    if arc_hooks:
        sysroot = Path(run("rustc", toolchain, "--print", "sysroot", stdout=subprocess.PIPE).stdout.strip())
        library = work / "library"
        shutil.copytree(sysroot / "lib/rustlib/src/rust/library", library)
        arc = library / "alloc/src/rcs/arc.rs"
        arc.write_text(patch_arc(arc.read_text()))
        env |= {"RUSTC_BOOTSTRAP": "1", "__CARGO_TESTS_ONLY_SRC_ROOT": str(library)}
        if arc_stacks:
            env["CARGO_ENCODED_RUSTFLAGS"] = "-Cforce-unwind-tables=yes"
        # Keep this sysroot and all its Cargo artifacts disposable and away from normal releases.
        target = work / "arc-target"
        triple = f"{platform.machine()}-unknown-linux-gnu"
        cargo_flags = ("--target", triple, "-Zbuild-std=std,panic_unwind")
        binary = target / triple / "release/cost-work"
    else:
        target = source / "target/copy-sites"
        cargo_flags = ()
        binary = target / "release/cost-work"
    if mode in ("copies", "gate-events"):
        flags += ("-C", "link-arg=-Wl,--wrap=memcpy", "-C", "link-arg=-Wl,--wrap=memmove")
    feature = "cost-gate" if mode == "gate-events" else "cost-sites"
    run("cargo", toolchain, "rustc", "--locked", "--release", "--manifest-path", source / MAP["MANIFEST"],
        "--target-dir", target, "--no-default-features", "--features", feature, "--bin", "cost-work",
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
    arms = parser.add_mutually_exclusive_group()
    arms.add_argument("--trial", choices=TRIALS, help="compare one patch to its baseline in a disposable source archive")
    arms.add_argument("--duplicate", action="store_true", help="collect both labels from the same executable")
    arms.add_argument("--public-pair", nargs=2, metavar=("FIXED", "MOVING"),
                      help="archive two public runtime revisions and overlay the same workload")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--arcs", action="store_true", help="build a disposable sysroot and count Arc events instead")
    modes.add_argument("--plain", action="store_true", help="count instructions and RMWs with uninstrumented Rust")
    parser.add_argument("--arc-stacks", action="store_true", help="retain two additional Arc return frames")
    opts = parser.parse_args()
    if platform.system() != "Linux" or platform.machine() not in ("x86_64", "aarch64"):
        parser.error("requires Linux x86-64 or ARM64 with a GNU-compatible linker and objdump")
    if min(opts.n, opts.rounds) < 1:
        parser.error("N and rounds must be positive")
    if opts.arc_stacks and not opts.arcs:
        parser.error("--arc-stacks requires --arcs")
    operations = opts.operation or (("h2-native",) if opts.arc_stacks else TRIALS.get(opts.trial, OPS))
    if set(operations) == {"h2-native"} and set(opts.core or CORES) == {"proto-lazy"}:
        parser.error("native H2 needs the public runtime spawner")
    with tempfile.TemporaryDirectory(prefix="copy-sites-") as directory:
        work = Path(directory)
        mode = "plain" if opts.plain else "arcs" if opts.arcs else "copies"
        if opts.trial and run("git", "status", "--porcelain", "--untracked-files=no",
                              stdout=subprocess.PIPE).stdout:
            parser.error("a patch trial needs tracked sources matching its HEAD archive")
        binaries = {}
        if opts.public_pair:
            if (opts.core or CORES) != ["ritsu"]:
                parser.error("--public-pair requires --core ritsu to measure both public facades")
            for label, ref in zip(("fixed", "moving"), opts.public_pair, strict=True):
                source = work / (label + "-source")
                revision = MAP["archived"](ref, source)
                extra = Path("perf/connmem/src/body_work.rs")
                shutil.copyfile(ROOT / extra, source / extra)
                print(f"# arm={label} public-revision={revision}", flush=True)
                binaries[label] = build(work / label, mode, source, opts.arc_stacks)
        else:
            binaries["base"] = build(work / "base", mode, arc_stacks=opts.arc_stacks)
        if opts.trial:
            binaries[opts.trial] = build(work / "candidate", mode, trial_source(work, opts.trial), opts.arc_stacks)
        if opts.duplicate:
            binaries["duplicate"] = binaries["base"]
        images = {}
        for label, binary in binaries.items():
            asm = run("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", binary,
                      stdout=subprocess.PIPE).stdout.splitlines()
            linked = MAP["disassemble"](asm)
            code = linked if opts.plain else None
            direct = None if opts.plain else callers(linked)
            frames = {} if opts.plain else {addr: name for name, body in linked.values() for addr in body}
            if not (code or direct):
                raise ValueError(f"no linked bodies for {label}")
            images[label] = binary, code, direct, frames
            with binary.open("rb") as image:
                print(f'# mode={mode} arm={label} sha256={hashlib.file_digest(image, "sha256").hexdigest()} n={opts.n}')
        if opts.plain:
            print("round\tcore\top\tarm\tfunction\tinstructions/op\trmw/op")
        else:
            header = "round\tcore\top\tarm\tfunction\tthread\tevent\treturn-pc\tcall-pc\tclone-site\tclone-return-pc\tcalls/op\tbytes/op"
            if opts.arc_stacks:
                header += "\tcaller\tcaller-upstream\tclone-caller\tclone-caller-upstream"
            print(header)
        for repeat in range(opts.rounds):
            for core in opts.core or CORES:
                for op in operations:
                    if op == "h2-native" and core == "proto-lazy":
                        continue
                    # Alternate process sizes and arm order, retaining signed deltas.
                    labels = reversed(images) if repeat % 2 else iter(images)
                    sizes = (2 * opts.n, opts.n) if repeat % 2 else (opts.n, 2 * opts.n)
                    for label in labels:
                        measure(images[label], work / "events", repeat + 1, core, op, label, sizes, opts.n)


def measure(image, path, repeat, core, op, label, sizes, n):
    binary, code, direct, frames = image
    samples = {size: capture(binary, path, core, op, size, code) for size in sizes}
    for key, first, second in slopes(samples[n], samples[2 * n], n):
        if code is not None:
            name = code[key][0] if isinstance(key, int) else key
            print(repeat, core, op, label, name, first, second, sep="\t")
            continue
        symbol, thread, addr, clone, *chain = key
        name, call = site(direct, frames, symbol, addr)
        clone_name = site(direct, frames, "arc-clone", clone)[0] if clone else "-"
        print(repeat, core, op, label, name, thread, symbol, hex(addr), hex(call) if call else "?",
              clone_name, hex(clone) if clone else "-", first, second,
              *(f"{frames.get(pc, 'unresolved')} @{pc:x}" if pc else "-" for pc in chain), sep="\t")
    print(f"# complete: {repeat} {label} {core}/{op} {n}/{2 * n}", flush=True)


def site(direct, frames, event, addr):
    if where := direct.get((event, addr)):
        return where
    if frame := frames.get(addr):
        return f"[return frame] {frame}", 0
    return "unresolved", 0


if __name__ == "__main__":
    main()
