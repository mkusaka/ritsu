"""Break one place in a production file for a negative control.

    python3 scripts/mutate.py SOURCE DESTINATION OLD NEW

OLD is literal text. It must occur exactly once outside the contracts, or the
script fails. A contract often repeats the condition that it states. Changing
both would make the broken code correct again, and changing nothing would test
the original.
"""
from pathlib import Path
import re
import sys

# A contract, an invariant or a proof block. All of them vanish without Verus.
GHOST = re.compile(r"#\[cfg_attr\(verus_only|#\[cfg\(verus_only\)\]\s*proof(?:_decl)?!\s*(?=[{(])")


def ghosts(text):
    """Yield the range of every contract, invariant and proof block."""
    for match in GHOST.finditer(text):
        start = match.start() if text[match.end() - 1] == "y" else match.end()
        depth = 0
        for end in range(start, len(text)):
            depth += (text[end] in "([{") - (text[end] in ")]}")
            if depth == 0 and text[end] in ")]}":
                yield match.start(), end + 1
                break


def mutate(text, old, new):
    hidden = list(ghosts(text))
    sites = [
        m.start() for m in re.finditer(re.escape(old), text)
        if not any(start < m.end() and m.start() < end for start, end in hidden)
    ]
    if len(sites) != 1:
        raise ValueError(f"expected one {old!r} outside the contracts, found {len(sites)}. Update this control")
    return text[:sites[0]] + new + text[sites[0] + len(old):]


if __name__ == "__main__":
    if len(sys.argv) != 5:
        raise SystemExit(__doc__)
    source, destination, old, new = sys.argv[1:]
    try:
        Path(destination).write_text(mutate(Path(source).read_text(), old, new))
    except ValueError as error:
        raise SystemExit(f"{source}: {error}")
