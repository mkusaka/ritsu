#!/usr/bin/env python3
"""Test the copy budget on the shared memassert scope without adding a runtime dependency."""
import argparse
import os
from pathlib import Path
import platform
import runpy
import shutil
import subprocess
import tempfile

PROBE = runpy.run_path(str(Path(__file__).with_name("copy-sites.py")))
ROOT = PROBE["ROOT"]
METER = "be698377891b9c8af4b53539d482f6e2334d9b0167ccc8055f622310eb164bc1"
MANIFEST = '''[package]
name = "copy-guard-control"
version = "0.0.0"
edition = "2021"

[features]
copy-guard = []
'''


def run(*args, **kwargs):
    return subprocess.run(args, check=True, cwd=ROOT, **kwargs)


def stage(work):
    src = work / "src"
    meter = src / "memory"
    meter.mkdir(parents=True)
    shutil.copyfile(ROOT / "perf/copy_guard.rs", src / "main.rs")
    for file in ("mod.rs", "heap.rs"):
        name = f"crates/ritsu-check/tests/memory_support/{file}"
        (meter / file).write_bytes(run("git", "show", f"{METER}:{name}", stdout=subprocess.PIPE).stdout)
    (work / "Cargo.toml").write_text(MANIFEST)
    return src / "main.rs"


def release_erasure(source, toolchain, work):
    image = work / "copy-guard"
    results = []
    for flags in ((), ("--cfg", 'feature="copy-guard"')):
        run("rustc", toolchain, "--edition=2021", "-O", "--crate-name=copy_guard", source, "-o", image, *flags)
        run(image)
        results.append(tuple(run(*command, image, stdout=subprocess.PIPE).stdout
                             for command in (("nm",), ("objdump", "-d"))))
    if results[0] != results[1] or b"ritsu_copy_guard_begin" in results[1][0]:
        raise ValueError("ordinary release acquired test-only measuring code")
    print("ordinary release instruction and symbol listings match")


def native(work, toolchain):
    system = platform.system()
    if system not in ("Linux", "Darwin"):
        raise ValueError("optimized native guard control needs Linux or macOS")
    hook = work / "copy_guard.o"
    run("cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread", "-DRITSU_ARC_SITES",
        "-DRITSU_COPY_GUARD", "-c", ROOT / "perf/copy_sites.c", "-o", hook)
    rust = run("rustc", toolchain, "-Vv", text=True, stdout=subprocess.PIPE).stdout.splitlines()
    triple, = [line.removeprefix("host: ") for line in rust if line.startswith("host: ")]
    sysroot = Path(run("rustc", toolchain, "--print", "sysroot", text=True, stdout=subprocess.PIPE).stdout.strip())
    library = work / "library"
    shutil.copytree(sysroot / "lib/rustlib/src/rust/library", library)
    arc = library / "alloc/src/rcs/arc.rs"
    arc.write_text(PROBE["patch_arc"](arc.read_text()))
    flags = [f"-Clink-arg={hook}"]
    if system == "Linux":
        flags.extend(("-Clink-arg=-lc", "-Clink-arg=-Wl,--wrap=memcpy", "-Clink-arg=-Wl,--wrap=memmove"))
    # An explicit target confines the patched sysroot and link args to the test executable.
    env = os.environ | {"RUSTC_BOOTSTRAP": "1", "__CARGO_TESTS_ONLY_SRC_ROOT": str(library),
                        "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}
    run("cargo", toolchain, "test", "--manifest-path", work / "Cargo.toml", "--release", "--features", "copy-guard",
        "--target", triple, "-Zbuild-std=std,panic_unwind", env=env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("release-erasure", "native", "miri"))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="copy-guard-") as directory:
        work = Path(directory)
        source = stage(work)
        toolchain = "+" + PROBE["MAP"]["toolchain"]()
        if args.mode == "release-erasure":
            release_erasure(source, toolchain, work)
        elif args.mode == "native":
            native(work, toolchain)
        else:
            run("cargo", "+nightly", "miri", "test", "--manifest-path", work / "Cargo.toml",
                "--features", "copy-guard", "guard::both_limits_are_enforced", "--", "--exact")


if __name__ == "__main__":
    main()
