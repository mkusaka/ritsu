# Soak of the task cores

`core_soak` puts mixed load on a task core and looks after every round whether anything is left.
It exists because the paths of the new core for `Spread::Shortest` and `Spread::Home` are new and
nothing had run them for longer than a benchmark. Both cores run the same
[load](../crates/ritsu-compat/examples/core_soak/load.rs), so they can be compared until the
[replacement](task-core-stage2.md).

```sh
cargo +stable build --release --locked -p ritsu-compat --all-features \
    --features ritsu-core-proto/diagnostics --example core_soak
target/release/examples/core_soak spread=home seconds=9000
target/release/examples/core_soak core=fixed seconds=120
```

[main.rs](../crates/ritsu-compat/examples/core_soak/main.rs) lists the arguments.

## Load

A round starts 64 clients on four workers. Each does all of the following in an order of its own,
with sizes and times from the seed.

| Work | What it checks |
| --- | --- |
| HTTP over TLS, one to six requests on a connection, up to 300 kB | Every byte of the answer |
| WebSocket over TLS, one to eight messages | Every byte of the answer, and the close |
| Clients that break off before TLS, with garbage, inside a body or after a time limit | The server goes on |
| Timers up to 20 ms, each beside one of an hour that is dropped | None is early. The latest is reported |
| Blocking jobs, a quarter of them abandoned | The result |
| A scope with limits for tasks, bytes, jobs and time. The new core only | Nothing is charged at its end |
| Children that end, that are aborted and that are detached, and a local task | Values and cancellation |
| A turn of 1 to 30 ms, in one of 50 steps | |
| All workers blocked for 20 to 100 ms, in one of three rounds | Only that the round ends |

## What counts as a finding

- **Something is left.** After each round the tasks, places, sources, timers and descriptors have 30
  seconds to be exactly what they were after the first round. The present core only tells its
  number of tasks.
- **Memory grows.** Resident memory after a round may exceed the highest value of the warm-up by 16
  MiB. The warm-up is a sixth of the time and at least 10 seconds. Both were fixed before the first
  long run. The limit does not depend on the length of the run, so a longer run finds a smaller leak.
- **A hang.** No round ends for 60 seconds.
- A wrong result or an early timer, which panics.

The program then prints the seed, what began and did not end, what each worker does, the names of the
tasks with their number, and the counts of sources and timers. The seed gives the same work and not
the same order of threads.

## Runs

A long run is started by hand: `gh workflow run core-soak.yml -f seconds=9000`. It has to be
repeated on the version that replaces the present core. The later
[stage 2 fault-finding rehearsal](task-core-stage2-rehearsal.md#endurance-observation)
ran 9,000 s on the opt-in shared candidate, not the final replacement.

The [Linux run][run] used `5884675d`: `9ed82c49` with a temporary workflow. It tested the new
core from `9e5416e3` with runtime reporting added. **This does not meet the replacement condition.**
The run predates the scheduler changes of 29 December on main: returning the free queue slot
(`e42d27fe`), queuing a self-waking task earlier (`aae26d9a`) and switching the queues to variant A.

Resident memory is in KiB. For the long runs, the warm-up column gives the last sample before
1,500 s (at 1,498 and 1,496 s). For the short runs it gives the 10 s sample, not the end of the
20 s warm-up. The highs are the highest logged samples, not the per-round values used by the check.

| Date (JST) | Commit | Core / spread | Seconds | Rounds | Warm-up | Highest | Last | Finding | Run |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- |
| 2026-12-29 | `5884675d` | Present core | 120 | 436 | 18,844 | 20,208 | 18,980 | None | [short][run] |
| 2026-12-29 | `5884675d` | New, `own` | 120 | 601 | 17,832 | 19,228 | 19,228 | None | [short][run] |
| 2026-12-29 | `5884675d` | New, `home` | 120 | 589 | 16,280 | 19,040 | 17,980 | None | [short][run] |
| 2026-12-29 | `5884675d` | New, `shortest` | 9,000 | 40,006 | 22,576 | 28,132 | 26,368 | None | [long][run] |
| 2026-12-29 | `5884675d` | New, `home` | 9,000 | 40,056 | 24,044 | 28,036 | 25,188 | None | [long][run] |

From the first sample after warm-up to the last, RSS rose by 3,124 KiB for `shortest` and
1,356 KiB for `home`. Neither rose steadily to the end. The median samples in the last two
1,500 s intervals were 24,984 and 24,992 KiB for `shortest`, 25,784 and 25,764 KiB for `home`.
Rounds do not compare speed: most of a round is waiting and the seeds differ. `latest_timer` is
only a running maximum on a shared machine, not a latency measurement.

[run]: https://github.com/mkusaka/ritsu/actions/runs/52335916052

## Planted faults

`plant=` puts a fault in, to see that the program notices it.

| Fault | Noticed | What it says |
| --- | --- | --- |
| `task`: one detached task that never ends, in the fourth round | After that round | `tasks: 3` and not 2, and `1 (0) core::future::pending::Pending<()>` |
| `wake`: the wake of one timer goes nowhere | After 60 s | `timers=1` began and did not end, all workers asleep, no timer left, `1 (0) ...LostWake<...Sleep>` |
| `memory`: 1 KiB for each request | After 30 s of a run of 120 s | 42,672 KiB in the warm-up and 65,984 now |

The [short Linux job][run] detected all three faults with `spread=shortest`, including the rise
from 33,172 to 60,680 KiB after 30 s.

The first version of the last fault went unnoticed. The compiler had left the allocation out.
