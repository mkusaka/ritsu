"""Check Linux recovery soak classifications and endpoint resource counts."""
import pathlib
import re
import sys


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def report(log, seconds):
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
    require(0 < end_fd <= fd and 0 < end_threads <= threads, "Resource growth")
    require(0 < p50 <= p95 <= p99 <= min(worst, 10000), "Invalid quantiles")
    require(overflow <= waves and (overflow > 0) == (worst >= 10000), "Overflow mismatch")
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


if __name__ == "__main__":
    print(report(pathlib.Path(sys.argv[1]).read_text(), int(sys.argv[2])))
