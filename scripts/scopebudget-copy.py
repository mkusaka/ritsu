#!/usr/bin/env python3
"""Run the Linux copy-hook test using the pinned diagnostic checkout passed by CI."""
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile


probe = Path(sys.argv[1]).resolve() / "perf"
toolchain = "+1.101.0"
run = subprocess.run
root = Path(run(("rustc", toolchain, "--print", "sysroot"), check=True, text=True,
                stdout=subprocess.PIPE).stdout.strip())
version = run(("rustc", toolchain, "-vV"), check=True, text=True, stdout=subprocess.PIPE).stdout
host, = [line.removeprefix("host: ") for line in version.splitlines() if line.startswith("host: ")]
with tempfile.TemporaryDirectory(prefix="scopebudget-copy-") as directory:
    work = Path(directory)
    hook = work / "copy.o"
    run(("cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread", "-DRITSU_ARC_SITES",
         "-DRITSU_COPY_GUARD", "-c", probe / "copy_sites.c", "-o", hook), check=True)
    library = work / "library"
    shutil.copytree(root / "lib/rustlib/src/rust/library", library)
    arc = library / "alloc/src/rcs/arc.rs"
    patch_arc = runpy.run_path(str(probe / "copy-sites.py"))["patch_arc"]
    arc.write_text(patch_arc(arc.read_text()))
    flags = ("--cfg=scopebudget_copy_hook", f"-Clink-arg={hook}", "-Clink-arg=-lc",
             "-Clink-arg=-Wl,--wrap=memcpy", "-Clink-arg=-Wl,--wrap=memmove")
    env = os.environ | {"RUSTC_BOOTSTRAP": "1", "__CARGO_TESTS_ONLY_SRC_ROOT": str(library),
                        "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}
    receipt = run(("cargo", toolchain, "test", "--locked", "--release", "-p", "scopebudget", "--features", "copy",
                   "--test", "copy_hook", "--target", host, "--target-dir", work / "target", "-Zbuild-std=std,panic_unwind",
                   "--", "optimized_copy_and_arc_faults", "--exact"), env=env, text=True, stdout=subprocess.PIPE)
    print(receipt.stdout, end="")
    receipt.check_returncode()
    if receipt.stdout.splitlines().count("test optimized_copy_and_arc_faults ... ok") != 1:
        raise SystemExit("Expected exactly one passing native copy-hook test")
