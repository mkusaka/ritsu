"""Check Linux recovery soak classifications and endpoint resource counts."""
import pathlib
import re
import sys


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def report(log, seconds, *, checkpoints=False):
    def extract(prefix, expression):
        lines = [line for line in log.splitlines() if line.startswith(prefix)]
        require(len(lines) == 1, f"Expected one {prefix} record")
        match = re.fullmatch(expression, lines[0])
        require(match, f"Malformed {prefix} record")
        return tuple(map(int, match.groups()))

    waves, lost, worst, elapsed, fd, threads, end_fd, end_threads = extract(
        "double_loss waves=",
        r"double_loss waves=(\d+) requests=(\d+) worst_ms=(\d+) elapsed_ms=(\d+) "
        r"before=\((\d+), (\d+)\) after=\((\d+), (\d+)\)",
    )
    p50, p95, p99, overflow = extract(
        "wave_ms ", r"wave_ms p50=(\d+) p95=(\d+) p99=(\d+) overflow=(\d+)"
    )
    a, b, c, d, delayed = extract(
        "fault_max_ms ",
        r"fault_max_ms lost=(\d+) lost_denied=(\d+) delayed=(\d+) "
        r"delayed_denied=(\d+) delayed_requests=(\d+)",
    )
    require(waves > 0 and elapsed >= seconds * 1000, "Incomplete soak")
    require(lost == 4 * waves and delayed == 2 * waves, "Missing lane")
    require(0 < end_fd <= fd and end_threads <= threads, "Resource growth")
    require(0 < p50 <= p95 <= p99 <= min(worst, 10000), "Invalid quantiles")
    require(overflow <= waves and (overflow > 0) == (worst >= 10000), "Overflow mismatch")
    for percentile, value in ((50, p50), (95, p95), (99, p99)):
        rank = (waves * percentile + 99) // 100
        require((value == 10000) == (rank > waves - overflow), "Overflow rank mismatch")
    progress = [line for line in log.splitlines() if line.startswith("fault_progress ")]
    if progress or checkpoints:
        require(len(progress) == waves // 256, "Missing recovery checkpoint")
        previous = 0
        for index, line in enumerate(progress, 1):
            match = re.fullmatch(
                r"fault_progress waves=(\d+) worst_ms=(\d+) resources=\((\d+), (\d+)\)", line)
            require(match, "Malformed recovery checkpoint")
            step, high, descriptors, _ = map(int, match.groups())
            require(step == 256 * index and previous <= high <= worst, "Invalid checkpoint")
            # The isolated harness can be quiescent with no Ritsu threads.
            require(descriptors > 0, "Invalid resource sample")
            previous = high
    require(min(a, b, c, d) > 0 and max(a, b, c, d) <= worst <= elapsed, "Impossible maximum")
    return (
        f"### {waves:,} six-lane waves over {elapsed:,} ms\n\n"
        f"P50 / p95 / p99 / max in ms were {p50} / {p95} / {p99} / {worst}. "
        f"{overflow} waves reached the ten-second bin.\n\n"
        "| Path | Requests | Reaper max (ms) | Spawn denied max (ms) |\n"
        "| --- | ---: | ---: | ---: |\n"
        f"| Data and first drain missing | {lost:,} | {a} | {b} |\n"
        f"| Data delayed until first scan | {delayed:,} | {c} | {d} |\n\n"
        f"FDs {fd} to {end_fd}. Threads {threads} to {end_threads}."
    )


def pressure_report(log, seconds, paired=False, mixed=False):
    records = re.findall(
        r"^descriptor pressure checked requests=(\d+) elapsed_ms=(\d+) worst_ms=(\d+) "
        r"peak_idle_fd=(\d+) before=\((\d+), (\d+)\) after=\((\d+), (\d+)\)$",
        log, re.M,
    )
    require(len(records) == 1, "Expected one pressure result")
    count, elapsed, worst, peak, fd, threads, end_fd, end_threads = map(int, records[0])
    require(count > 0 and elapsed >= seconds * 1000 and 0 < worst <= elapsed,
            "Incomplete pressure run")
    require(0 < end_fd <= peak == fd and end_threads <= threads, "Pressure leak")
    require(sum(line.startswith("descriptor pressure checked") for line in log.splitlines()) == 1,
            "Malformed or duplicate pressure record")
    classifications = [line for line in log.splitlines() if line.startswith(("paired ", "mixed "))]
    require(len(classifications) == int(paired or mixed), "Unexpected pressure classification")
    detail = ""
    if mixed:
        require(not paired, "Choose either mixed or paired pressure")
        groups = re.findall(
            r"^mixed waves=(\d+) reaper_lost=(\d+) reaper_delayed=(\d+) "
            r"local_lost=(\d+) local_delayed=(\d+)$", log, re.M)
        require(len(groups) == 1, "Expected one mixed pressure result")
        waves, *lanes = map(int, groups[0])
        require(lanes == [waves] * 4 and count == 4 * waves, "Unbalanced mixed run")
        detail = f"{waves:,} waves with both recovery owners and both loss modes. "
    elif paired:
        pairs = re.findall(r"^paired waves=(\d+) lost=(\d+) delayed=(\d+)$", log, re.M)
        require(len(pairs) == 1, "Expected one paired pressure result")
        waves, lost, delayed = map(int, pairs[0])
        require(waves == lost == delayed and count == 2 * waves, "Unbalanced paired run")
        detail = f"{waves:,} pairs of delayed and double-loss writes. "
    return (
        f"\n### Descriptor exhaustion during the six-lane workload\n\n"
        f"{detail}{count:,} recoveries in {elapsed:,} ms, maximum {worst:,} ms. "
        f"Idle FDs {fd} to {end_fd}, peak {peak}. Threads {threads} to {end_threads}."
    )


if __name__ == "__main__":
    duration = int(sys.argv[2])
    print(report(pathlib.Path(sys.argv[1]).read_text(), duration, checkpoints="--mixed" in sys.argv[4:]))
    if len(sys.argv) > 3:
        print(pressure_report(pathlib.Path(sys.argv[3]).read_text(), duration,
                              "--paired" in sys.argv[4:], "--mixed" in sys.argv[4:]))
