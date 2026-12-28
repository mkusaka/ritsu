# Plan: the new core inside of ritsu

Stage 2 of the [report](task-core-report.md#what-adoption-costs). Nothing here is built. The idea and the answers to
[four questions](#decided-and-open) are agreed. The move begins once the rules for sleeping workers are settled, because their proofs
and measurements use the present paths. [Trials](#the-trials) in a throwaway copy answered what reading could not.

**The feature only adds the new core. The program chooses it when it builds a runtime.**

```rust
Runtime::builder().core(Core::Moving).build()   // needs the feature moving-core
```

If the feature itself chose, one crate that turns it on would change the runtime of every other crate, because Cargo adds
features up. This way both cores can run in one program, and a crate that does not know the feature keeps what it had.
For our tests a variable `RITSU_CORE` sets the default. It is read only with the feature `internals`.

## What moves

| Now | Then |
| --- | --- |
| `ritsu-core-proto/src/*`, without the files below | `ritsu/src/moving/*`. `crate::` becomes `crate::moving::`, 40 places. The shell has a module of that name too |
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
| `Async` and all sockets | Belong to the driver of the thread that makes them. A listener from `main` moves to the new one at its first wait there | As now |
| `LocalExecutor`, `spawn_local` | The present code, also beside the new core | As now |

**Without the feature nothing changes, because none of this is compiled.** With it, the present core pays for each operation on a socket:

| Linux, Rust 1.101, [run](https://github.com/mkusaka/ritsu/actions/runs/52311974498) | Without | With |
| --- | ---: | ---: |
| System calls | | The same |
| Instructions outside the kernel: a write and a read that succeed at once | 521 | 489 |
| The same if the read has to wait | 3,559 | 3,686 |
| Connect, accept and close | 2,910 | 3,092 |
| Bytes of a socket / of the future of a read | 56 / 288 | 72 / 336 |

**An operation tries first and looks at the drivers only if it has to wait.** The present core alone could do that too. On macOS, what `ritsu` does
around the system call of an awaited read is then 80 instructions and not 146, and 99 and not 103 for a polled one. The first form of the trial looked before each attempt, and then
the first row took 88 instructions more. All numbers of the present core are still taken without the feature, and those of the new one with
the shell until step 5.

## Public behaviour

One source text serves both, because **the signatures stay in stage 2**. New signatures are stage 3.

| Call | On the new core in stage 2 | Who is affected |
| --- | --- | --- |
| `spawn` | Returns `Ok` unless the runtime is closed or full | Nobody |
| `capacity` | [One limit for the runtime](#the-limit-of-a-runtime): workers times capacity, set or default | Nobody. HTTP `serve`, `HyperExecutor` and the demo rely on a full runtime to slow down |
| `spawn_on`, `spawn_preferred` | As `spawn`. A wrong index is still an error | `HyperExecutor::on_worker`, tests, `perf` |
| `work_stealing`, `io_driver` | Ignored | The demo has options for both |
| `outstanding_tasks`, `outstanding_on` | The live tasks, which each worker has listed | Demo metrics, tests |

One difference stays: a source counts as ready only once its driver has seen the event. So the order of two sources, or of a source and a
time limit, is that of the events. Code that promises more has to ask the system, as [signal.rs](../crates/ritsu/src/signal.rs) does.

http, ws, tls and compat need no change to compile or run. The demo needs an option `--core`.

## The limit of a runtime

[Built in the prototype](task-core-prototype.md#a-limit-for-the-runtime) and off by default there. In stage 2 `capacity` sets it, and no limit
has a name of its own, such as `unlimited()`.

## What stage 1 still lacks

| Missing | Least that is needed |
| --- | --- |
| Shutdown that lets tasks finish, and one that does not wait | Refuse new tasks and wait until the lists are empty. Close and leave the threads |
| Halves, `PollState`, `into_inner` and `SocketBuilder` over the new readiness | `PollState` keeps a ticket of the new table |
| Timers and sockets while all workers are blocked | **Open**, see [below](#decided-and-open). A test for each shows it with one worker |

**At most 64 workers.** `build` gives an error for more, and for a name with a NUL byte, as in `ritsu`. The default of `ritsu` is one
worker for each unit of `available_parallelism`, so with this core it has to stop at 64.

**Windows is done:** the prototype has the level of `ritsu` there, see [platforms](platforms.md#the-new-core-on-windows). Its sockets are those
of `ritsu` with async-io. Timers are later than in `ritsu` until the rules for sleeping workers change. A queue with IOCP can come later.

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

## The trials

Tasks, timers and sockets ran on the new core behind the names of `ritsu`, with a simple form of the limit. A variable chose the core.

| Tests | Present core, feature on | New core |
| --- | ---: | ---: |
| `ritsu`, macOS | 900 of 900 | 872 |
| http, ws, tls, compat, demo, stress, macOS, first form | 409 of 409 | 406 |
| `ritsu` with io_uring, http, ws, tls, compat, Linux | 1,216 of 1,216 | 1,186 |

What is left of the 63 failures of the first trial:

| Class | State |
| --- | --- |
| Expect a full runtime, 30 | Pass, since the runtime has a limit |
| Expect the old core, 28 and later 4 more | Those that check more than the place have a second form that names no worker and passes on both cores. The others say "Present core only" and why |
| Real gaps, 3 | Fixed: a poll after a shutdown had given a worker up, in two tests. The names of stuck tasks are there, but the trial does not pass them on |
| All workers blocked, 2 | Open |

**In the trial `ritsu` wraps the tasks, which can hide a fault of the new core.** So the tests of cleanup, stealing and shutdown also ran
straight on the prototype. That found three more gaps, all fixed: it reported the panic of a destructor and not that of the poll before it, a
shutdown with a very long limit panicked, and a handle could not be printed. What still fails there needs a graceful shutdown or a certain
worker.

Eight runs of all tests showed five that fail only sometimes. Four expect a certain worker. The fifth was a fault of the trial and is a
rule for step 3: **the runtime refuses new tasks before it cancels the old ones.** Otherwise a spawn that waits can get the place of a
cancelled task, and does not return its future.

In the other crates two tests count the capacity of one worker, and one expects the name of a stuck task.

| Other question | Answer |
| --- | --- |
| One text for `ritsu`, the shell and its Loom and Shuttle builds | Compiles. 58 of 60 chosen tests of the shell passed, two were stopped by a limit of 30 s that is too short for them |
| Proofs on the moved text | Readiness and task state pass. The rights of a task need a module around the file. The one for sleeping was not finished |
| Windows | Compiles, before sockets were added. The prototype itself runs there since |

## Steps

| Step | Taken back by | Stop if |
| --- | --- | --- |
| 1. Move the files, keep the shell. `ritsu` does not name them yet | A revert, paths only | A proof or count changes |
| 2. The missing shutdowns | A revert each | |
| 3. The feature, `Core`, tasks and timers behind the names. **`ShutdownTimeout` takes the names of stuck tasks from `Stuck::task_names`.** The trial dropped them, and two tests show that. The second test run and the list | Switching the feature off | A test without the feature changes, or the list has an entry without a reason |
| 4. Sockets in the new driver. They share one type, so all kinds move at once. An operation of either core then [tries first](#one-name-two-cores). **For the present core that is a change, so the owner decides about it here** | A revert. Then they wait with the reactor thread | More locks, calls or bytes than the shell |
| 5. The demo, stress and soak runs. Then measure through `ritsu` in place of the shell | Leaving the option out | More than 1.03 of the shell in CPU or p99 |

## Decided and open

| Question | Answer |
| --- | --- |
| Who chooses the core? | The program. The feature makes it available |
| Does `capacity` limit the runtime? | Yes, also by default. No limit only by name |
| Timers and sockets while all workers are blocked | **Open.** A [design](task-core-blocked.md) waits for the owner. See the [report](task-core-report.md#what-adoption-costs) |
| [`LocalExecutor`](local-executor-new-core.md) | Stays on the present driver in stage 2. **Stage 5 can delete that driver only once `LocalExecutor` no longer needs it** |
