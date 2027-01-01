"""Swap each call that runs code of the user with the statement before and after it.

    python3 scripts/swap-calls.py list SOURCE...
    python3 scripts/swap-calls.py run [PART/PARTS] SOURCE... -- CARGO_TEST_ARGUMENTS...

cargo-mutants changes expressions, never the order of statements. But a waker or a destructor can
block, so what stands before such a call matters (docs/checking.md, "Code of the user that stops").

The results go to swaps.out in the form of cargo-mutants, for scripts/mutation-gaps.py. A swap that
does not compile is left out. SOURCE is a file or a directory. The sources have to be formatted.
With 0/7 only every seventh swap runs, beginning with the first.
"""
from pathlib import Path
import json
import os
import re
import signal
import subprocess
import sys

from rust_source import blank, close

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "swaps.out"
LIMIT = 400
# Calls that run a waker or a destructor of the user, here or further down.
CALL = re.compile(
    r"\b(?:call|discard|isolated|run_batch|finish_observer|retire_\w+)\(|crate::task::(?:call|discard)\b"
    r"|\.(?:wake|deliver|leave_seat|give_back\w*|finished|released|offered|notify_guarded|answer_waiters|expire|evict)\("
    r"|\b(?:driver|seats|vacancy|pinned)\.closed?\(|\bdrop\((?!locked|state|guard|inbox|pending|pair|waiting|sources)"
)

# A test module has a body to skip; a declaration of a separate file does not.
TEST_MODULE = re.compile(
    r"(?m)^#\[cfg\(\s*(?:all\(\s*)?test(?=[\s,)])[^\]]*\]\s*"
    r"(?:#\[[^\]]*\]\s*)*mod \w+\s*\{"
)


def statements(lines, at):
    """Return the block around a line as ranges of lines, one for each statement, and the index of
    the one that begins there. None if no statement begins there."""
    indent = len(lines[at]) - len(lines[at].lstrip())

    def depth(number):
        line = lines[number]
        return len(line) - len(line.lstrip()) if line.strip() else None

    first = at
    while first > 0 and (depth(first - 1) is None or depth(first - 1) >= indent):
        first -= 1
    last = at
    while last + 1 < len(lines) and (depth(last + 1) is None or depth(last + 1) >= indent):
        last += 1
    found, start = [], None
    for number in range(first, last + 1):
        if start is None:
            if depth(number) is None:
                continue
            start = number
        text = lines[number].strip()
        # Attributes and comments belong to what follows.
        if text.startswith(("//", "#[")):
            continue
        after = next((n for n in range(number + 1, last + 1) if depth(n) is not None), None)
        follows = lines[after].strip() if after else ""
        ends = text.endswith((";", "}")) and (after is None or depth(after) == indent)
        if ends and not follows.startswith((".", "else", "}")):
            found.append((start, number + 1))
            start = None
    for index, (begin, end) in enumerate(found):
        if begin <= at < end:
            return found, index
    return None


def swaps(path, text):
    """Yield (line of the call, name, changed text)."""
    if path.name == "tests.rs" or path.name.endswith("_tests.rs"):
        return
    lines = text.splitlines(keepends=True)
    code = blank(text)
    tests = set()
    for module in TEST_MODULE.finditer(code):
        end = close(code, module.end() - 1)
        tests.update(range(code.count("\n", 0, module.start()), code.count("\n", 0, end) + 1))
    done, function = set(), "?"
    for at, line in enumerate(lines):
        if at in tests:
            continue
        if named := re.search(r"\bfn (\w+)", line):
            function = named[1]
        if line.lstrip().startswith(("//", "#[", "use ")) or not CALL.search(line) or re.search(r"\bfn ", line):
            continue
        block = statements(lines, at)
        # Alone in its block, it moves together with what is around it.
        inner = at
        while block and len(block[0]) == 1 and lines[inner].startswith(" " * 9):
            indent = len(lines[inner]) - len(lines[inner].lstrip())
            while not lines[inner].strip() or len(lines[inner]) - len(lines[inner].lstrip()) >= indent:
                inner -= 1
            block = statements(lines, inner)
        if block is None:
            continue
        found, index = block
        for other, side in ((index - 1, "before"), (index + 1, "after")):
            if not 0 <= other < len(found):
                continue
            (a, b), (c, d) = sorted((found[index], found[other]))
            if (a, d) in done or re.search(r"\b(return|break|continue)\b", "".join(lines[c:d])):
                continue
            done.add((a, d))
            changed = lines[:a] + lines[c:d] + lines[b:c] + lines[a:b] + lines[d:]
            yield at + 1, f"swap with the statement {side} in {function}", "".join(changed)


def sources(names):
    for name in names:
        path = ROOT / name
        yield from sorted(path.rglob("*.rs")) if path.is_dir() else [path]


def cargo(arguments, log, limit):
    """Return the exit code, or None after the limit."""
    process = subprocess.Popen(["cargo", *arguments], cwd=ROOT, stdout=log, stderr=log, start_new_session=True)
    try:
        return process.wait(limit)
    except subprocess.TimeoutExpired:
        os.killpg(process.pid, signal.SIGKILL)
        process.wait()
        return None


def run(names, arguments, part=0, parts=1):
    (OUTPUT / "log").mkdir(parents=True)
    kinds = {kind: [] for kind in ("caught", "timeout", "missed", "unviable")}
    outcomes = []

    def judge(name, log_path, arguments):
        with open(log_path, "w") as log:
            if cargo(["test", "--no-run", *arguments], log, 1800) != 0:
                return "unviable"
            if name != "nothing" and "Compiling" not in log_path.read_text():
                return "unviable"
            code = cargo(["test", *arguments], log, LIMIT)
        kind = "timeout" if code is None else "missed" if code == 0 else "caught"
        if kind == "timeout":
            outcomes.append({"summary": "Timeout", "scenario": {"Mutant": {"name": name}}, "log_path": str(log_path.relative_to(OUTPUT))})
        return kind

    def baseline(arguments, filename):
        log = OUTPUT / "log" / filename
        if judge("nothing", log, arguments) != "missed":
            raise SystemExit(f"The tests fail without a change, see {log}")

    baseline(arguments, "baseline.log")
    features = {
        ROOT / "crates/ritsu/src/io/test_clock.rs": ("ritsu", "test-clock"),
        ROOT / "crates/ritsu/src/io/readiness.rs": ("ritsu", "retained-readiness"),
        ROOT / "crates/ritsu-core-proto/src/probe.rs": ("ritsu-core-proto", "test-clock"),
    }
    count = 0
    for path in sources(names):
        text = path.read_text()
        chosen = []
        for number, swap in enumerate(swaps(path, text)):
            if count % parts == part:
                chosen.append((number, swap))
            count += 1
        if not chosen:
            continue
        # A rebuild alone does not mean that the changed block was compiled.
        tests = arguments
        if (selection := features.get(path)) and selection[0] in arguments:
            package, feature = selection
            tests = ["--features", f"{package}/{feature}", *arguments]
            baseline(tests, f"baseline-{package}-{feature}.log")
        # The next change has to be built. If it is not, this system does not use the file.
        with open(OUTPUT / "log/clean.log", "w") as log:
            cargo(["test", "--no-run", *tests], log, 1800)
        for number, (line, what, changed) in chosen:
            name = f"{path.relative_to(ROOT)}:{line}:1: {what}"
            try:
                path.write_text(changed)
                kind = judge(name, OUTPUT / f"log/{path.stem}-{line}-{number}.log", tests)
            finally:
                path.write_text(text)
            kinds[kind].append(name)
            print(f"{kind:8} {name}", flush=True)
    for kind, lines in kinds.items():
        (OUTPUT / f"{kind}.txt").write_text("".join(line + "\n" for line in lines))
    (OUTPUT / "outcomes.json").write_text(json.dumps({"outcomes": outcomes}))


def main(arguments):
    if arguments[:1] == ["list"]:
        for path in sources(arguments[1:]):
            for line, what, _ in swaps(path, path.read_text()):
                print(f"{path.relative_to(ROOT)}:{line}:1: {what}")
    elif arguments[:1] == ["run"] and "--" in arguments:
        at = arguments.index("--")
        names, part, parts = arguments[1:at], 0, 1
        if names and re.fullmatch(r"\d+/\d+", names[0]):
            part, parts = map(int, names.pop(0).split("/"))
        run(names, arguments[at + 1 :], part, parts)
    else:
        raise SystemExit(__doc__)


if __name__ == "__main__":
    main(sys.argv[1:])
