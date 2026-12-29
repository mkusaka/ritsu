# Overload and recovery

Protocol fixed before rehearsal. This measures overload of a service with an
outstanding-work limit, not the maximum packet rate of the scheduler. No
replacement decision depends on these numbers.

One round per free job (two physical cores x64, four arm64), three rounds
on the large host. Rotate new, present, Tokio left one place each round.
Use one server worker on two cores and two on four. Use separate physical
cores for server and open-loop client, excluding SMT siblings. One process
per arm and round, same process through recovery and cleanup. Eight slots per
worker: new runtime task limit, present per-worker capacity, or Tokio owned
semaphore permit held through completion. A common blocking accept loop
submits one task per connection. B means no slot: one planned request refused
at admission, not a failed TCP connect. A admits one byte of request and a
50 ms asynchronous backend delay before reply. Separate connection, admission
and request errors by stage, exception and errno. There is no retry.

* First offer twice the delay-only ceiling (320/s per worker) for five seconds.
  Require busy replies and at least two successes/s. Capacity C is successful
  requests per second in this cohort, rounded. Drain and settle one second.
* At each of 1.2, 2 and 10 C, schedule 10 s at floor(C/2), 20 s high,
  immediately 20 s at floor(C/2). Never wait for responses to issue arrivals.
  Assign replies by scheduled start; nearest-rank p99 and p99.9 in ms from
  that instant through successful response. Report errors separately. Recovery
  is the end of the first two consecutive nonempty one-second post-load
  windows whose p99 is at most pre-load p99; null means not observed in 20 s.
* Void the factor if calibration or any component misses planned outcomes,
  client CPU reaches 90% of one CPU, p99 launch lag exceeds 5 ms, any launch
  lags over 100 ms or a generic OS error suggests local resource exhaustion.
  Two-second client timeout. Do not discard poor server outcomes as outliers.
* Finally send incomplete bodies for 10 s at C rounded down to even. Alternate
  leaving after byte one (EOF cancels a timer) and waiting for a 25 ms server
  deadline (cancels a pending read). Require exactly half each and a valid
  generator. Two seconds after drain compare with warmed post-calibration idle:
  exact task, place, source, timer and descriptor counts; RSS no more than
  1024 KiB above baseline for allocator retention. Linux VmHWM is cumulative
  peak, VmRSS sampled after each recovery and after storm, both KiB. New uses
  driver inventory. Present counts outstanding tasks as places; Tokio counts
  alive tasks and used permits. Both use application socket and sleep lifetime
  gauges, not private driver registrations. All arms also report those gauges.

## Reproducing the run

On Linux with Python 3.11+, from the repository root:

```sh
export CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0
cargo +1.101.0 build --locked --manifest-path perf/baseline/Cargo.toml --release --features proto --bin overload
OVERLOAD_BIN=perf/baseline/target/release/overload python3 perf/multicore/test_overload.py
python3 perf/multicore/overload.py --workers 1 --out overload.jsonl
```

For the free workflow use `prototype.yml` with `groups=["overload"]`,
`hosts=[1]`, `checks=false`, `rounds=1`, `workers=1` on `ubuntu-24.04`
or `workers=2` on `ubuntu-24.04-arm`. Do not mix other groups into this job.
The artifact `baseline-overload-1` includes the environment and one JSON line
per arm with every window, outcome histogram, lag and client CPU fraction.
`void` excludes a trial from comparisons. `storm_complete` and `returned`
are observations, not reasons to erase a leak or a refusal. Check storm `void`
separately. Failure to come back by the cutoff does not imply a permanent leak.

For the integrator only: on the 32-core arm64 host use `--workers 8 --full`.
Eight client processes stripe the global sequence by index, on separate cores
with one common monotonic epoch. A saturated stripe invalidates the whole
sample. Nine server lifetimes at 168 s each require 25.2 minutes before drains,
client synchronization, setup and compilation. Budget 35 minutes, about **$0.66**
at the [previous arm64 rate](multicore.md#runs-and-cost) of $0.01875/minute;
a 45-minute job cap would cost about $0.84. This assumes the same 32-core
allocation behind the 30-vCPU label; verify topology and price first.

## After replacement: soak

For a continuous 24 h or longer use a self-hosted Linux runner or a supervised
process on an existing dedicated host outside GitHub-hosted jobs (six-hour
limit). Keep the same server PID through repeated cycles, rotate load order,
and checkpoint per-cycle raw counts, post-drain RSS and peak to disk hourly.
Compare each idle snapshot to the original warm baseline, not to the previous
cycle. Stop on a stuck drain; retain the last good and first bad inventories.
On existing hardware this takes 24 host-hours/day and no additional runner
fee, excluding electricity. A free fallback is five sequential five-hour jobs
with a fresh process each time ($0 at the public-repo rate); that checks
repetition, **not** 24 h retention. At the above hosted rate 24 billed hours
would be $27, before setup, not a quote for a self-hosted machine.
