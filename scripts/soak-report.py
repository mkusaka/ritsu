"""Check the native time series and emit a Markdown job summary."""
import math
import pathlib
import statistics
import sys


def record(line):
    words = line.split()
    row = dict(word.split("=", 1) for word in words)
    require(len(row) == len(words), "Repeated field")
    return row


def fields(lines, key):
    rows = [line for line in lines if line.startswith(key + "=")]
    if len(rows) != 1:
        raise ValueError(f"Expected one {key} record, got {len(rows)}")
    return record(rows[0])


def require(ok, message):
    if not ok:
        raise ValueError(message)


def number(field):
    return int(field.removeprefix("Some(").removesuffix(")"))


def verify_samples(lines, values, trend, samples, slope):
    ms = count = cancelled = descriptors = peak = 0
    history = []
    for line in lines:
        if not line.startswith("ms="):
            continue
        row = {k: number(v) for k, v in record(line).items()}
        require(ms < row["ms"] <= values["ms"], "Nonmonotonic sample")
        require(row["rounds"] == count + 256, "Missing sample")
        require(0 <= row["file_cancel"] - cancelled <= 8 * 256, "Cancellation delta")
        require(0 < row["sampled_peak_fd"] >= descriptors, "Descriptor peak regressed")
        require(row["rss_kib"] > 0, "Missing RSS")
        ms, count, cancelled = row["ms"], row["rounds"], row["file_cancel"]
        descriptors = row["sampled_peak_fd"]
        peak = max(peak, row["rss_kib"])
        history.append((ms, row["rss_kib"]))
    tail = values["rounds"] - count
    require(0 <= tail < 256, "Missing final sample")
    require(0 <= values["cancelled_files"] - cancelled <= 8 * tail, "Wrong final cancellations")
    require(descriptors == values["sampled_peak_fd"], "Wrong descriptor peak")
    require(peak == values["sampled_peak_rss_kib"], "Wrong RSS peak")
    require(samples <= len(history), "Too many post-warmup readings")
    # Rust takes the timestamp immediately before printing. A sample
    # taken just before the warmup boundary can print after it.
    window = history[-samples:]
    require(window[0][0] >= 30000 and window[-1][0] - window[0][0] >= 119999,
            "Short RSS window")
    require(window[0][1] == number(trend["first_kib"]) and
            window[-1][1] == number(trend["latest_kib"]), "Wrong RSS endpoints")

    # Printed times are rounded down to milliseconds. The monitor
    # computes its online fit from the unrounded monotonic clock.
    timestamps, resident = zip(*window)
    fit = statistics.linear_regression(timestamps, resident).slope * 3600000
    require(math.isclose(fit, slope, abs_tol=0.01, rel_tol=0.001), "Wrong RSS trend")


def report(log, seconds, scheduler="ticket-stealing", stall_ms=None):
    lines = log.splitlines()
    require(scheduler in ("atomic-stealing", "ticket-stealing", "work-stealing"), "Unsupported scheduler")
    require(fields(lines, "scheduler") == {"scheduler": scheduler}, "Wrong scheduler")
    if stall_ms is not None:
        require(int(stall_ms) > 0 and fields(lines, "stall_ms") == {"stall_ms": str(stall_ms)},
                "Wrong native stall timeout")
    row = fields(lines, "backend")
    trend = fields(lines, "post_warmup_samples")
    require(row.pop("backend") == "Native", "Native ring required")
    values = {k: number(v) for k, v in row.items()}
    elapsed, rounds = values["ms"], values["rounds"]
    require(seconds > 0 and elapsed >= seconds * 1000, "Short run")
    require(rounds > 0 and values["jobs"] == 16 * rounds, "Wrong job count")
    require(values["files"] == 24 * rounds, "Wrong file count")
    require(values["aborted_jobs"] == 8 * rounds, "Incomplete cancellation")
    require(0 <= values["cancelled_files"] <= 8 * rounds, "Invalid file cancellations")
    require(0 < values["fd_after"] <= values["fd_before"], "Descriptor growth")
    samples = int(trend["post_warmup_samples"])
    require(samples >= 2, "Insufficient samples after warmup")
    slope = float(trend["rss_kib_per_hour"].removeprefix("Some(").removesuffix(")"))
    require(math.isfinite(slope), "Missing RSS trend")
    verify_samples(lines, values, trend, samples, slope)
    return f"""## Native endurance with {scheduler}

| Metric | Result |
| --- | ---: |
| Required stall timeout (ms) | {stall_ms if stall_ms is not None else 'unspecified'} |
| Duration (ms) | {elapsed:,} |
| Rounds | {rounds:,} |
| Jobs | {values['jobs']:,} |
| Files | {values['files']:,} |
| Aborted jobs | {values['aborted_jobs']:,} |
| Cancelled file operations | {values['cancelled_files']:,} |
| Descriptors before / after | {values['fd_before']} / {values['fd_after']} |
| Post-warmup samples | {samples:,} |
| RSS trend (KiB/hour) | {slope:.2f} |

RSS is observational. A finite run cannot establish absence of leaks."""


if __name__ == "__main__":
    print(report(pathlib.Path(sys.argv[1]).read_text(), int(sys.argv[2]), *sys.argv[3:]))
