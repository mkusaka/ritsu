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

    # Report review surface separately from the unsafe-site inventory.
    # These lexical counts include conditional sources and omit expansions.
    for src in sorted(ROOT.glob("crates/*/src")):
        sources = list(src.rglob("*.rs"))
        lines = [
            line.partition("//")[0]
            for source in sources
            for line in source.read_text().splitlines()
        ]
        macros = sum(len(re.findall(r"\bmacro_rules\s*!", line)) for line in lines)
        includes = sum(len(re.findall(r"\binclude\s*!", line)) for line in lines)
        print(f"{src.parent.name}: {len(sources)} sources, {macros} macro_rules!, {includes} include!")
