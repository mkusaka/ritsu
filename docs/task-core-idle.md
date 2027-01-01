# What is known about the idle protocol

Part of the evidence for the [report](task-core-report.md#proof-tests-and-unsafe-code).
It is about which workers of the [prototype](task-core-prototype.md) sleep, who is woken, who looks after a long
turn and who waits for events.

**In short:** the rules and their order are proved on the production text, for any number of workers and
every order of their steps, from the look at the queue to the ring that ends a sleep. What each single step does with
a queue or the kernel, and that time passes, is assumed. No
bound in milliseconds is proved. With `adaptive-lookout` and the default watch interval,
no sleeping worker holds the watch; see the table.

## Proved on the production text

Verus reads [duty.rs](../crates/ritsu-core-proto/src/duty.rs) as it is compiled. The
[proof](../crates/ritsu-core-proto/proofs/watch.rs) has 206 checked items.

| Claim | In words |
| --- | --- |
| No wake is lost | While a worker sleeps and has a task in its queue, its token is set, or a thread still has to look at its bit or to set the token. This holds for every sleep, also for a worker that ends and without a watcher |
| Somebody looks after long turns, **only with the worker watcher** | While a worker is awake and another one sleeps by the rules, some sleeper has a limit, or somebody is on the way to give one. The replacement candidate has no watcher, so there this claim is empty and [the lookout and two looks](core-park-proof.md#who-helps-a-task-behind-a-blocked-turn) stand in for it. The other claims hold for both |
| Events are noticed | While there are sources or timers and nobody waits for them, a worker is not parked, or is told, or whoever added one still has to look |
| Spare work and sleepers do not miss each other | While a worker sleeps and work in a queue is spare, the worker is about to be woken, or whoever made it spare still has to look at the sleepers, or has done so since this one fell asleep. Then a sleeper was called, or one was searching already |
| Calls are not muted | A worker counts as searching only while it is awake, will be woken, or the call that chose it is not over |
| A set token reaches its worker | While a worker waits and its token is set, it was rung where it waits, or whoever set the token still has to ring there |
| The order of the steps | Each worker has a value that says where it is in the rules. A step from a wrong place does not verify. This includes `park`: take the role, write down the place, park, wait, take the token, end the role, leave the sleep and hand on what others need, and only then call wakers |

[duty-proof.py](../scripts/duty-proof.py) puts 45 wrong rules into duty.rs, among them the earlier versions. All
are refused.

## Assumed

| Assumption | Where it is | What supports it |
| --- | --- | --- |
| Each function of marks.rs is the one atomic operation that its name says | [marks.rs](../crates/ritsu-core-proto/src/marks.rs) | Review. The proof replaces this file |
| Sequential consistency | All operations there are SeqCst | The language |
| A wait ends after a ring at its place | [driver.rs](../crates/ritsu-core-proto/src/driver.rs): a condition variable, the event queue, on macOS a second one for the bell | Loom for the condition variable, tests with the kernel |
| Each function of `Asleep` does its one step: `has_work` looks under the lock of the queue, `patrol` and `deliver` add tasks only to the own queue |  [runtime.rs](../crates/ritsu-core-proto/src/runtime.rs) | Review, Loom, simulation |
| A queue is empty when a looker says so under its lock, and the number of its movable tasks is told after each change | `Locked` in [runtime.rs](../crates/ritsu-core-proto/src/runtime.rs) | Review, simulation. An `Empty` can only be made with the guard of the lock |
| Whoever gets a `Queued`, `Wake`, `Ring` or `Attend` uses it | The callers of duty.rs | The compiler warns if one is ignored, and CI refuses warnings. `drop` would pass |
| What waits in the event queue notices a new source, and an earlier timer | The kernel, `hasten` | Loom for the timer, tests with real sockets |
| Nothing of the program runs between the start of a sleep and the end of `leave` | The contract of `deliver` asks for a worker that has left. That no other function of `Asleep` calls such code | Review, and [hostile wakers](../crates/ritsu-core-proto/tests/hostile_shuttle.rs) in the simulation |
| A limit ends, a set token ends the sleep, and a worker that can run gets a processor | Condition variables, the kernel, the clock | Nothing of ours |

## Code of the program while others wait for a worker

A waker is code of the program. It can block for any time, and so can the destructor of a waker. So the question is what
a worker has at that moment that others wait for.

| It has | When it calls a waker of an event or a timer |
| --- | --- |
| The limit, or the watch over the others | No. It has left its sleep and handed both on. **Until 2026-12-29 it called wakers before that.** If one blocked, the others slept without a limit, and a task behind a stuck worker waited for ever |
| The place in the event queue | No, it is given back first |
| The search for spare work, during which nobody else is called | No, it is given up first. That was missing too |
| A task that others could run | No, [it is in a queue](task-core-prototype.md) by then |
| Tasks that were woken before by the same look | They are in the queue, and others can take them. A newly spare queue [calls a sleeper](task-core-swap-checks.md#counts-and-immediate-wake-pilot-after-attempt-1) after its lock is released, before the next waker runs; an unoffered singleton still needs a look. Wakers after a blocking waker still wait for it |
| A lock | No. Until 2026-12-29 `wait` and `wait_alone` in readiness.rs and `renew` in timers.rs copied a waker under a lock that a worker needs to deliver. A copy of an `Arc` only counts, but a waker from unsafe code can block or panic there |

The first three are one function, `Duty::deliver`. Its contract accepts only a worker that is awake. That the search has
ended is not in the contract, because a caller can set that bit at any time, and has a [direct
test](../crates/ritsu-core-proto/tests/call_loom.rs).

### What the order costs

Counted for each reply with `proto-lazy` and two workers, before (2f8db0f6) and after (8a3accfd), on 2026-12-29.

| Load | System calls | Calls of a sleeper | Sleeps |
| --- | ---: | ---: | ---: |
| Single requests, 4 cells, 2 machines, one run each | at most 0.3% apart | at most 0.005 in either | at most 0.9% apart |
| Bursts, 64 connections, 4 machines, 6 runs each | +0.1% | +0.5% | 0.0% |
| Bursts, 1,000 connections, 4 machines, 6 runs each | +0.6% | +1.3% | **+4.5%** |
| An edge that nobody waits for, on macOS | not counted | none in either | 3.87 and 3.85 |

**The +4.5% was looked at again.** Almost all of it came from one machine, with 16% more sleeps and 2.3% more system calls. The others
had -1.3%, -0.8% and +4.2%. [The repeat](https://github.com/mkusaka/ritsu/actions/runs/52361273779) had 12 runs of each version on each of
four machines, and its rule was written before it had a result: with more than 3% more sleeps at the median of the machines, or more than
3% more system calls on two of them, the cheaper form is tried, which hands on only the watch.

| Machine | Sleeps | System calls |
| --- | ---: | ---: |
| Xeon 6973P-C | +1.8% | +0.2% |
| EPYC 9V45 | +3.3% | +0.5% |
| EPYC 9V45 | +2.5% | +0.4% |
| EPYC 9V45 | +1.3% | +0.2% |

**So the order stays:** +2.1% at the median, and no machine above the limit for system calls. All four have a few more sleeps, so there
probably is a small cost. A possible cause, not shown, is that a called worker gives up its search earlier, so another one can be called.

## Only tests cover

| Property | Covered by |
| --- | --- |
| The look after a limit takes the task that waits (`patrol`, `steal`) | Simulation, tests with real threads |
| How long a task waits. While the duty changes hands it can be more than one limit | Measurements |
| A long turn with `watch(None)`. No worker or lookout patrols for tasks there | Nothing, by design. That mode is for tests |
| A long turn while the lookout watches in place of a worker, as in the replacement candidate | [Bounded rule search, runtime simulation and native tests](core-park-proof.md#one-task-behind-a-blocked-turn); no Verus proof of the runtime help path |
| Shutdown: that the workers end, and in which order | Loom, simulation |
| The choice between sleepers, how many are called, and what that costs | Counts, measurements |

## Faults on the way

| Fault | Found by |
| --- | --- |
| Nobody was left to look after the only watcher took a long turn | A test on CI |
| A sleeper that was woken to watch found work and handed nothing on | Writing down the rules |
| Two sleepers both took themselves for the last one with a limit | Simulation |
| A call could be muted for good, because a sleeping worker counted as searching | Writing `searching` into the proof. Then Loom and the simulation confirmed it |
| The watch stayed with a worker that a waker blocked. The proof counted a worker that calls wakers as one that has a limit, and that it comes back was an assumption that nobody had written down | Wakers that block, in the simulation |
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
