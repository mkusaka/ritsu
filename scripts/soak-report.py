"""Check the final native sample and emit a Markdown job summary."""
import math
import pathlib
import sys


def fields(lines, key):
    rows = [line for line in lines if line.startswith(key + "=")]
    if len(rows) != 1:
        raise ValueError(f"Expected one {key} record, got {len(rows)}")
    return dict(word.split("=", 1) for word in rows[0].split())


def require(ok, message):
    if not ok:
        raise ValueError(message)


def number(field):
    return int(field.removeprefix("Some(").removesuffix(")"))


def report(log, seconds, scheduler="ticket-stealing", stall_ms=None):
    lines = log.splitlines()
    require(scheduler in ("atomic-stealing", "ticket-stealing"), "Unsupported scheduler")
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
    require(values["fd_after"] <= values["fd_before"], "Descriptor growth")
    samples = int(trend["post_warmup_samples"])
    require(samples >= 2, "Insufficient samples after warmup")
    slope = float(trend["rss_kib_per_hour"].removeprefix("Some(").removesuffix(")"))
    require(math.isfinite(slope), "Missing RSS trend")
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
