# Fixed-owner stress probes

Run the release example on Linux from the workspace root.

```sh
taskset -c 0-2 cargo run --release --locked -p ritsu --example stress
```

The coordinator and two workers share the same three logical CPUs. The OS
may migrate threads within the mask. A single runtime with capacity 256
per worker runs one discarded warmup round and ten recorded rounds.
All durations use wall-clock time from `Instant` in nanoseconds.

- **Remote wake.** A task on worker 0 sends its poll entry time and waker
  over a standard channel. The coordinator timestamps immediately before
  consuming the waker and waits for the next entry timestamp. Each row
  reports nearest-rank p50, p99 and p99.9 over 10,000 sequential wakes.
  The reply trip falls outside the interval. A wake may race the preceding
  poll, so the worker need not be parked. This closed loop cannot estimate
  tail latency under a sustained arrival rate.
- **Imbalance.** Each batch submits 256 tasks, each performing 8,192
  iterations of wrapping multiply-add and XOR in one poll. Balanced batches
  alternate workers. Skewed batches route every task to worker 0. Measurement
  starts before submission and ends after joining in submission order and
  computing the XOR checksum. The harness alternates batch order each round
  and checks that both checksums match.
- **Cancellation.** Each of 256 grouped tasks signals its first poll and
  then waits indefinitely. After all signals arrive, the coordinator times
  `abort_all` through completion of `join_all`. It checks every result for
  cancellation after stopping the clock. These tasks have no expensive
  cleanup and cannot model slow destructors.

## Sample run

AMD EPYC 9V74 80-Core Processor, x86_64 Linux, rustc 1.101.0, release
profile. These are observations from one shared environment. CPU placement,
host load and channel scheduling can affect the results. The change in wake
latencies in rounds 8–10 illustrates why a single run is insufficient to
establish a regression threshold.

```csv
sample,wake_p50_ns,wake_p99_ns,wake_p999_ns,balanced_ns,skewed_ns,cancel_ns
1,9103,23746,57717,1994025,4987264,188073
2,9740,23796,61217,2316019,5078382,282205
3,9870,24011,65474,1972152,5106365,195846
4,10030,27051,54282,1941836,4989247,483369
5,9704,21843,53390,2367798,5073705,258619
6,9715,22494,92549,1945602,4990539,417559
7,9590,23550,71613,2150130,3608357,212801
8,5408,8323,59760,2085332,4200580,306923
9,5418,7491,80220,2257581,3982751,218168
10,5428,8202,68803,2049048,4274000,190988
```
