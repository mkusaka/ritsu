# ritsu-stress

Seeded stress and model tests for ritsu. They use only the public API and know
nothing about the implementation. The crate is not published.

```sh
cargo +stable test -p ritsu-stress --features test-clock
```

The feature adds the suite `clock.rs`. Without it the clock of ritsu is left
unchanged, which workspace builds rely on.

Each test runs new cases for half a second. A failure or a hang prints the test,
the seed and a replay command that preserves the I/O and TCP settings and the
`test-clock` feature. The undivided WebSocket test records its client and server
phases even before a replay. With wire tracing enabled it also records offered
and completed I/O at both ends, without logging payloads. The watchdog prints
at most 300 entries from each trace and how late it noticed the deadline. For this
trace on Linux it adds wait channels, thread scheduler counters and the
process's registered epoll events and timerfd settings, if available.

## Settings

| Variable | Meaning | Default |
| --- | --- | --- |
| `RITSU_STRESS_SECS` | Seconds per test. Use it for long runs | 0.5 |
| `RITSU_STRESS_BASE` | Start of the seed sequence. Change it to explore other cases | 0 |
| `RITSU_STRESS_SEED` | Run only this case and record its operations | |
| `RITSU_STRESS_REPEAT` | How often to run that case | 1 |
| `RITSU_STRESS_STEPS` | Steps of a model case, to replay a shortened one | set by the test |
| `RITSU_STRESS_HANG_SECS` | Time limit of one case. A hang ends the process with an error | 120 |
| `RITSU_STRESS_IO` | `worker` or `thread` selects who waits for sockets in every runtime and local executor, see [driver](../../docs/driver.md) | the default of each |
| `RITSU_STRESS_TCP` | TCP connections that one test process may open. Zero disables TCP | 200 |
| `RITSU_STRESS_SHOW_INJECTED` | Also print the panics that tests cause on purpose | |
| `RITSU_STRESS_WS_WIRE` | Trace socket and TLS operation boundaries in `questions_with_and_without_tls` | off |

```sh
# A long run with other seeds.
RITSU_STRESS_SECS=60 RITSU_STRESS_BASE=$RANDOM cargo +stable test --release -p ritsu-stress -- --nocapture
# Replay one case of a threaded test until it fails again.
RITSU_STRESS_SEED=123 RITSU_STRESS_REPEAT=1000 cargo +stable test -p ritsu-stress channel_storm
```

A seed fixes every choice of a test. For tests ending in `_model` this
reproduces the run exactly. After a failure they also search for the smallest
number of steps that still fails. Tests with threads, timers or sockets depend
on the schedule as well, so repeat their seeds. They may still not fail again.

## TCP connections

A closed TCP connection blocks a local port for some time, and every program on
the machine shares about 16,000 of them on macOS. The suites therefore use Unix
sockets for almost every case. Each test process opens at most 200 TCP
connections and at most 100 per minute, also in long runs. A test that needs TCP
stops when that is used up. New tests must ask `socket::allow_tcp` first.

If no port is free, the report says `ENVIRONMENT PROBLEM`. That is not a bug of
ritsu. Wait a minute and repeat the test.

## Suites

| File | What it checks |
| --- | --- |
| `channels.rs` | Every channel kind against a sequential model: order, capacity, closing, replies |
| `sync.rs` | Locks, permits, signals, barriers, phasers and cells against sequential models |
| `executors.rs` | `LocalExecutor` with aborts, late wakes and panics |
| `runtime.rs` | Every `Runtime` constructor: results, destruction, capacity, fairness, shutdown |
| `admission.rs` | Waiting spawns against plain ones, drops and shutdown |
| `futures.rs` | Future sets, shared futures, streams, supervision, rate limits |
| `clock.rs` | Timers and intervals under a test clock |
| `storm.rs` | Channels and locks between worker threads with dropped operations |
| `streams.rs` | Pipes, TCP, Unix sockets, timers, idle connections, driver restarts |
| `net.rs` | Split streams, hand-polled readiness, datagrams, connection setup and end |
| `http.rs` | HTTP and HTTPS requests with reuse, drops and pipelining |
| `ws.rs` | WebSocket messages over TCP, Unix sockets and TLS |
| `blocking.rs` | Blocking pools, cursor files, positional file drivers |
| `reentrant.rs` | Wakers that use the object that wakes them, or panic |
| `regressions.rs` | Fixed usability issues that no other suite covers |
| `harness.rs` | The harness itself, with faulty objects |

## Finding missed wakes

`Probe` polls a future by hand and records the wakes of every waker it used.
`explore` starts, polls and drops such futures at random. From time to time it
serves all wakes until none is left and then polls every remaining future once
more. A future that completes at that point was ready without a wake. The
explorer also rejects wakes of replaced wakers and wakers that survive the
future. Some polls run with an exhausted cooperative budget.

## Known issues

Known issues are ignored tests. Mark a new one that way, and name its row of the
usability backlog in [docs/plan.md](../../docs/plan.md) or explain the bug or
the mismatch with the documentation. Remove the attribute together with the fix.

The two ignored fixtures in `harness.rs` fail on purpose and stay ignored.

## Changing task and spawn errors

Only `src/adapter.rs` names the error types of tasks, spawns and blocking jobs.
Update it when they change. A new worker option needs one more entry in
`CONSTRUCTORS` there. Every suite that starts workers then uses it.
