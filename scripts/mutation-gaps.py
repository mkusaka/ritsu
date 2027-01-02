"""Compare the mutations that no test noticed with docs/mutation-gaps.txt.

    python3 scripts/mutation-gaps.py                 check the form of the list
    python3 scripts/mutation-gaps.py mutants.out...  judge results of cargo-mutants

A line of the list holds, separated by two spaces, a verdict, a file, the mutation, the
source line and a reason. The line stands in for its number, which changes too often.
Mark an operator as [op] to distinguish it from another identical operator on the line.
For repeated swap lines, append the next non-comment source line in [brackets]. For other
repeated lines, append the next three non-comment source lines together in [brackets].

    same             The behavior that anyone can observe is the same.
    accepted         A difference that is not worth a test. The reason says why.
    open YYYY-MM-DD  An exact known survivor that still needs triage or a test. Not an acceptance.

A survivor that is not in the list fails. A mutation that makes the tests hang counts as
noticed, if the log shows a test that did not end. Otherwise the run was only too slow, and
the mutation counts as a survivor. A run that ended early gives no verdict and fails. See
docs/checking.md.
"""
from pathlib import Path
import json
import os
import re
import sys

ROOT = Path(__file__).resolve().parents[1]
LIST = ROOT / "docs/mutation-gaps.txt"
VERDICT = re.compile(r"same|accepted|open \d{4}-\d\d-\d\d")


def listed(text):
    """Return {(file, mutation, source line): verdict} and the malformed lines."""
    known, wrong = {}, []
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip() or line.startswith("#"):
            continue
        parts = line.split("  ")
        if len(parts) != 5 or not VERDICT.fullmatch(parts[0]) or not all(parts):
            wrong.append(f"line {number} has another form: {line}")
        elif tuple(parts[1:4]) in known:
            wrong.append(f"line {number} is there twice")
        else:
            known[tuple(parts[1:4])] = parts[0]
    return known, wrong


def survivor(line, root=ROOT, mark=False, context=False):
    """Identify a mutant by source, optionally marking the operator or its context."""
    path, number, column, mutation = re.fullmatch(r"(.+?):(\d+):(\d+): (.+)", line).groups()
    lines = (root / path).read_text().splitlines()
    at = int(column) - 1
    index = int(number) - 1
    # A whole-body mutation can start on a blank line before the first expression.
    while not lines[index].strip():
        index += 1
    source = lines[index]
    if mark and (match := re.match(r"(?:replace|delete) ([^\w\s]+) (?:with|in) ", mutation)):
        op = match[1]
        if source.startswith(op, at):
            source = f"{source[:at]}[{op}]{source[at + len(op):]}"
    if context or (mark and mutation.startswith("swap with the statement ")):
        length = 1 if mutation.startswith("swap with the statement ") else 3
        following = [s for line in lines[index + 1:] if (s := line.strip()) and not s.startswith("//")]
        if following:
            source = f"{source.rstrip()} [{' '.join(following[:length])}]"
    return path, mutation, re.sub(r"\s+", " ", source.strip())


def cut_off(output):
    """Return the lines of timeout.txt whose logs show no test that hangs.

    The tests report one that runs for over a minute, and its end.
    """
    output, logs = Path(output), {}
    results = output / "outcomes.json"
    for result in json.loads(results.read_text())["outcomes"] if results.exists() else []:
        if result["summary"] == "Timeout":
            logs[result["scenario"]["Mutant"]["name"]] = output / result["log_path"]
    cut = []
    for line in (output / "timeout.txt").read_text().splitlines():
        log = logs.get(line)
        text = log.read_text(errors="replace") if log and log.exists() else ""
        last = re.split(r"(?m)^ +Running ", text)[-1]
        slow = re.findall(r"(?m)^test (\S+) has been running for over", last)
        ended = set(re.findall(r"(?m)^test (\S+) \.\.\. \w", last))
        if ended.issuperset(slow):
            cut.append(line)
    return cut


def unfinished(output):
    """Say what a verdict lacks, or return None. swap-calls.py writes all results at its end."""
    output = Path(output)
    if not (output / "caught.txt").exists():
        return f"{output.name} has no results"
    if not (output / "mutants.json").exists():
        return None
    planned = len(json.loads((output / "mutants.json").read_text()))
    done = sum(len((output / f"{kind}.txt").read_text().splitlines()) for kind in ("caught", "timeout", "missed", "unviable"))
    return None if done == planned else f"only {done} of {planned} mutations in {output.name} have a result"


def judge(outputs, known, root=ROOT):
    """Return the report and the survivors that are not in the list."""
    count, missed = {}, []
    for kind in ("caught", "timeout", "missed"):
        lines = [line for out in outputs for line in (Path(out) / f"{kind}.txt").read_text().splitlines()]
        count[kind] = len(lines)
        if kind == "missed":
            missed = [(line, survivor(line, root)) for line in lines]
    slow = [line for out in outputs for line in cut_off(out)]
    count["timeout"] -= len(slow)
    count["missed"] += len(slow)
    missed += [(line, survivor(line, root)) for line in slow]
    noticed = count["caught"] + count["timeout"]
    total = noticed + count["missed"]
    new = []
    for line, key in missed:
        if key not in known and (precise := survivor(line, root, mark=True)) not in known:
            if survivor(line, root, mark=True, context=True) not in known:
                new.append((line, precise))
    share = f"{100 * noticed / total:.0f}%" if total else "none"
    report = [
        f"{noticed} of {total} mutations noticed, {share}, {count['timeout']} of them by a hang",
        f"{len(missed) - len(new)} known survivors, {len(new)} new",
    ]
    if slow:
        report.append(f"{len(slow)} survivors were cut off by the limit of time, although no test hung")
    return report, new


def main(outputs):
    known, wrong = listed(LIST.read_text())
    if wrong:
        raise SystemExit("\n".join(wrong))
    waiting = sum(verdict.startswith("open") for verdict in known.values())
    report = [f"{len(known)} baseline entries: {len(known) - waiting} resolved, {waiting} open"]
    lacks = [reason for out in outputs if (reason := unfinished(out))]
    report += [f"NO VERDICT: {reason}" for reason in lacks]
    new = []
    if outputs := [out for out in outputs if (Path(out) / "caught.txt").exists()]:
        results, new = judge(outputs, known)
        report += results
    # For the list, once each is understood.
    report += [f"NEW: {line}\n    {'  '.join(('open DATE', *key, 'REASON'))}" for line, key in new]
    print("\n".join(report))
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a") as page:
            page.write("\n".join(f"- {line}" for line in report) + "\n")
    if lacks:
        raise SystemExit("No verdict, the run ended early")
    if new:
        raise SystemExit("Write a test for each new survivor, or add it to docs/mutation-gaps.txt")


if __name__ == "__main__":
    main(sys.argv[1:])
