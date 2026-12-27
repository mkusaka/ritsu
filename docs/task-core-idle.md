# What is known about the idle protocol

The answer to condition 2 of the [report](task-core-report.md#conditions-before-the-core-is-replaced).
It is about which workers of the [prototype](task-core-prototype.md) sleep, who is woken, who looks after a long
turn and who waits for events.

**In short:** the rules and their order are proved on the production text, for any number of workers and
every order of their steps. What a worker does between the steps, and that time passes, is assumed. No
bound in milliseconds is proved.

## Proved on the production text

Verus reads [duty.rs](../crates/ritsu-core-proto/src/duty.rs) as it is compiled. The
[proof](../crates/ritsu-core-proto/proofs/watch.rs) has 133 checked items.

| Claim | In words |
| --- | --- |
| No wake is lost | While a worker sleeps and has a task in its queue, its token is set, or a thread still has to look at its bit or to set the token. This holds for every sleep, also for a worker that ends and without a watcher |
| Somebody looks after long turns | While a worker is awake and another one sleeps by the rules, some sleeper has a limit, or somebody is on the way to give one |
| Events are noticed | While there are sources or timers and nobody waits for them, a worker is not parked, or is told, or whoever added one still has to look |
| Calls are not muted | A worker counts as searching only while it is awake, will be woken, or the call that chose it is not over |
| The order of the steps | Each worker has a value that says where it is in the rules. A step from a wrong place does not verify |

[duty-proof.py](../scripts/duty-proof.py) puts 28 wrong rules into duty.rs, among them the earlier versions. All
are refused.

## Assumed

| Assumption | Where it is | What supports it |
| --- | --- | --- |
| Each function of marks.rs is the one atomic operation that its name says | [marks.rs](../crates/ritsu-core-proto/src/marks.rs) | Review. The proof replaces this file |
| Sequential consistency | All operations there are SeqCst | The language |
| `park` takes the role, waits, takes its token and then ends the role | [driver.rs](../crates/ritsu-core-proto/src/driver.rs) | Review, Loom, simulation |
| A look into a queue holds its lock, and follows the last task that the worker added itself | `Asleep` in [runtime.rs](../crates/ritsu-core-proto/src/runtime.rs) | Review, Loom, simulation |
| Whoever gets a `Queued`, `Wake` or `Attend` uses it | The callers of duty.rs | The compiler warns if one is ignored, and CI refuses warnings. `drop` would pass |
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

## What could still be wrong

A fault in the assumed parts, above all in `park` and in the calls from runtime.rs. The next step would be to put
the four steps of `park` into functions like those of duty.rs.
