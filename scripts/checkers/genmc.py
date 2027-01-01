"""Check one production cut and its ordering control on stable rustc IR."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
CRATES = HERE.parents[1] / "crates"
CORE = CRATES / "ritsu/src/core"
RUSTC = ["rustc", "+stable"]
GENMC = os.environ.get("GENMC", "genmc")


def prepare(name, directory, control="finish"):
    model = directory / "model"
    model.mkdir()
    if name == "park":
        for source in ("token", "sleep", "publication"):
            path = CORE / f"{source}.rs"
            (model / path.name).write_bytes(path.read_bytes())
        return (
            model / "token.rs",
            "swap(EMPTY, SeqCst)",
            "swap(EMPTY, super::Relaxed)",
            "Assertion violation: stale token",
        )
    if name == "seat":
        room = (CORE / "room.rs").read_text()
        start = room.index("type StockWord")
        end = room.index("/// What the parts have", start)
        (directory / "part.rs").write_text(room[start:end])
        give = (
            room.split("pub fn give_back_at(", 1)[1]
            .split("if ", 1)[1]
            .split(" {\n", 1)[0]
        )
        (directory / "give.rs").write_text(give)
        path = directory / "room/stock_word.rs"
        path.parent.mkdir()
        path.write_bytes((CORE / "room/stock_word.rs").read_bytes())
        return (
            path,
            "compare_exchange(seen, next, AcqRel, Acquire)",
            "compare_exchange(seen, next, super::Relaxed, Acquire)",
            "Assertion violation: stale seat",
        )

    sysroot = subprocess.check_output(RUSTC + ["--print", "sysroot"], text=True).strip()
    mutex = (
        Path(sysroot) / "lib/rustlib/src/rust/library/std/src/sys/sync/mutex/futex.rs"
    )
    if name == "task_join":
        links = {
            "runtime.rs": (
                "task.header().slot.store(slot, Relaxed);",
                "let queued = locked.push(task);",
                "let queued = queued.after_unlock(locked);",
                "next = locked.queue.pop();",
            ),
            "task/rights.rs": (
                "let tried = self.word.try_apply(Op::Begin, old);",
                "let old = cells.word.apply(Op::Finish);",
                "let old = cells.word.apply(Op::Join);",
                "self.stage.set(output); let retired = self.retired(); finished(retired);",
            ),
        }
        for file, markers in links.items():
            source = " ".join((CORE / file).read_text().split())
            for marker in markers:
                if marker not in source:
                    raise SystemExit(f"review task_join projection: {file}: {marker}")
        for path in (CORE / "state.rs", CORE / "task/word.rs", mutex):
            (model / path.name).write_bytes(path.read_bytes())
        if control == "submit":
            return (model / "futex.rs", "swap(UNLOCKED, Release)",
                    "swap(UNLOCKED, Relaxed)", "Assertion violation: stale submission")
        return (model / "word.rs", "self.bits.fetch_add(bits, SeqCst)",
                "self.bits.fetch_add(bits, std::sync::atomic::Ordering::Relaxed)",
                "Assertion violation: stale completion")

    for module, path in {
        "mutex": mutex,
        "steps": CRATES / "ritsu/src/channel/oneshot_steps.rs",
        "transitions": CRATES / "verus-memory/src/transitions.rs",
        "waiter": CRATES / "verus-async/src/waiter.rs",
    }.items():
        (model / f"{module}.rs").write_bytes(path.read_bytes())
    return (
        model / "mutex.rs",
        "swap(UNLOCKED, Release)",
        "swap(UNLOCKED, Relaxed)",
        "Error: Non-atomic race",
    )


def run(name, directory, site=None, control="finish"):
    if site:
        body, old, new, message = site
        path = directory / "site.rs"
        path.write_text(body)
        diagnostic = f"Assertion violation: {message}"
    else:
        path, old, new, diagnostic = prepare(name, directory, control)
    # The harness targets GenMC's 64-bit thread ABI, not the host Rust runtime.
    harness = directory / "genmc.rs"
    harness.write_bytes((HERE / harness.name).read_bytes())
    ir = harness.with_suffix(".ll")
    for weak in (False, True):
        if weak:
            source = path.read_text()
            if source.count(old) != 1:
                raise SystemExit(f"expected exactly one {old} in {path.name}")
            path.write_text(source.replace(old, new))
        subprocess.run(
            RUSTC
            + [
                "--edition=2021",
                "--crate-type=lib",
                "--cfg",
                "site" if site else name,
                "--cfg",
                "test",
                "-Cpanic=abort",
                "-O",
                "--emit=llvm-ir",
                str(harness),
                "-o",
                str(ir),
            ],
            check=True,
        )
        # A new Rust allocation, panic or runtime dependency needs an explicit model.
        for line in ir.read_text().splitlines():
            if line.startswith("declare ") and not re.search(
                r"@(__VERIFIER_(thread_create|thread_join|assert_fail)\(|llvm\.(lifetime\.|dbg\.))",
                line,
            ):
                raise SystemExit(f"unexpected IR dependency: {line}")
        for memory in ("rc11", "imm"):
            result = subprocess.run(
                [
                    GENMC,
                    f"--{memory}",
                    "--disable-estimation",
                    "--disable-mm-detector",
                    str(ir),
                ],
                text=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                timeout=60,
            )
            out = result.stdout
            count = re.search(r"Number of complete executions explored: (\d+)", out)
            if weak:
                ok = result.returncode == 42 and diagnostic in out
                verdict = diagnostic
            else:
                ok = (
                    result.returncode == 0
                    and "No errors were detected" in out
                    and count
                    and int(count[1]) > 0
                )
                verdict = f"{count[1]} complete" if count else "incomplete"
            if not ok or "INTERNAL FAILURE" in out:
                raise SystemExit(
                    f"{name}/{memory} weak={weak} exit={result.returncode}\n{out}"
                )
            scope = "instrumentation" if name.startswith("test_") else "production"
            print(name, memory, "control" if weak else scope, verdict, flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", choices=("park", "seat", "oneshot", "sites", "task_join"))
    args = parser.parse_args()
    rust = subprocess.check_output(RUSTC + ["-vV"], text=True)
    checker = subprocess.check_output(
        [GENMC, "--version"], text=True, stderr=subprocess.STDOUT
    )
    if "LLVM version: 23." not in rust or "Built with LLVM 23." not in checker:
        raise SystemExit(f"expected rustc and GenMC on LLVM 23\n{rust}{checker}")
    with tempfile.TemporaryDirectory() as tmp:
        if args.model == "sites":
            from genmc_sites import sites

            for name, *site in sites():
                run(name, Path(tmp), site)
        elif args.model == "task_join":
            for control in ("submit", "finish"):
                directory = Path(tmp) / control
                directory.mkdir()
                run(args.model, directory, control=control)
        else:
            run(args.model, Path(tmp))
