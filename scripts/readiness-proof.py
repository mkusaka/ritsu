"""Change src/readiness.rs of the prototype to wrong rules. The proof has to refuse each one."""
from pathlib import Path
import os
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / "crates/ritsu-core-proto"
VERUS = os.getenv("VERUS", ".tools/verus-x86-linux/verus")

SETTLE = "        self.settle(side, &mut table);\n"
WRONG = [
    ("a waiter does not look whether the side is ready", """    if is_ready(word) {
        None
    } else {
        Some(word | WAITING)
    }
""", "    Some(word | WAITING)\n"),
    ("a waiter does not say so in the word", "        Some(word | WAITING)\n", "        Some(word)\n"),
    ("a refused waiter is stored", """        if !self.announce(side, &mut table) {
            self.unlock(table);
            return None;
        }
""", "        let _refused = self.announce(side, &mut table);\n"),
    ("the only waiter says so and is not stored", "let old = table.put_alone(side, waiter());", "let old = Some(waiter());"),
    ("one of several says so and is not stored", "let (number, old) = table.put(side, number, waiter());", "let (number, old) = (number.unwrap(), Some(waiter()));"),
    ("a waiter is stored on the other side", "table.put_alone(side, waiter())", "table.put_alone(if let Side::Read = side { Side::Write } else { Side::Read }, waiter())"),
    ("an edge does not make the side ready", "word.wrapping_add(EDGE) | READY | closed", "word.wrapping_add(EDGE) | closed"),
    ("an edge is not counted", "    word.wrapping_add(EDGE) | READY | closed", "    word | READY | closed"),
    ("an edge clears the sign of the waiters", "    word.wrapping_add(EDGE) | READY | closed", "    word.wrapping_add(EDGE) & !WAITING | READY | closed"),
    ("an edge leaves the waiters", "        let woken = table.take_all(side);\n", "        let woken = Woken::Nobody;\n"),
    ("an edge that saw waiters does not take the lock", "if !before.is_ok_and(has_waiters) {", "if true {"),
    ("an edge takes the waiters of the other side", "table.take_all(side)", "table.take_all(if let Side::Read = side { Side::Write } else { Side::Read })"),
    ("the sign stays after an edge took the waiters", "        let woken = table.take_all(side);\n" + SETTLE, "        let woken = table.take_all(side);\n"),
    ("the sign stays after the last waiter left", SETTLE + """        self.unlock(table);
        // Code of a user.
""", """        self.unlock(table);
        // Code of a user.
"""),
    ("the sign goes while others wait", "        if table.is_empty(side) {\n", "        if true {\n"),
    ("the sign of the other side goes", "let _changed = self.change(side, Step::NoWaiter);", "let _changed = self.change(Side::Read, Step::NoWaiter);"),
    ("nothing left clears a newer edge", """    if word / EDGE == seen.0 / EDGE {
        Some(word & !READY)
    } else {
        None
    }
""", "    Some(word & !READY)\n"),
    ("nothing left clears the sign of the waiters", "        Some(word & !READY)\n", "        Some(word & !(READY | WAITING))\n"),
    ("without waiters the side is not ready either", "    word & !WAITING\n", "    word & !(WAITING | READY)\n"),
]


def verify(folder, text):
    (folder / "src/readiness.rs").write_text(text)
    return subprocess.run([VERUS, folder / "proofs/readiness.rs"], cwd=ROOT, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)


def check_locks(text):
    """The proof says what holds at `unlock`. So a guard may not end in another way."""
    for body in text[text.index("    fn unlock("):].split(" fn ")[1:]:
        name = body[:body.index("(")].split("<")[0]
        _, *locked = re.split(r"self\.lock\(\)|self\.enter\(side\) else \{\s*return false;\s*\}", body)
        ends = sum(part.count("return") + 1 for part in locked)
        # Its caller gets the guard.
        ended = body.count("self.unlock(table)") + (name == "enter" and body.count("\n        Some(table)\n"))
        if ended != ends or "self.enter(" in body and not locked or "self.table" in body or name != "unlock" and "drop(table)" in body:
            raise SystemExit(f"readiness.rs: {name} does not end the lock with unlock")


def main():
    source = (CRATE / "src/readiness.rs").read_text()
    check_locks(source)
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as folder:
        folder = Path(folder)
        for name in ("src", "proofs"):
            (folder / name).mkdir()
        (folder / "proofs/readiness.rs").write_text((CRATE / "proofs/readiness.rs").read_text())
        result = verify(folder, source)
        if result.returncode:
            raise SystemExit(result.stdout)
        for reason, old, new in WRONG:
            if source.count(old) != 1:
                raise SystemExit(f"review the text of: {reason}")
            result = verify(folder, source.replace(old, new))
            # A wrong rule and not a program that does not compile.
            refused = "precondition not satisfied", "postcondition not satisfied", "invariant not satisfied", "assertion failed"
            if result.returncode == 0 or not any(r in result.stdout for r in refused) or "verification results::" not in result.stdout:
                raise SystemExit(f"not refused: {reason}\n{result.stdout}")
            print("Rejected:", reason)
    print(f"Rejected {len(WRONG)} wrong rules")


if __name__ == "__main__":
    main()
