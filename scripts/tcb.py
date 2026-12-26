"""Review tripwire for lexical changes to production Rust unsafe sites."""
from collections import Counter
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
SITES = ROOT / "docs" / "unsafe-sites.txt"


def scan():
    for source in sorted(ROOT.glob("crates/*/src/**/*.rs")):
        for line in source.read_text().splitlines():
            code = line.partition("//")[0].strip()
            if re.search(r"\b(?:unsafe|unsafe_code|unsafe_op_in_unsafe_fn)\b", code):
                yield f"{source.relative_to(ROOT)}  {code}"


if __name__ == "__main__":
    approved = Counter(SITES.read_text().splitlines())
    observed = Counter(scan())
    if approved != observed:
        for label, diff in (("new", observed - approved), ("removed", approved - observed)):
            for item in diff.elements():
                print(f"{label}: {item}")
        raise SystemExit("Review the safety contracts and update docs/unsafe-sites.txt")
    print(f"Checked {sum(observed.values())} safety declarations and operations")
