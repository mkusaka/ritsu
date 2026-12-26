"""Measure two release channels binaries on the same CPU sets under Linux."""
import csv
import io
import os
import resource
import subprocess
import sys


def sample(binary, cpus, kind):
    previous = resource.getrusage(resource.RUSAGE_CHILDREN)
    output = subprocess.check_output(
        ["taskset", "-c", cpus, binary, kind], text=True, timeout=30
    )
    current = resource.getrusage(resource.RUSAGE_CHILDREN)
    (row,) = csv.DictReader(io.StringIO(output))
    assert row["kind"] == kind and row["capacity"] == "1"
    return (
        row["elapsed_ns"],
        round((current.ru_utime - previous.ru_utime) * 1e9),
        round((current.ru_stime - previous.ru_stime) * 1e9),
        row["p99_ns"],
    )


def main(before, after, label="hint"):
    allowed = sorted(os.sched_getaffinity(0))
    if len(allowed) < 2:
        raise RuntimeError("at least two logical CPUs required")
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(
        ["cpus", "kind", "round", "build", "elapsed_ns", "user_ns", "system_ns", "p99_ns"]
    )
    versions = [("before", before), (label, after)]
    for iteration in range(9):
        for cpus in [str(allowed[0]), ",".join(map(str, allowed))]:
            for kind in ["spsc", "mpsc", "mpmc"]:
                for version, binary in versions:
                    writer.writerow(
                        [cpus, kind, iteration, version, *sample(binary, cpus, kind)]
                    )
                    sys.stdout.flush()
        versions.reverse()


if __name__ == "__main__":
    main(*sys.argv[1:])
