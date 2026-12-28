# What is known about the idle protocol

Part of the evidence for the [report](task-core-report.md#proof-tests-and-unsafe-code).
It is about which workers of the [prototype](task-core-prototype.md) sleep, who is woken, who looks after a long
turn and who waits for events.

**In short:** the rules and their order are proved on the production text, for any number of workers and
every order of their steps, from the look at the queue to the ring that ends a sleep. What each single step does with
a queue or the kernel, and that time passes, is assumed. No
bound in milliseconds is proved.

## Proved on the production text

Verus reads [duty.rs](../crates/ritsu-core-proto/src/duty.rs) as it is compiled. The
[proof](../crates/ritsu-core-proto/proofs/watch.rs) has 176 checked items.

| Claim | In words |
| --- | --- |
| No wake is lost | While a worker sleeps and has a task in its queue, its token is set, or a thread still has to look at its bit or to set the token. This holds for every sleep, also for a worker that ends and without a watcher |
| Somebody looks after long turns | While a worker is awake and another one sleeps by the rules, some sleeper has a limit, or somebody is on the way to give one |
| Events are noticed | While there are sources or timers and nobody waits for them, a worker is not parked, or is told, or whoever added one still has to look |
| Spare work and sleepers do not miss each other | While a worker sleeps and work in a queue is spare, the worker is about to be woken, or whoever made it spare still has to look at the sleepers, or has done so since this one fell asleep. Then a sleeper was called, or one was searching already |
| Calls are not muted | A worker counts as searching only while it is awake, will be woken, or the call that chose it is not over |
| A set token reaches its worker | While a worker waits and its token is set, it was rung where it waits, or whoever set the token still has to ring there |
| The order of the steps | Each worker has a value that says where it is in the rules. A step from a wrong place does not verify. This includes `park`: take the role, write down the place, park, wait, take the token, end the role, deliver the events, and look into the queue again |

[duty-proof.py](../scripts/duty-proof.py) puts 44 wrong rules into duty.rs, among them the earlier versions. All
are refused.

## Assumed

| Assumption | Where it is | What supports it |
| --- | --- | --- |
| Each function of marks.rs is the one atomic operation that its name says | [marks.rs](../crates/ritsu-core-proto/src/marks.rs) | Review. The proof replaces this file |
| Sequential consistency | All operations there are SeqCst | The language |
| A wait ends after a ring at its place | [driver.rs](../crates/ritsu-core-proto/src/driver.rs): a condition variable, the event queue, on macOS a second one for the bell | Loom for the condition variable, tests with the kernel |
| Each function of `Asleep` does its one step: `has_work` looks under the lock of the queue, `patrol` and `deliver` add tasks only to the own queue |  [runtime.rs](../crates/ritsu-core-proto/src/runtime.rs) | Review, Loom, simulation |
| A queue is empty when a looker says so under its lock, and the number of its movable tasks is told after each change | `Locked` in [runtime.rs](../crates/ritsu-core-proto/src/runtime.rs) | Review, simulation. An `Empty` can only be made with the guard of the lock |
| No task polls a source while the workers end | A worker that has ended never counts as asleep again, so a new source would wait for it | All tasks are aborted by then |
| Whoever gets a `Queued`, `Wake`, `Ring` or `Attend` uses it | The callers of duty.rs | The compiler warns if one is ignored, and CI refuses warnings. `drop` would pass |
| What waits in the event queue notices a new source, and an earlier timer | The kernel, `hasten` | Loom for the timer, tests with real sockets |
| A limit ends, a set token ends the sleep, and a worker that can run gets a processor | Condition variables, the kernel, the clock | Nothing of ours |

## Only tests cover

| Property | Covered by |
| --- | --- |
| The look after a limit takes the task that waits (`patrol`, `steal`) | Simulation, tests with real threads |
| How long a task waits. While the duty changes hands it can be more than one limit | Measurements |
| A long turn in a runtime without a watcher. Only the call of another worker helps there | Nothing, by design. That mode is for tests |
| Shutdown: that the workers end, and in which order | Loom, simulation |
| The choice between sleepers, how many are called, and what that costs | Counts, measurements |

## Faults on the way

| Fault | Found by |
| --- | --- |
| Nobody was left to look after the only watcher took a long turn | A test on CI |
| A sleeper that was woken to watch found work and handed nothing on | Writing down the rules |
| Two sleepers both took themselves for the last one with a limit | Simulation |
| A call could be muted for good, because a sleeping worker counted as searching | Writing `searching` into the proof. Then Loom and the simulation confirmed it |
| The first proof was a transcript and differed from the code in two places. The code was right | Reading the production text with the proof |

The fourth one is why the simulation can now [hold up one thread for long](checking.md#a-whole-scheduler-from-one-seed).

**One search with it**, on 2026-12-28 at 7595ff96: all 24 simulated programs with stalls, 20 times the seeds of
CI. That is 55,800 seeds and 907,000 orders for each of the two variants, eager and `lazy-role`. **It found
nothing.** The same orders do find the old fault of the call at seed 35, so they can see this kind.

## Which source was measured

The measurements that run on 2026-12-28 use 87bdc45b, from a branch of their own. That is after the fix of the
muted call, but before the role in the event queue and the steps of `park` moved to duty.rs. So their times are not
those of the present text.

**The counts did not change when `park` moved.** The [example](../crates/ritsu-core-proto/examples/watching.rs) ran twice
before and twice after it, in turn, on a loaded Mac. Sleeps that ended by their limit and all sleeps, for each second,
first / second run:

| Workers | Load | Limits before | Limits after | Sleeps before | Sleeps after |
| ---: | --- | ---: | ---: | ---: | ---: |
| 2, 8, 64 | None | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |
| 2 | One long turn | 742 / 690 | 737 / 681 | 742 / 690 | 737 / 681 |
| 8 | One long turn | 605 / 699 | 700 / 566 | 605 / 699 | 700 / 566 |
| 64 | One long turn | 684 / 708 | 702 / 687 | 684 / 708 | 702 / 687 |
| 2 | 1,000 short tasks a second | 1,160 / 1,301 | 1,324 / 1,309 | 2,186 / 2,445 | 2,495 / 2,465 |
| 8 | 1,000 short tasks a second | 957 / 923 | 755 / 931 | 2,013 / 1,941 | 1,575 / 1,969 |
| 64 | 1,000 short tasks a second | 766 / 803 | 706 / 785 | 1,749 / 1,839 | 1,588 / 1,756 |

The differences are as large between two runs of one version. The example has no sockets and no timers, so it says
nothing about those, and nothing about time.

## What could still be wrong

A fault in one of the assumed steps. The largest left is not about sleeping: that the look at the others takes a task that
waits. That a source keeps an edge until somebody uses it has a
[proof of its own](task-core-prototype.md#several-operations-on-one-source).
