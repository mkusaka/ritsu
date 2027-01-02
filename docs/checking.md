# Checking concurrent operations

## What the author writes

Start with a [test](../crates/ritsu-check/tests/locks.rs) and a small
[sequential model](../crates/ritsu-check/src/spec.rs). `Spec::step` gives
the result and next state, or `None` if the call must wait. Specify the
queue rule, effects of cancellation and what an unpolled waiter can hold
where they differ from the defaults. `Generate` supplies initial states
and operations. [Subject](../crates/ritsu-check/src/subject.rs) starts the
real calls. Test the model too: a permissive answer can hide a fault.

List the public types and their tests in [concurrent-types.txt](concurrent-types.txt).
The [inventory check](../scripts/concurrent-types.py) scans selected files in
both `ritsu` and `ritsu-core-proto` (`core/`). Use `check TEST::NAME` or
`none YYYY-MM-DD reason`. Passing this check does not establish coverage
of every operation.

## The checker

The [search](../crates/ritsu-check/src/checker.rs) tries orders consistent
with the recorded intervals. An asynchronous call can have separate events
for entering a line, taking effect and leaving. The search caches the
explained events together with the model state. It needs one explanation,
not a unique order. Exceeding 2,000,000 search steps panics rather than
accepting an inconclusive run. [Why this checker](record/checking.md#the-checker).

### Futures that are only kept

A caller can keep a pending future without polling or cancelling it. Model
what remains available to others rather than assuming that a wake releases
a reservation. See the [kept-future tests](../crates/ritsu-check/tests/kept.rs)
and [examples](record/checking.md#futures-that-are-only-kept).

## How production code takes part

The [model packages](../crates/ritsu-check/models) compile runtime sources
with a model selected at build time. The [derived checks](../crates/ritsu-check/src/derive.rs)
include sequential programs, native threads, bounded Loom exploration and
sampled Shuttle schedules. They do not exhaust all workloads or verify
unsubstituted OS calls. See the [build rationale](record/checking.md#how-production-code-takes-part).

Run `cargo +stable test --locked -p ritsu-check --test locks` for one
target. To replay a generated failure use its exact test filter and
`RITSU_CHECK_SEED`; preserve `RITSU_CHECK_STALLS=1` for stalled orders.
`RITSU_CHECK_SCALE` increases the sample count, not the search limit.

## A whole scheduler from one seed

The [simulation](../crates/ritsu-check/src/sim.rs) uses Shuttle workers,
in-memory sockets and a clock moved by the test. A seed controls scheduling,
events and faults. Optional [stalls](../crates/ritsu-check/src/stall.rs)
hold back one thread while others advance. This is not a latency test.

`Clock` counts turns even without a deadline to advance to. In [the 29 December run](https://github.com/mkusaka/ritsu/actions/runs/52441039174),
`RITSU_CHECK_STALLS=1 RITSU_CHECK_SEED=20816008180 cargo test -p ritsu-core-proto --test hostile_shuttle -- --exact the_driver_hides_no_task`
failed at 4,000 turns. Counting turns until `Clock::stop` with the job's features
`lazy-role,ritsu-core-shuttle/lazy-role` gave 442, 1,189, 5,045 and 462. The check now stops at
8,000. Reaching that bound calls for a longer replay, not a conclusion about deadlock.

### Code of the user that stops

A waker or its destructor can block. [Native thread tests](../crates/ritsu-check/tests/hostile_threads.rs)
stop callbacks and check which unrelated work still runs. For `RwLock`,
[cancelling a queued writer](../crates/ritsu/src/sync/locks.rs) now wakes
newly admitted readers **before** retiring the old observer. The opposite
order in the [record](record/checking.md#code-of-the-user-that-stops) was a
bug. See the [handoff regression](../crates/ritsu-check/tests/cancel_wake.rs)
and [shutdown exceptions](runtime.md#shutdown-with-a-deadline).

A [rendezvous receive](../crates/ritsu/src/channel/rendezvous.rs) clones the
polling waker even when an offer is ready. A raw waker can run a destructor
on **each** clone, not just the last reference. The tests stop that destructor:
a budget yield must already have released the channel lock, and an accepted
send must already have received its wake. Worker eviction also calls wakers
in sequence: a stopped timer cannot delay the preceding reader notification,
but a stopped reader can delay timers. Neither test assumes parallel callbacks.

## Does it find faults?

[Failures and counterexamples](record/checking.md#does-it-find-faults)
show what particular models and schedules caught. A passing history says
nothing about schedules that did not run.

### Verifier controls

`bash scripts/check.sh io-controls` runs independent scripts in the proof
worker pool. Set `RITSU_PROOF_JOBS=1` for serial diagnosis, or pass one
script to `python3 scripts/run-proofs.py scripts/http1-control.sh --fresh`.
Each script owns its scratch tree. It edits production text, runs Verus and
checks the expected diagnostic again even on a cache hit. A successful
verification of a mutant, a missing diagnostic or a solver resource limit
fails the suite. The runner prints the failing script's log and waits for
its siblings. The positive roots still run without the mutation filters.

### Mutations on a push

The [stable suite](../scripts/check.sh) checks the inventory and mutation
accounting. The [deep workflow](../.github/workflows/deep-checks.yml)
runs partitioned mutations and swaps neighbouring calls. The swap tool skips
`tests.rs` and `*_tests.rs`: changing the test schedule does not test the
production callback order. Unexplained survivors fail the
[gap check](../scripts/mutation-gaps.py); accepted ones
need a reason in [mutation-gaps.txt](mutation-gaps.txt). See the
[original costs](record/checking.md#mutations-on-a-push).

### Candidate 3 ordinary mutations

See the [Linux triage and native controls](trials/candidate-3-mutations.md)
for run 53337590487 and the remaining gaps.

The existing areas mutate `ritsu`'s channel, sync, primitives and time, and
`ritsu-http-proto` (`area=http`). HTTP and WebSocket tests are clients in the
latter area; `ritsu-ws`, `ritsu-tls`, and `ritsu-http` themselves were not
mutation sources. Before `area=core`, the candidate had the separate swap check
only. The [manual GenMC diagnostic](checkers.md#genmc-on-stable-rust-ir) had
zero runs; its pinned source still registers but does not ship
`scripts/run-parallel.sh`. That is separate from GenMC's compiled-memory cuts.

Cargo-mutants 27.1.0 listed these source candidates at `853ea328` before
compilation. Use `cargo mutants --list --json --no-shuffle -p "$package" -f
"crates/$package/src/**/*.rs" -e 'kani_*.rs' -e '**/../**'`, adding
`--features replacement-candidate` for the core. This omits 205 imported
`ritsu` mutations from the core inventory. A listed edit may be unviable or
inactive in the Linux feature set; the count is not a detection result.

| Area | Mutants | Estimated Linux runner time for one pass |
| --- | ---: | ---: |
| Candidate wake/ownership files | 1,267 | 11–28 runner-hours; 24 shards of 52–53, roughly 30–80 min each including setup |
| Candidate `src` | 3,141 | 26–70 runner-hours; seven parts with eight shards of 56–57 each |
| `ritsu-ws` (proposal only) | 1,103 | 9–25 runner-hours |
| `ritsu-tls` (proposal only) | 706 | 6–16 runner-hours |
| `ritsu-http` (proposal only) | 2,534 | 21–56 runner-hours |

These are budgets, not timings for those packages: 30–80 seconds per edit
rounded from the old Linux HTTP slices (92 edits in 42–120 minutes in
[run 53241108333](https://github.com/mkusaka/ritsu/actions/runs/53241108333)).
Queueing, package-specific build times and hangs can change wall time. Each
mutant test has a 400-second limit; the verdict counts a timeout as caught
only if the test log shows an unfinished test. Core shards interleave edits
round-robin so that a file with expensive mutants does not own one whole shard.

```sh
gh workflow run deep-checks.yml --ref "$branch" -f area=core         # all eleven wake/ownership files
gh workflow run deep-checks.yml --ref "$branch" -f area=core -f part=0 # one part of the whole core
```

Core shards run the candidate feature in the unmodified suite and in the
mutated build. Download the `mutations-core*` artifacts from the exact run and
use `mutation-gaps.py` on the shards. As in the protocol lane, the checker
fails on new survivor keys (file, mutation and source) or incomplete shards.
Known unresolved edits are marked `open` in the ledger, not accepted as
harmless. Leave edits rejected by new native controls out of the baseline
so a regression in those tests fails the gate. This baseline covers the
observed wake/ownership pass, not untested parts of the whole-core sweep.
Use the same runner arguments without starting a sweep to list a shard:

```sh
MUTATION_FEATURES=replacement-candidate MUTATION_SHARDING=round-robin \
  bash scripts/mutate.sh crates/ritsu-core-proto/src ritsu-core-proto 0/8 --list
```

**History/model coverage.** Task polling and results, room credits, readiness,
ordered groups, terminal decisions and close have generated histories. Queue
transfer, timers, worker duty, lookout/alarm parking and deferred self-waits
have bounded models or proof cuts. The local task history checks cancelled
handles against reused slots. The merged candidate also has bounded native
histories for descriptor migration and worker startup through thread reaping;
these exercise selected schedules, not all interleavings. The core has no
`cargo-fuzz` target of its own.

### Nightly mutation triage, 2027-01-01

[Run 53081618274](https://github.com/mkusaka/ritsu/actions/runs/53081618274)
failed six gates at `d8a9cb7e`. The failure logs and all ten artifacts agree:
28 new survivors out of 44, with no incomplete shards or timeouts classified
as survivors. The four earlier scheduled runs also failed, but none reported
these same source-and-mutation keys. The December 31 `Room::poll` swap
with the same description moved a different statement.

| Job | Test gap | Equivalent | Accepted difference | Build or tool scope |
| --- | ---: | ---: | ---: | ---: |
| Time | 1 | 1 | 0 | 0 |
| Channel | 4 | 5 | 5 | 0 |
| Sync | 0 | 2 | 0 | 0 |
| HTTP slice 2 | 0 | 0 | 0 | 1 |
| Swaps, new core | 0 | 3 | 2 | 2 |
| Swaps, present core | 1 | 0 | 0 | 1 |

The channel regressions check cancellation after a selected receiver loses
its value and the absence of a cloned observer on an immediate receive.
The time regression checks the oversized-request error text. The readiness
swap survived with `retained-readiness` disabled; the nightly swap suite now
enables it for that file and checks that the woken future sees the report.
The packer's overflow-clamp mutation already fails the
[HTTP/1 Verus control](../scripts/http1-control.sh). A large-allocation Cargo
test was not added for that proof-covered boundary. No Ritsu defect was found.

On stable Rust on macOS, apply each exact mutation separately and filter
`cargo test --locked -p ritsu` to the corresponding test (`--lib` for
channel and readiness, `--test time` for the error text, and
`--features retained-readiness` for readiness). All six mutations failed
with exit 101; after restoring the original sources each test exited 0.
The first fast-path test asserted inside the mutex and aborted during
unwind, so it now samples the reference count there and asserts after
unlocking. The targeted `head_size` proof passed unmodified (exit 0), then
rejected the exact clamp change at the size postcondition (exit 1).

Two listed cases stopped surviving: the test-clock swap no longer compiles
in the nightly feature build, and only the second `|` in `copy_plain`
survives replacement by `^`. The inventory now marks that specific operator
instead of sharing a key with the caught one. The Linux dispatch swap moved
from a direct reader notification to the read arm containing `report_read`;
the generator now names it from the write arm. Four old HTTP entries refer
to deleted or replaced code in `Incoming` and `Head::read_head`. No miss
was caused by a line number changing without a source change.

The swap generator stopped at an external test module declaration in both
`runtime.rs` files, so this run did not measure swap coverage of the later
code in those files. See the [scanner repair](#runtime-swap-scan).

To rerun only the six mutation workloads on a pushed branch (the unused
matrix entries skip the work):

```sh
for area in time channel sync swaps; do
  gh workflow run deep-checks.yml --ref "$branch" -f area="$area" -f part=1
done
gh workflow run deep-checks.yml --ref "$branch" -f area=http -f part=1 -f http_slice=2
```

### Runtime swap scan

A `#[cfg(test)] mod name;` declaration used to cut off the rest of its parent
file, just like an inline test module. The scanner now skips the body of an
inline test module and resumes scanning at its end. An external declaration
has no body to skip. The regression also includes a brace inside a raw string
and a `#[cfg(not(test))]` module that must still be scanned.

Compare `python3 scripts/swap-calls.py list` at `e5083251` and after this
repair, using the present and new source lists from `deep-checks.yml`.
The inventories rose from 196 to 215 (present) and 92 to 125 (new), with
nothing removed. All 52 restored candidates were absent from the January 1
night. To distinguish absent from never tried, compare the paths, directions,
and swapped statements in the [December 29 recount](https://github.com/mkusaka/ritsu/actions/runs/52549651883)
and the archived scheduled swap results through January 1: all 19 present
candidates and 2 new candidates have an exact older trial; 31 new candidates
do not. An unsuccessful compile still counts as an attempt. The same repair
also exposes two swaps in the optional Linux `uring.rs`, which is outside
both nightly source lists.

On stable macOS, the focused new-core run tried all 33 restored swaps in
9m26s: 15 did not compile and 18 survived. One survivor was already listed.
Three [unit tests](../crates/ritsu-core-proto/src/runtime/retry_tests.rs)
cover combined scope/runtime admission, event-role handoff without a
lookout, and a refused future's destruction outside the worker lock.
Each original passed (exit 0); each exact swap failed its test (exit 101).
The first event-role test let the reversed order pass on Linux: epoll can
report a writable socket as soon as it is registered, and the other worker
was not required to be parked. The regression now registers only pipe read
ends and waits for both workers to park with the event role assigned before
triggering the first callback. On Linux and macOS, five original runs and a
restored run passed, and three exact mutated runs failed on each platform.
Eight exact swaps are rejected by the
[adapter source checks](../scripts/gapclose-control.py) (exit 1, original 0),
including four newly checked orders. Two are equivalent and four affect
placement, counters, or lock duration without changing the contract.
The focused present-core run took 84 seconds: 4 caught, 6 did not compile,
and 9 missed. Eight misses still match their earlier dispositions. The
ninth, publishing vacancy while holding both queue locks, hung two fixed
worker-park tests in both the recount and the
[December 31 nightly](https://github.com/mkusaka/ritsu/actions/runs/52893090689).
Those tests are outside the focused run; the old exception is removed.
No unmutated product defect was found.

Run the following focused selections for a local replay. One baseline run
of the full Linux tests took 166 seconds for the new core and 136 for the
present core, before rebuilds. The full suites across seven partitions run
in CI.

```sh
python3 scripts/swap-calls.py run crates/ritsu-core-proto/src/runtime.rs -- \
  --locked -p ritsu-core-proto --lib --test blocking_wakers \
  --test closing_check --test closing_links --test net --test offer_shuttle \
  --test room_check --test scope_time --test scopes --test shutdown --test shutdown_compat
python3 scripts/swap-calls.py run crates/ritsu/src/runtime.rs -- \
  --locked -p ritsu --lib --test observer_order --test runtime --test shutdown \
  --test spawn --test stealing --test worker_cleanup --test future_set
```

### Full Linux swap campaign

[Part 1](https://github.com/mkusaka/ritsu/actions/runs/53132515025) reported
one new survivor in each core. The parked-worker test above rejects the
prototype swap on Linux as well as macOS. On the present core, a new test
observes the stream word from the reader's inline wake: the read report must
clear the drained bit before waking it. Linux passed the original and
restored cases (exit 0) and rejected the reversed order (exit 101).

Parts [0](https://github.com/mkusaka/ritsu/actions/runs/53138262881),
[2](https://github.com/mkusaka/ritsu/actions/runs/53138267650),
[3](https://github.com/mkusaka/ritsu/actions/runs/53138271167),
[4](https://github.com/mkusaka/ritsu/actions/runs/53138274834),
[5](https://github.com/mkusaka/ritsu/actions/runs/53138278395) and
[6](https://github.com/mkusaka/ritsu/actions/runs/53138281973) use the same
scanner and production inputs. The merge of `317bd740` brings in the TLS
stream fuzz-harness correction but does not change any candidate or shard.
The artifacts report all 340 candidates: 79 failed tests, 15 hangs, 109
unviable and 137 survivors. Of 34 previously unlisted swaps, eight are now
rejected by tests and 26 have reasons in the
[survivor inventory](mutation-gaps.txt). No wall-time cutoff was counted as
a survivor. The budget reset before dropping a task lost its exception:
`a_task_that_is_cut_off_without_units_has_them_in_its_destructor` caught it.

The other six exact swaps rejected locally cover the three fresh `Room::take`
dispositions (success after a missed fast path, a closed room, and exhausted
tickets), two descriptor deregistration orders, and scope admission
cancellation. Each original and restored test passed on Linux (exit 0),
each mutant failed its assertion (exit 101); the unmodified tests also ran
on macOS. One restored Docker trial reused the mutated binary. Cleaning
only the isolated test package before every replay forced distinct builds.

Repeated swap lines can attach the following source line to their inventory
key. The lookout's harmless copy and atomic-hint scan are now distinct from
its rescued-batch detachment and callback. The same distinction keeps the
known harmless room-wait and final-unlock swaps from covering other swaps
that hung in the campaign.

### Replacement candidate survivor replay

The seven Deep checks runs at `a7e91fa6` (parts
[0](https://github.com/mkusaka/ritsu/actions/runs/53146450170),
[1](https://github.com/mkusaka/ritsu/actions/runs/53146458058),
[2](https://github.com/mkusaka/ritsu/actions/runs/53146467983),
[3](https://github.com/mkusaka/ritsu/actions/runs/53146481582),
[4](https://github.com/mkusaka/ritsu/actions/runs/53146486143),
[5](https://github.com/mkusaka/ritsu/actions/runs/53146494232) and
[6](https://github.com/mkusaka/ritsu/actions/runs/53146498760)) reported 64
unlisted survivors, 38 of them new-core swaps. Rejudge their artifacts against
the source at that revision and the imported inventory from the repaired
scanner, not against line numbers in the merged tree. The import already
accounts for 28. Of the 36 still unlisted, 30 have rejecting checks and six
have [equivalence arguments](mutation-gaps.txt). No scheduler defect was
confirmed.

| Rejecting check | Count | Evidence |
| --- | ---: | --- |
| Imported observations | 7 | The three room unlocks, scope admission cancellation, new-core deregistration, and present-core deregistration and readiness reporting each fail the exact swapped order. |
| New behavioral observations | 15 | In Loom, owned sleep clears its mark before delivery. HTTP/2 keeps the unretired priority IDs and checks length before narrowing; HTTP/3 checks the frame prefix, settings, final request state, declared length and empty field values; the channel observer, reader batch reservation and retry error source retain their contracts. |
| Source guards | 4 | `duty-proof.py` detects the sweep detaching outside the stop gate and each of the three Shuttle deadline/lock order changes. These check the adapter order, not native timed waits. |
| Executable Verus controls | 4 | `h3-control.sh` rejects all four changes to `varint::encode`'s addressable-length boundary without constructing a huge vector. |

The targeted original tests returned 0 and the viable behavioral mutants
returned 101 at their assertions on macOS; the source guards and executable
Verus controls rejected their exact mutants with exit 1. The shared Shuttle
blocked-waker test did **not** distinguish the candidate's earlier delivery
before offering spare work. The existing source cut in `gapclose-control.py`
was updated to the new call signature; it rejects that additional restored
swap. The repaired scan [part 2](https://github.com/mkusaka/ritsu/actions/runs/53169385116)
also exposed a swap of the optional call counter and internal wake. The
counter is a no-op in that build; with counters enabled the changed order
only affects intermediate samples. The delivery source guard rejects that
exact swap (exit 1). These controls are not exhaustive scheduler or native
queue proofs.

### Callback order results

The [Linux recount](https://github.com/mkusaka/ritsu/actions/runs/52549651883)
noticed 82 of 181 swaps (45%), 13 by a hang. Of the 99 survivors, 98 were
[known](mutation-gaps.txt) and one was new. Only timeouts with an unfinished
test count as hangs.

| Configuration | Viable | Detected | Of which hung | Survived |
| --- | ---: | ---: | ---: | ---: |
| Default, all seven parts | 168 | 74 | 10 | 94 |
| Inline readiness and test clock, two files | 13 | 8 | 3 | 5 |

These are runs, not distinct defects. The jobs overlap, and repeated source
lines can share an inventory key. The failure logs confirm that the
[rendezvous test](../crates/ritsu/src/channel/rendezvous.rs) caught all four
`send_guarded` swaps. The [clock test](../crates/ritsu/tests/test_clock.rs)
caught the `resume` swap in both the default-labelled and feature jobs.
A build without `test-clock` omits that code.

The new survivor moved `Runtime::drop`'s worker joins before `answer_waiters`.
A worker can be waiting for an admission callback, and draining the threads
also makes the subsequent nonempty check false. After the recount, the
[shutdown test](../crates/ritsu/tests/observer_order.rs) was extended to keep
the only worker in a poll until the callback releases it. The reversed order
failed locally at the guard timeout; the original passed. This does not
change the recount totals.

### The fault that is none

A test can require an internal wake that the channel contract does not
promise. See the [retry example](record/checking.md#the-fault-that-is-none)
and [current rules](fair-queue.md).
