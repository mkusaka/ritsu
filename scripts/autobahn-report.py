"""Check the JSON summaries written by the Autobahn test suite."""
from collections import Counter
import json
import sys

# Informational cases have no required outcome. A non-strict result follows the
# RFC but reports a violation later than the suite prefers. It is printed.
PASSED = {"OK", "NON-STRICT", "INFORMATIONAL"}
# Groups 1 to 7, 9 and 10 have about 300 cases. Far fewer mean a broken run.
MINIMUM = 200


def check(path):
    with open(path) as file:
        agents = json.load(file)
    problems = []
    if not agents:
        problems.append("no agent was tested")
    for agent, cases in agents.items():
        print(f"{path}: {agent}, {len(cases)} cases")
        if len(cases) < MINIMUM:
            problems.append(f"only {len(cases)} cases ran")
        for kind in ("behavior", "behaviorClose"):
            counts = Counter(case[kind] for case in cases.values())
            print(f"  {kind}: " + ", ".join(f"{n} {name}" for name, n in sorted(counts.items())))
        for number, case in cases.items():
            results = (case["behavior"], case["behaviorClose"])
            if not PASSED.issuperset(results):
                problems.append(f"case {number}: {results[0]}, close {results[1]}")
            elif "NON-STRICT" in results:
                print(f"  case {number} is non-strict")
    return problems


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("usage: autobahn-report.py INDEX_JSON...")
    failures = [f"{path}: {problem}" for path in sys.argv[1:] for problem in check(path)]
    if failures:
        raise SystemExit("\n".join(failures))
