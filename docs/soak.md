# Runtime and file soak

Run from the repository root. Build separately so the wall clock guard covers the workload and shutdown.

```sh
cargo +stable build --release --locked -p ritsu --features uring --example soak
RITSU_SOAK_SECONDS=150 timeout 180s target/release/examples/soak
```

To require native execution on Linux, run the same release binary with the strict flag.

```sh
RITSU_REQUIRE_URING=1 RITSU_SOAK_SECONDS=150 timeout 180s target/release/examples/soak
```

Any value of `RITSU_REQUIRE_URING` selects `Policy::Native`. Unset the variable for automatic selection. Strict mode propagates setup failures even when ring support was omitted at build time. Check that a successful strict run reports `backend=Native`.

The default target is 60 seconds. For a longer run increase both deadlines. Each batch has a five-second async deadline. The outer process timeout also covers a blocked executor or shutdown. The example uses a scratch file in the system temporary directory, removes it on normal exit and pauses three milliseconds between batches.

Each round exercises four work-stealing workers and an eight-slot [file driver](files.md).

1. Eight tasks each write and read a distinct 4 KiB block. They verify the round number, task marker and byte counts.
2. Each task requests a second read and immediately races cancellation against dispatch. The task checks for `Interrupted` if cancellation won and a full read otherwise.
3. A second group of eight permanently pending tasks is aborted and joined. A weak reference checks that every captured token was released.
4. Every 256 rounds the example prints elapsed time, completed rounds, cancellation wins and the running peak descriptor count and current resident set size (RSS) on Linux with procfs. RSS comes from the `Rss` field in `/proc/self/smaps_rollup`, in KiB. Missing RSS readings appear as `None`.

Shutdown joins the runtime and driver, checks the final 32 KiB file length and compares the descriptor count against the warmed baseline. The baseline is taken after timer initialization and before starting workers. Both baseline and final readings include the open scratch file. Descriptor growth across shutdown fails the run. RSS is observational, since allocator caches and newly resident code can survive worker shutdown. Between-batch peaks can miss transient spikes. These samples cannot establish absence of leaks.

## Local release runs

Linux denied ring setup with EPERM. The strict command with a one-second target exited with status 1 at setup. With the strict flag unset, `Policy::Auto` selected blocking workers even with the feature enabled. A 62,003 ms run completed 18,024 rounds and 288,384 jobs, including 144,192 aborted jobs. Of 432,576 accepted file operations, 92,282 were cancelled before dispatch. Descriptor counts were eight before and after, with eight as the maximum between-batch sample. No batch timed out. This run predates RSS sampling.

A second run with RSS sampling completed in 150,002 ms on the blocking backend. Across 42,647 rounds the runtime processed 682,352 jobs including 341,176 aborted jobs. Of 1,023,528 file operations, 227,376 were cancelled before dispatch. No batch timed out.

| Measurement | Before starting workers | Sampled peak across 166 readings | After shutdown |
| --- | ---: | ---: | ---: |
| Open descriptors | 8 | 8 | 8 |
| Resident memory (KiB) | 1,504 | 1,984 | 1,968 |

The last between-batch RSS reading was 1,968 KiB. These are short, paced runs on cached regular files. Multi-hour behavior remains unmeasured.

## Strict Linux CI

[Job 160638112802](https://github.com/mkusaka/ritsu/actions/runs/51955892601/job/160638112802)
ran the native backend for 5,003 ms at f804cbe after 13 strict tests.
It completed 1,415 rounds, 22,640 jobs and 33,960 accepted operations,
including 10,216 queued file cancellations and 11,320 aborted jobs.
Descriptors returned from ten to ten, with a sampled peak of fourteen.
RSS changed from 3,704 to 4,220 KiB. This debug smoke run confirms
native execution. It cannot be compared to local release throughput.
