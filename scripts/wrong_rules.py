"""Change a production file to wrong rules. Its proof has to refuse each one."""
from pathlib import Path
import os
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
VERUS = os.getenv("VERUS", ".tools/verus-x86-linux/verus")
# A wrong rule and not a program that does not compile.
REFUSED = "precondition not satisfied", "postcondition not satisfied", "invariant not satisfied", "assertion failed"


def refuse(crate, production, proof, wrong, *options, also=(), expected=REFUSED):
    """`wrong` has a reason, a text that occurs once, and what replaces it. The proof reads `also` too."""
    source = (ROOT / crate / production).read_text()
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as folder:
        folder = Path(folder)
        def copy_at(path):
            return folder / (ROOT / crate / path).resolve().relative_to(ROOT)

        for path in (production, proof, *also):
            copy_at(path).parent.mkdir(parents=True, exist_ok=True)
            copy_at(path).write_text((ROOT / crate / path).read_text())

        def verify(text):
            copy_at(production).write_text(text)
            return subprocess.run([VERUS, copy_at(proof), *options], cwd=ROOT, text=True,
                                  stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

        result = verify(source)
        if result.returncode:
            raise SystemExit(result.stdout)
        for reason, old, new in wrong:
            if source.count(old) != 1:
                raise SystemExit(f"review the text of: {reason}")
            result = verify(source.replace(old, new))
            if (result.returncode != 1 or not any(r in result.stdout for r in expected)
                    or "verification results::" not in result.stdout):
                raise SystemExit(f"not refused: {reason}\n{result.stdout}")
            print("Rejected:", reason)
    print(f"Rejected {len(wrong)} wrong rules")
