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

## Planted faults

`plant=` puts a fault in, to see that the program notices it.

| Fault | Noticed | What it says |
| --- | --- | --- |
| `task`: one detached task that never ends, in the fourth round | After that round | `tasks: 3` and not 2, and `1 (0) core::future::pending::Pending<()>` |
| `wake`: the wake of one timer goes nowhere | After 60 s | `timers=1` began and did not end, all workers asleep, no timer left, `1 (0) ...LostWake<...Sleep>` |
| `memory`: 1 KiB for each request | After 30 s of a run of 120 s | 42,672 KiB in the warm-up and 65,984 now |

The first version of the last fault went unnoticed. The compiler had left the allocation out.
