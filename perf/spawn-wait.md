# Waiting for a worker seat

A single producer submitted 1,024 tasks to one worker and then joined
them in order. Every result had to match its submission index.
The [harness](src/bin/spawn_wait.rs) uses the same LocalExecutor
controller for Ritsu and Tokio. Ritsu uses spawn_wait. Tokio acquires
an owned semaphore permit before spawning and drops it on body exit.
The limit applies to outstanding task bodies, not the number of handles.
No benchmark adds a retry loop around try-spawn.

The worker either returns its index immediately or performs 2,048
iterations of a wrapping arithmetic loop first. Fixed is Runtime::new.
Inline and bounded are the experimental inline and embedded backends.
Bounded uses a 512-byte limit. The experiment has no escaping wakers.
The capacity of 1 forces frequent handoffs. At 32 the extra work lets
the producer get ahead of the consumer. At 1,024 the batch fits.

## Exploratory Linux run

Each row is the median of six measured batches after dropping round
zero. Each batch starts a fresh runtime, warms it with one task and
allocates the controller vectors before timing. Order rotates each
round. Both threads share CPUs 2 and 3 on a loaded guest. Process-wide
allocator instrumentation and per-submit timestamps affect throughput.
Treat the [raw data](spawn-wait.csv) as a functional comparison and an
allocation check. Timing differences require a quieter host to rank
implementations.

Time per task includes admission and all joins. The p99 column is the
median of per-batch admission p99s. Pending counts submissions with at
least one Pending poll, including cooperative yields. Ritsu had 15 of
these even with 1,024 seats. Tokio's controller runs outside the Tokio
scheduler and had none there.

| Work | Seats | Backend | Pending | µs/task | Admission p99 µs | Allocations | Bytes |
| ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 0 | 1 | fixed | 1018 | 15.76 | 48.98 | 3073 | 164120 |
| 0 | 1 | inline | 1011.5 | 16.63 | 75.21 | 1025 | 114968 |
| 0 | 1 | bounded | 1016.5 | 16.40 | 78.57 | 1025 | 147736 |
| 0 | 1 | tokio | 1017 | 17.17 | 92.40 | 1024 | 262144 |
| 0 | 32 | fixed | 41 | 0.48 | 0.97 | 3073 | 166360 |
| 0 | 32 | inline | 15 | 0.38 | 0.46 | 1024 | 116928 |
| 0 | 32 | bounded | 16 | 0.37 | 0.74 | 1025 | 147736 |
| 0 | 32 | tokio | 4 | 0.62 | 6.36 | 1024 | 262144 |
| 0 | 1024 | fixed | 15 | 0.37 | 0.51 | 3072 | 178880 |
| 0 | 1024 | inline | 15 | 0.36 | 0.44 | 1024 | 125888 |
| 0 | 1024 | bounded | 15 | 0.30 | 0.41 | 1024 | 147456 |
| 0 | 1024 | tokio | 0 | 0.51 | 5.19 | 1024 | 262144 |
| 2048 | 1 | fixed | 1020 | 20.71 | 61.68 | 3073 | 164120 |
| 2048 | 1 | inline | 1020.5 | 20.75 | 63.02 | 1025 | 114968 |
| 2048 | 1 | bounded | 1020.5 | 20.28 | 57.94 | 1025 | 147736 |
| 2048 | 1 | tokio | 1021.5 | 20.55 | 56.93 | 1024 | 262144 |
| 2048 | 32 | fixed | 975.5 | 10.27 | 30.45 | 3073 | 166360 |
| 2048 | 32 | inline | 964.5 | 9.96 | 26.55 | 1025 | 117208 |
| 2048 | 32 | bounded | 955.5 | 10.34 | 31.60 | 1025 | 147736 |
| 2048 | 32 | tokio | 946.5 | 9.76 | 27.56 | 1024 | 262144 |
| 2048 | 1024 | fixed | 15 | 10.14 | 1.04 | 3072 | 245440 |
| 2048 | 1024 | inline | 15 | 9.97 | 0.32 | 1024 | 196288 |
| 2048 | 1024 | bounded | 15 | 6.12 | 0.23 | 1024 | 147456 |
| 2048 | 1024 | tokio | 0 | 9.68 | 1.41 | 1024 | 262144 |

For one seat and the arithmetic body, median batch allocations
were 3,073 for fixed, 1,025 for both inline layouts and 1,024 for
Tokio. Even with over 1,000 pending submissions, waiting did not add a
new allocation on each retry. For this workload the separate inline
route allocated fewer bytes than embedding at one seat. The ordering
reversed with 1,024 seats. This one-producer run does not measure
fairness under competition or establish a default size threshold.

```sh
cargo build --release --locked --manifest-path perf/Cargo.toml --bin spawn_wait
taskset -c 2,3 perf/target/release/spawn_wait > perf/spawn-wait.csv
```
