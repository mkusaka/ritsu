# Load skew after first poll

## Invariant before measurement

Every job is initially movable. Once started, its owner remains the
same across all wakes, polls and cleanup. Two workers each hold 16
suspended jobs before the controller assigns work. Sixteen jobs receive
the same CPU workload in every trial. Only their distribution across
the original owners changes. The other 16 remain parked until explicit
teardown. No release, migration or extra admission is permitted in the
measurement interval except completion of an active job.

A future migration design would need to keep the payload pinned, exclude
a second poller, transfer exactly one capacity credit and redirect or
retire every pre-transfer wake. This benchmark changes none of those
rules. It measures the potential cost of owner affinity before considering
a change.

## Measurements

The [benchmark](src/bin/started_skew.rs) uses the real worker APIs.
Each job registers a one-shot receiver before reporting its first owner.
The controller confirms 16 registrations on each worker, then starts a
balanced, 12/4 or 16/0 subset. It alternates the busier worker across
rounds. The controller runs on CPU 3. Two pinned warm-up jobs bind the
worker threads to CPUs 1 and 2 before measuring. Submission uses regular
movable jobs. Every resumed poll checks its original thread identity.

Each active job computes a fixed number of integer operations, measures
one cooperative yield, then repeats for 1,024 turns. Each trial therefore
has 16,384 yield samples. Elapsed time runs from first activation through
the last active job. The controller cancels the parked jobs afterwards.
[Raw data](started-skew.csv) include a warm-up round and nine measured
rounds per configuration. The table shows median elapsed milliseconds
and median per-round p99 yield latency for the largest workload, 4,096
rotate-and-add operations per turn.

| Backend | Active split | Elapsed ms | Yield p99 µs |
| --- | ---: | ---: | ---: |
| Work stealing | 8/8 | 21.52 | 40.61 |
| Work stealing | 12/4 | 29.93 | 45.15 |
| Work stealing | 16/0 | 39.92 | 69.71 |
| Atomic slots | 8/8 | 20.18 | 41.02 |
| Atomic slots | 12/4 | 29.93 | 58.78 |
| Atomic slots | 16/0 | 39.67 | 66.58 |

When all runnable jobs were on one worker, elapsed time rose by 1.85×
and 1.97× respectively. At zero work, work stealing changed from 1.90 ms
to 1.99 ms and atomic slots from 1.12 ms to 2.17 ms. Small jobs are
especially sensitive to the load on this shared host.

For CPU-heavy jobs whose work becomes known only after admission, try
splitting off movable units of work before considering migration of a
started future. The balanced runs show the potential gain from placement.
They do not measure the cost of rerouting a live task or demonstrate that
moving a started task is safe.

```sh
cargo +stable test --release --locked --manifest-path perf/Cargo.toml --bin started_skew
cargo +stable build --release --locked --manifest-path perf/Cargo.toml --bin started_skew
RITSU_SKEW_CPUS=1,2 taskset -c 3 perf/target/release/started_skew
```
