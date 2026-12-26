# Choosing a wake storage limit

The [benchmark](../perf/src/bin/embedded_wakes.rs) compares separate,
bounded and fully embedded wake routes. Limits cover the combined
future, result, signal and control fields before Arc metadata. Each
batch warms up with one empty task before measurements. These data
come from the fixed-placement default revision before the join error and
spawn rejection API updates. An independent prototype using a typed join
error and returning rejected futures gave identical allocation and
retention counts on every row.

The [limit sweep](../perf/wake-limits.csv) repeats the escaped-waker test
on CPUs 1–3 with each of eight limits. Each row below sums ten independent
256-job batches. Eight batches capture 0, 64, 128, 256, 512, 1024, 2048 or
4096 bytes. Two more return an extra 256 or 4096 bytes with no capture.
All sizes have equal weight. Each batch has its own runtime. Retained bytes
sum deallocations on final wake across those runtimes, including the shared
route. The host was busy, so the median times in the CSV are diagnostic only.

| Limit | Allocations | Allocated bytes | Retained bytes |
| ---: | ---: | ---: | ---: |
| 0 | 5,110 | 3,563,120 | 103,280 |
| 128 | 4,864 | 3,561,472 | 127,856 |
| 256 | 4,352 | 3,557,376 | 226,160 |
| 512 | 3,840 | 3,553,280 | 406,384 |
| 1024 | 3,584 | 3,551,232 | 562,032 |
| 2048 | 3,328 | 3,549,184 | 848,752 |
| 4096 | 3,072 | 3,547,136 | 1,397,616 |
| Unlimited | 2,560 | 3,543,040 | 3,543,920 |

512 bytes is the smallest tested limit that embeds both a 256-byte capture
and a separate job with a 256-byte result. It saves 1,270 allocations versus
separate signals at a cost of 303,104 more retained bytes. Doubling to 1024
saves another 256 allocations at a cost of 155,648 more retained bytes.
This makes 512 a candidate for a workload with these sizes. Choosing a
default also needs the matched worker TCP measurements. Production task
sizes, signal reuse and waker lifetimes can change that trade-off.

```sh
cargo +stable build --release --locked --manifest-path perf/Cargo.toml --bin embedded_wakes
taskset -c 1-3 perf/target/release/embedded_wakes --sweep | python3 perf/wake_limits.py
```

The summarizer drops round zero, checks that allocation and retention
counts agree across all ten measured rounds and verifies that increasing
the limit never switches a job back to separate signals.

The [signal reuse control](../perf/wake-reuse.csv) replaces each escaping
waker with a no-op waker of the same size. It clones and immediately drops
the real signal before returning Ready. Run the same command with
`--reuse` instead of `--sweep`. With no retained signals the comparison
changes. Separate signals cost 2,560 allocations and 3,461,120 bytes.
At 512 bytes the total is 2,565 allocations and 3,502,280 bytes. Unlimited
embedding costs 2,560 allocations and 3,543,040 bytes. The small warm-up
embeds at 512, so each of the five larger batches allocates one reusable
signal. The allocation advantage depends on signal escape, and a workload
that can reuse signals may prefer separate storage.
