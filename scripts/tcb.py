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


def contracts(text):
    """Yield verus_only conditions that could give the verifier different code.

    A contract, an import or a proof block may depend on the verifier. Other
    statements may not, because Verus would then check code that never runs.
    """
    code = re.sub(r"//[^\n]*", "", text)
    for match in re.finditer(r"\bverus_\w*(?:only|keep_ghost)\w*", code):
        before, after = code[:match.start()], code[match.end():]
        contract = before.endswith("cfg_attr(") and re.match(
            r",\s*(?:verus_(?:spec|verify)|verifier::exec_allows_no_decreases_clause)\b", after)
        imported = before.endswith("#[cfg(") and re.match(r"\)\]\s*(?:pub(?:\([^)]*\))?\s+)?use\b", after)
        ghost = before.endswith("#[cfg(") and re.match(r"\)\]\s*proof(?:_decl|_with)?!", after)
        # A block of definitions is fine if every function in it is a specification.
        defined = before.endswith("#[cfg(") and re.match(r"\)\]\s*verus!\s*\{(.*?)\n\}\n", after, re.S)
        if defined and not re.search(r"(?<!\bspec )\bfn\b", defined[1]):
            continue
        if not (contract or imported or ghost):
            yield code.count("\n", 0, match.start()) + 1


def unverified(text):
    """Yield functions without a contract in a file that attaches contracts.

    Verus skips such a function without a message unless verified code calls it.
    """
    contract = re.compile(r"(?m)^#\[cfg_attr\(verus_only,\s*verus_spec\b")
    if not re.search(r"cfg_attr\(verus_only,\s*verus_spec", text):
        return
    previous = 0
    for match in re.finditer(r"(?m)^(?:pub(?:\([^)]*\))? )?(?:async |const |unsafe )*fn (\w+)", text):
        # Adjacent functions need separate contracts even without a blank line.
        if not contract.search(text[previous:match.start()].rsplit("\n\n", 1)[-1]):
            yield match[1]
        previous = match.end()


if __name__ == "__main__":
    approved = Counter(SITES.read_text().splitlines())
    observed = Counter(scan())
    if approved != observed:
        for label, diff in (("new", observed - approved), ("removed", approved - observed)):
            for item in diff.elements():
                print(f"{label}: {item}")
        raise SystemExit("Review the safety contracts and update docs/unsafe-sites.txt")
    print(f"Checked {sum(observed.values())} safety declarations and operations")

    # Verus must verify the same statements that rustc compiles.
    misused = [
        f"{source.relative_to(ROOT)}:{line}"
        for source in sorted(ROOT.glob("crates/*/src/**/*.rs"))
        for line in contracts(source.read_text())
    ]
    if misused:
        raise SystemExit("Use verus_only only for contracts, imports and proof blocks:\n" + "\n".join(misused))

    skipped = [
        f"{source.relative_to(ROOT)} {name}"
        for source in sorted(ROOT.glob("crates/*/src/**/*.rs"))
        for name in unverified(source.read_text())
    ]
    if skipped:
        raise SystemExit("These functions have no contract, so no proof checks them:\n" + "\n".join(skipped))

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
