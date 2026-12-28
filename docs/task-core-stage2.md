# Plan: the new core inside of ritsu

Stage 2 of the [report](task-core-report.md#what-adoption-costs), a proposal from 2026-12-28. Nothing here is built. A trial in a
throwaway copy answered what reading could not, see [the trial](#the-trial).

**Proposal: the feature only adds the new core. The program chooses it when it builds a runtime.**

```rust
Runtime::builder().core(Core::Moving).build()   // needs the feature moving-core
```

If the feature itself chose, one crate that turns it on would change the runtime of every other crate, because Cargo adds
features up. This way both cores can run in one program, and a crate that does not know the feature keeps what it had.
For our tests a variable `RITSU_CORE` sets the default. It is read only with the feature `internals`.

## What moves

| Now | Then |
| --- | --- |
| `ritsu-core-proto/src/*`, without the files below | `ritsu/src/moving/*`. `crate::` becomes `super::`, 38 places |
| Paths in the proofs, their three scripts, concurrent-types.txt and the lists of CI | New ones |
| base.rs | One file in each crate with the same names. In `ritsu` its paths begin with `crate::` |
| net.rs, udp.rs, unix.rs, split.rs, io.rs, supervise.rs | Not needed in `ritsu` once its own types can wait in the new driver |
| The crate `ritsu-core-proto` | A shell that compiles the moved files by one path. Its tests, the Loom and Shuttle builds and `perf/baseline` stay as they are |

The shell is needed: the simulated event queue is in `ritsu-check`, which depends on `ritsu` itself.

## One name, two cores

| Type | With the feature | Without it |
| --- | --- | --- |
| `Runtime`, `Spawner` | Hold one core or the other | As now |
| `RemoteTask`, `AbortHandle`, entries of `JoinSet` | Hold a handle of one core or the other | As now |
| `JoinError` | One type. The new reason "scope full" is added | The same |
| `Timer` and all of `time` | Registers where it is polled, as now. The new driver is a third place | As now |
| `Async` and all sockets | Choose at the first wait. A listener from `main` moves to the new driver once, as it moves to a worker now | As now |
| `LocalExecutor`, `spawn_local` | The present code, also beside the new core | As now |

The price with the feature is a branch for each spawn, join and wait. So speed is measured with the shell until step 5.

## Public behaviour

One source text serves both, because **the signatures stay in stage 2**. New signatures are stage 3.

| Call | On the new core in stage 2 | Who is affected |
| --- | --- | --- |
| `spawn` | Returns `Ok` unless the runtime is closed or full | Nobody |
| `capacity` | **Open question.** I propose workers times capacity as one limit for the runtime, if the program sets it | HTTP `serve`, `HyperExecutor`, the demo. All rely on a full runtime to slow down |
| `spawn_on`, `spawn_preferred` | As `spawn`. A wrong index is still an error | `HyperExecutor::on_worker`, tests, `perf` |
| `work_stealing`, `io_driver` | Ignored | The demo has options for both |
| `outstanding_tasks`, `outstanding_on` | The live tasks, which each worker has listed | Demo metrics, tests |

http, ws, tls and compat need no change to compile or run. The demo needs an option `--core`.

## What stage 1 still lacks

| Missing | Least that is needed |
| --- | --- |
| Shutdown that lets tasks finish, and one that does not wait | Refuse new tasks and wait until the lists are empty. Close and leave the threads |
| A source after its runtime has ended | Register again where it is polled. Today this is an error |
| Halves, `PollState`, `into_inner` and `SocketBuilder` over the new readiness | `PollState` keeps a ticket of the new table |
| More than 64 workers | An error from `build`. Today it is a panic |
| A runtime with one worker that is blocked | A decision: nobody fires its timers. Now the watchdog does |
| No poll after a bounded shutdown gave up | One test found such a poll. The worker has to look before it starts a task |
| Thread names, names of stuck tasks | Small. The budget and the time limit of a scope are on their way |

**Windows:** `ritsu` leaves sockets to async-io, which has a thread of its own, and workers sleep on a condition variable. The
least for the new core is an event queue with only a bell and a limit, about 25 lines. Sockets stay with async-io and wake by a waker.
So the promise about sockets of a blocked worker holds, but each event costs a thread switch, as now. A queue with IOCP can come later.

## Tests, proofs and CI

Minutes are estimates from today's suites. The limits are about nine minutes for a job and few jobs.

| What | How | More for a push | More for the daily run |
| --- | --- | ---: | ---: |
| Tests of all crates | One build with the feature, run twice. The present suite without it stays | 4 | 4 |
| Stress | `stress-moving` beside the two that exist | 2 | 5 |
| Demo with load and restarts | A third run | 0 | 7 |
| Soak test of `ritsu` | A second run with the variable | 0 | 3 |
| Miri for tasks | The histories, now started by hand | 0 | 4 |
| Windows and macOS | The tests a second time | 1 and 2 | 1 and 2 |
| Proofs, Loom, Shuttle | The same files at new paths. No second run | 0 | 0 |
| **Sum** | One more Linux job for a push | **9** | **26** |

Everything takes 86 minutes in 9 jobs today. Tests that only ask about the old design, such as pinning, get a list
with a reason for each. A test that is on the list and passes is an error, so the list cannot grow stale.

## The trial

macOS, with the features for processes, the test clock and diagnostics. Tasks and timers ran on the new core, sockets still on the reactor thread, without any capacity.

| Question | Answer |
| --- | --- |
| One text for `ritsu`, the shell and its Loom and Shuttle builds | Compiles |
| Present core with the feature on | All 881 tests of `ritsu` and 409 of the other crates pass |
| New core, tests of `ritsu` | 819 pass, 62 do not. The text of 44 names a worker or a full runtime. I have read the messages of less than half of the 62, so step 3 has to go through all |
| New core, http, ws, tls, compat, demo, stress | 402 pass, 7 do not: 6 expect a full runtime, 1 the name of a stuck task |
| Tests of the shell on the moved text | 58 of 60 chosen ones pass. Two were stopped by my limit of 30 s, which is too short for them |
| Proofs on the moved text | Readiness and task state pass. The rights of a task need a module around the file. The one for sleeping was not finished |
| Windows | Compiles. Never run there. The same small queue on macOS gives the same failures, except for one that passed |

**Not tried:** sockets in both drivers behind one `Async`. That is now the riskiest step.

## Steps

| Step | Taken back by | Stop if |
| --- | --- | --- |
| 1. Move the files, keep the shell. `ritsu` does not name them yet | A revert, paths only | A proof or count changes |
| 2. The missing shutdowns, the limit for a runtime and the small queue for Windows | A revert each | |
| 3. The feature, `Core`, tasks and timers behind the names. The second test run and the list | Switching the feature off | A test without the feature changes, or the list has an entry without a reason |
| 4. Sockets in the new driver, one kind after another: TCP, Unix, UDP, pipes. Each can stay with the reactor thread | A revert for each kind | More locks, calls or bytes than the shell |
| 5. The demo, stress and soak runs. Then measure through `ritsu` in place of the shell | Leaving the option out | More than 1.03 of the shell in CPU or p99 |

## Questions

1. Does the program choose the core, with the feature only making it available?
2. Does `capacity` limit the whole runtime on the new core? Without it, servers that count on it lose their protection.
3. May a runtime with a single worker lose its timers while that worker is blocked?
4. `LocalExecutor` keeps the present driver alive. Stage 5 can delete that only if it becomes a runtime without threads. Is that part of
   stage 2? I propose no.
