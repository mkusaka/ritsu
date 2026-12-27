"""Count the system calls of timers in the prototype. Needs Linux and strace.

    python3 perf/timer_calls.py PROGRAM     PROGRAM is the example `timers`

Prints the median of three differences between N and 2N operations, for each call.
"""
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile

from socket_calls import counts

WORK = ("sleep", "outside", "many", "request", "request-timeout", "lone", "lone-timeout")
COUNT = 2000


def traced(program, work, count):
    with tempfile.TemporaryDirectory() as directory:
        output = Path(directory) / "counts"
        subprocess.run(["strace", "-f", "-qq", "-c", "-o", output, program, work, str(count)],
                       check=True, timeout=300)
        return {name: calls for name, (calls, _) in counts(output).items()}


def main():
    print("| Work | Calls per operation | Each |\n| --- | ---: | --- |")
    for work in WORK:
        rounds = []
        for _ in range(3):
            once, twice = (traced(sys.argv[1], work, n) for n in (COUNT, 2 * COUNT))
            rounds.append({name: (twice.get(name, 0) - once.get(name, 0)) / COUNT
                           for name in once.keys() | twice.keys()})
        names = {name for calls in rounds for name in calls}
        parts = {name: statistics.median(calls.get(name, 0) for calls in rounds) for name in names}
        total = statistics.median(sum(calls.values()) for calls in rounds)
        text = ", ".join(f"{name} {value:.3f}" for name, value in
                         sorted(parts.items(), key=lambda part: -part[1]) if value >= 0.001)
        print(f"| {work} | {total:.2f} | {text} |", flush=True)


if __name__ == "__main__":
    main()
