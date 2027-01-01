"""Every public type that shares memory between tasks has a specification, or a reason.

Compares docs/concurrent-types.txt with the public structs of crates/ritsu/src, and with those
of crates/ritsu-core-proto/src under the prefix core/. A file counts if it uses locks or
atomics, or lies in channel/ or sync/. A line of the list is

    path  Type, Type  check TEST::NAME, ...   derived by ritsu-check, in the tests of its crate
    path  Type, Type  none YYYY-MM-DD reason  no specification yet, or none needed

See docs/checking.md.
"""
from pathlib import Path
import datetime
import re

ROOT = Path(__file__).resolve().parents[1]
LIST = ROOT / "docs/concurrent-types.txt"
SHARES = re.compile(
    r"\b(Mutex|Condvar|RwLock|OnceLock|Atomic\w+|Semaphore|Event|CancellationToken)\b"
)
# The prefix in the list, the sources and the tests.
CRATES = (
    ("", "crates/ritsu/src", "crates/ritsu-check/tests"),
    ("core/", "crates/ritsu-core-proto/src", "crates/ritsu-core-proto/tests"),
)


def public_types(root):
    for prefix, folder, _ in CRATES:
        source = root / folder
        for path in sorted(source.rglob("*.rs")):
            name = path.relative_to(source).as_posix()
            # The parts of the prototype that stand for the system are private.
            if (prefix + name).startswith("core/sys"):
                continue
            # Test modules come last. The attribute alone can belong to one item.
            text = re.split(r"#\[cfg\(test\)\]\s*mod \w+ \{", path.read_text())[0]
            # Public task handles share the moving core through private fields.
            if SHARES.search(text) or name.startswith(("channel", "sync", "group")) or name == "runtime/public.rs":
                for kind in re.findall(r"(?m)^\s*pub struct (\w+)", text):
                    yield prefix + name, kind


def problems(root, text, today):
    listed = {}
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        row = re.fullmatch(r"(\S+)  (\w+(?:, \w+)*)  (?:check (\w+::\w+(?:, \w+::\w+)*)|none (\S+) (\S.*))", line)
        if not row:
            yield f"line {number} has another form: {line}"
            continue
        path, types, checks, date, _ = row.groups()
        for kind in types.split(", "):
            if (path, kind) in listed:
                yield f"line {number} repeats {path} {kind}"
            listed[path, kind] = number
        if checks:
            for check in checks.split(", "):
                test, name = check.split("::")
                tests = next(c[2] for c in reversed(CRATES) if path.startswith(c[0]))
                client = root / f"{tests}/{test}.rs"
                # A client can define its checks with a macro of its own.
                if not client.exists() or not re.search(rf"\w+!\(\s*{name},", client.read_text()):
                    yield f"line {number} names a missing check {check}"
        else:
            try:
                if datetime.date.fromisoformat(date) > today:
                    yield f"line {number} has a date in the future"
            except ValueError:
                yield f"line {number} has no date"
    found = set(public_types(root))
    for path, kind in sorted(found - listed.keys()):
        yield f"{path} {kind} is public and not in the list. Write a check, see docs/checking.md"
    for path, kind in sorted(listed.keys() - found):
        yield f"{path} {kind} is in the list and not in the sources"


if __name__ == "__main__":
    errors = list(problems(ROOT, LIST.read_text(), datetime.date.today() + datetime.timedelta(1)))
    if errors:
        raise SystemExit("\n".join(errors))
    lines = [line for line in LIST.read_text().splitlines() if line and not line.startswith("#")]
    checked = sum("  check " in line for line in lines)
    print(f"{checked} rows of concurrent types with a specification, {len(lines) - checked} without")
