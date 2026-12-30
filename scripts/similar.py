#!/usr/bin/env python3
"""Fail if production code gained a near-verbatim copy of a function.

    python3 scripts/similar.py [--tool PATH] [--threshold 0.95]

similarity-rs compares the syntax trees of two functions. Pairs from MIN_LINES
lines and the threshold on have to be listed in similar.txt under the reason why
they stay apart. A new pair has two ways out: merge the functions, or list the
pair. Only merge what changes for the same reason.

For Rust the tool compares functions of the same file only. So this script picks
pairs that share most of their tokens, also across crates, and gives each pair to
the tool as a file of its own.

It finds copies, not two ways to do the same job. Copies of a race and of a read
loop that were merged in December 2026 scored 83% and 89%, less than unrelated
functions. A lower threshold prints a list for a reader, for example 0.9.

A listed pair that is no longer found is only reported, because an edit can move
a pair across the threshold and back. Remove the line if the pair was merged.
"""
import argparse
from collections import Counter
from itertools import combinations
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
# Other versions score differently. 0.3.1 reports thousands of pairs. CI builds the commit in ci.yml.
VERSION = "similarity-rs 0.5.1"
MIN_LINES = 10
SHARED = 0.6
# Written alike in every type. Rust asks for one of each.
BOILERPLATE = {"fmt", "drop", "default"}

RUST = runpy.run_path(str(Path(__file__).with_name('proof-coverage.py')))
TEST_MODULE = re.compile(r"#\[cfg\(test\)\]\s*mod tests\s*\{")
START = re.compile(r"^[ \t]*(?:pub(?:\([^)]*\))? )?(?:(?:const|async|unsafe) )*fn (\w+)", re.M)
TEST = re.compile(r"#\[(?:\w+::)?test\b[^\n]*\]\s*(?:#\[[^\n]*\]\s*)*$")
TOKEN = re.compile(r"\w+|[^\s\w]")
PAIR = re.compile(r"(\d+)\.rs:\d+-\d+ \w+ (\w+) <-> \S+ \w+ (\w+)\n\s+Similarity: ([\d.]+)%")


def functions(text):
    """Name, source and tokens of each function that is long enough."""
    # Comments and literals could hold braces. Keep all positions.
    code = RUST['blank'](text)
    for tests in TEST_MODULE.finditer(code):
        end = RUST['close'](code, tests.end() - 1)
        code = code[:tests.start()] + ' ' * (end - tests.start()) + code[end:]
    for match in START.finditer(code):
        depth, end = 0, match.end()
        # The body starts at the first brace outside of the parameters.
        while end < len(code) and (depth or code[end] not in "{;"):
            depth += (code[end] in "([") - (code[end] in ")]")
            end += 1
        if code[end:end + 1] != "{":
            continue
        depth, end = 1, end + 1
        while depth and end < len(code):
            depth += (code[end] == "{") - (code[end] == "}")
            end += 1
        source = text[match.start():end]
        if (source.count("\n") + 1 >= MIN_LINES and match[1] not in BOILERPLATE
                and not TEST.search(code[:match.start()])):
            yield match[1], source, Counter(TOKEN.findall(code[match.start():end]))


def candidates(found):
    sized = [(item, item[2].total()) for item in found]
    for (left, a), (right, b) in combinations(sized, 2):
        enough = SHARED * (a + b) / 2
        if min(a, b) >= enough and (left[2] & right[2]).total() >= enough:
            yield left, right


def similar(sources, tool, threshold):
    """Count the similar pairs in a mapping from path to text."""
    found = [(f"{path}:{name}", source, tokens) for path, text in sorted(sources.items())
             for name, source, tokens in functions(text)]
    chosen = list(candidates(found))
    pairs = Counter()
    if not chosen:
        return pairs
    with tempfile.TemporaryDirectory() as folder:
        for number, (left, right) in enumerate(chosen):
            Path(folder, f"{number}.rs").write_text(f"{left[1]}\n{right[1]}\n")
        report = subprocess.run(
            [tool, ".", "--threshold", str(threshold), "--min-lines", str(MIN_LINES)],
            cwd=folder, check=True, text=True, stdout=subprocess.PIPE).stdout
    for number, first, second, _ in PAIR.findall(report):
        names = [side[0] for side in chosen[int(number)]]
        # A function inside of another one is not the pair in question.
        if [first, second] == [name.rsplit(":", 1)[1] for name in names]:
            pairs[" ~ ".join(sorted(names))] += 1
    return pairs


def accepted(text):
    """Listed pairs. Each needs a comment with the reason above its group."""
    pairs, reason = Counter(), False
    for number, line in enumerate(text.splitlines(), 1):
        if line.startswith("# "):
            reason = True
        elif not line.strip():
            reason = False
        elif not reason or line.count(" ~ ") != 1 or line.split(" ~ ") != sorted(line.split(" ~ ")):
            raise ValueError(f"similar.txt:{number}: expected a reason, then sorted pairs")
        else:
            pairs[line] += 1
    return pairs


def main():
    options = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    options.add_argument("--tool", default="similarity-rs")
    options.add_argument("--threshold", type=float, default=0.95)
    options = options.parse_args()
    found = subprocess.run([options.tool, "--version"], text=True, stdout=subprocess.PIPE).stdout.strip()
    if found != VERSION:
        commit = re.search(r"SIMILARITY: (\w+)", (ROOT / ".github/workflows/ci.yml").read_text())[1]
        sys.exit(f"This needs {VERSION}, not {found or 'nothing'}. Install it anywhere and name it with --tool:\n"
                 f"cargo install --locked --git https://github.com/mizchi/similarity --rev {commit} similarity-rs --root FOLDER")
    # A tool that cannot find a copy would let everything pass.
    body = "".join(f"    call_{n}(value);\n" for n in range(MIN_LINES))
    probe = {name: f"fn work(value: u8) {{\n{body}}}\n" for name in ("a.rs", "b.rs")}
    if similar(probe, options.tool, options.threshold).total() != 1:
        sys.exit("similarity-rs did not find a plain copy")
    sources = {str(path.relative_to(ROOT / "crates")).replace("/src/", "/"): path.read_text()
               for path in ROOT.glob("crates/*/src/**/*.rs") if not path.stem.endswith("tests")}
    now = similar(sources, options.tool, options.threshold)
    known = accepted((ROOT / "scripts/similar.txt").read_text())
    for line in (known - now).elements():
        print(f"no longer similar: {line}")
    new = list((now - known).elements())
    for line in new:
        print(f"new: {line}")
    print(f"{now.total()} similar pairs, {len(new)} without a reason in scripts/similar.txt")
    return bool(new)


if __name__ == "__main__":
    sys.exit(main())
