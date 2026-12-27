"""Check the exact owner token decisions under one atomic modification order."""
from pathlib import Path
import os
import re
import runpy
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
IO = ROOT / "crates/ritsu/src/io"
helpers = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))
compact, body = helpers["compact"], helpers["body"]
verus = os.getenv("VERUS", ".tools/verus-x86-linux/verus")


def project():
    source = (IO / "parker.rs").read_text()
    text = compact(source)
    template = (ROOT / "crates/ritsu/proofs/support/driver_token.rs").read_text()
    fields = re.findall(r"^const (?:EMPTY|PARKED|NOTIFIED): u8 = \d+;", source, re.M)
    if len(fields) != 3 or "Self(AtomicU8::new(EMPTY))" not in text:
        raise ValueError("review token initialization")
    template = template.replace("// CONSTANTS", "\n".join(fields))
    for name in ("prepare", "resume", "notify"):
        code = body(text, f"fn {name}(")
        code = re.sub(r"self\.0\.swap\((\w+),Ordering::AcqRel\)", r"swap(cell,\1)", code)
        if name == "prepare":
            code = code.replace("letempty=", "let empty=")
            code = code.replace("self.0.compare_exchange(EMPTY,PARKED,Ordering::AcqRel,Ordering::Acquire).is_ok()",
                                "cas(cell,EMPTY,PARKED)")
            code = code.replace("if!empty{", "if !empty {if race {let extra=notify(cell);assert(!extra);}")
        if "self." in code or "Ordering" in code:
            raise ValueError(f"review atomic operation in {name}")
        template = template.replace("// " + name.upper(), code)
    worker = compact((IO / "worker.rs").read_text())
    expected = "ifself.token.notify(){ifletSome(queue)=self.queue.upgrade(){queue.interrupt();}}"
    if body(worker, "fn unpark(") != expected:
        raise ValueError("review notification to interrupt binding")
    return template


def verify():
    code = project()
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as tmp:
        path = Path(tmp) / "driver_token.rs"
        path.write_text(code)
        subprocess.run([verus, path], check=True)
        for before, after in [
            ("swap(cell,NOTIFIED)==PARKED", "swap(cell,NOTIFIED)==EMPTY"),
            ("cas(cell,EMPTY,PARKED)", "cas(cell,EMPTY,NOTIFIED)"),
            ("interrupt=interrupt || request;", "interrupt=request;"),
        ]:
            if code.count(before) != 1:
                raise ValueError(f"missing token control {before}")
            path.write_text(code.replace(before, after))
            run = subprocess.run([verus, path], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if not run.returncode or "verification results::" not in run.stdout or not any(
                reason in run.stdout for reason in ("postcondition not satisfied", "invariant not satisfied")
            ):
                raise RuntimeError(run.stdout)
            print("Rejected driver token mutation at", before)


if __name__ == "__main__":
    verify()
