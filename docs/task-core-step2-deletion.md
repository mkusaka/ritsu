# Core switch: proposed step 2 deletion ledger

Inventory frozen at `42a83aa0`. This is a proposal, not a deletion or release
authorization. Counts are physical source lines including comments and blank
lines. Whole-file candidates are disjoint; mixed-file totals are review
envelopes and can overlap each other. They are not added to the deletion
subtotal. Require a live test or checker for each applicable named successor
before removing the old input. A missing successor is a coverage gap, not a pass.

### Successor checks on the shared core

- `core-service-links.py` connects a positive locked refund on the unit-seat
  line to a decreasing ticket rank and weak-fair service. A live ticket is
  reserved after at most one such refund per predecessor plus its own.
  This assumes the room stays open and holders give seats back; it proves
  reservation, not callback return or the caller's next poll.
- The same check links a matching live report or due timer to the actual
  `Driver::deliver` collect-then-call cut. Its store selection, sample, and
  publication bodies match `aade39b8` and `e4db31f5` byte for byte. The
  readiness and timer roots supply the receipt contracts; the native
  collection cut pins generation lookup and batch routing. Fair visits and
  return of earlier callbacks are premises. Kernel report delivery and the
  alarm/attendance/lookout path are not linked; re-link those and check
  rescue dispatch when the candidate's wake policy settles.
- `migrated_task_delivers_hostile_callbacks_on_its_new_worker` runs a future
  on two native workers, with its first worker held in a pinned poll. Its
  destructor and join waker re-enter the runtime, spawn, block, and panic on
  the second worker. It checks join before and after cleanup and worker
  survival. This is a wake-driven migration, not a proof of every steal or
  the retired fixed driver's lookup and affinity contract.
- `half_queue_steal_keeps_abort_drop_and_panic_on_one_right` drives the native
  half-queue transfer with both workers gated. It aborts one stolen task before
  the cut, drops a remaining handle after it, and checks that a stolen poll's
  panic wins over a later destructor panic. It also checks a re-entrant spawn,
  a panicking join callback, the executing worker, and all four drops.
- `shutdown_joins_worker_after_cleanup_and_join_publication` checks one
  real sealed roll: it keeps the task listed and the join pending during
  destruction, observes cancellation while the join waker is held, and
  checks that external shutdown only returns after that worker leaves.
  The [linked composition](task-core-shutdown.md#combined-retirement-join-and-shutdown)
  adds an unbounded conditional argument across the rights, receipt, and
  worker-report cuts. It does not establish fairness of native alarm or
  lookout delivery, or of a caller that does not poll the join.
- GenMC `task_join` projects one locked movable queue entry through the
  production task `Begin`, `Finish`, and `Join` atomics, from a submitter's
  payload to a join observer. Its independent controls weaken Linux mutex
  unlock or result publication. It bounds the chain to a first successful
  claim and an observing join; it does not model a parked worker, a retrying
  join, cancellation, kernel delivery, or the fixed shutdown/stock chain.

### Fixed runtime — 2,338 whole-file lines

Successor: public `runtime/public.rs` and moving `runtime`, `room`, `task`, and `closing`; run `runtime_loom`, `offer_shuttle`, `spawn`, and `worker_cleanup`. **No successor** for fixed worker affinity or advisory per-worker vacancy; that contract was retired. Verify live references before deleting any extracted step.

- `crates/ritsu/src/runtime.rs` — 1,143
- `crates/ritsu/src/runtime/context.rs` — 43
- `crates/ritsu/src/runtime/reply.rs` — 461
- `crates/ritsu/src/runtime/return_handshake.rs` — 62
- `crates/ritsu/src/runtime/return_steps.rs` — 16
- `crates/ritsu/src/runtime/returns.rs` — 23
- `crates/ritsu/src/runtime/shutdown.rs` — 377
- `crates/ritsu/src/runtime/vacancy.rs` — 136
- `crates/ritsu/src/runtime/vacancy_map.rs` — 56
- `crates/ritsu/src/runtime/vacancy_ticket.rs` — 21

### Fixed native I/O and timer — 6,289 whole-file lines

Successor: `io/driver.rs`, `io/clock.rs`, `core/source`, `core/driver`, `core/timers`, `readiness_check`, `timers_loom`, `alarm_loom`, `local_park`, descriptor census and the public readiness/transfer tests. **No successor** for shutdown of the fixed process threads or the pinned per-worker driver; retain shared test-clock, deadline and Windows fallback code.

- `crates/ritsu/src/io/clock_owner.rs` — 13
- `crates/ritsu/src/io/deadline_tests.rs` — 437
- `crates/ritsu/src/io/deadlines.rs` — 100
- `crates/ritsu/src/io/delayed.rs` — 53
- `crates/ritsu/src/io/descriptor_tests.rs` — 41
- `crates/ritsu/src/io/edge.rs` — 224
- `crates/ritsu/src/io/edge_steps.rs` — 41
- `crates/ritsu/src/io/interrupt.rs` — 34
- `crates/ritsu/src/io/kqueue.rs` — 795
- `crates/ritsu/src/io/linux.rs` — 626
- `crates/ritsu/src/io/occupancy_access.rs` — 16
- `crates/ritsu/src/io/parked.rs` — 531
- `crates/ritsu/src/io/parker.rs` — 104
- `crates/ritsu/src/io/plain.rs` — 56
- `crates/ritsu/src/io/readiness.rs` — 1,276
- `crates/ritsu/src/io/readiness_steps.rs` — 106
- `crates/ritsu/src/io/removal_tests.rs` — 152
- `crates/ritsu/src/io/thread_only.rs` — 56
- `crates/ritsu/src/io/time.rs` — 378
- `crates/ritsu/src/io/token_access.rs` — 19
- `crates/ritsu/src/io/worker.rs` — 514
- `crates/ritsu/src/io/worker_tests.rs` — 717

### Fixed test modules and retained proof-source snapshots — 1,739 whole-file lines

Successors and changed assertions are named in the [step 1 ledger](task-core-step1.md#tests-and-changed-assertions). **No successor** for the old fixed receipt, borrowed-event and executor-root projections as combined public executable proofs; preserve their kept dependencies separately.

- `crates/ritsu/proofs/support/fixed/README.md` — 10
- `crates/ritsu/proofs/support/fixed/borrowed_event.rs` — 32
- `crates/ritsu/proofs/support/fixed/executor.rs` — 999
- `crates/ritsu/proofs/support/fixed/join_set.rs` — 96
- `crates/ritsu/tests/fixed/clock_shutdown.rs` — 84
- `crates/ritsu/tests/fixed/driver_timer_thread.rs` — 93
- `crates/ritsu/tests/fixed/io_driver.rs` — 18
- `crates/ritsu/tests/fixed/io_driver_shutdown.rs` — 76
- `crates/ritsu/tests/fixed/runtimes.rs` — 17
- `crates/ritsu/tests/fixed/spawn.rs` — 167
- `crates/ritsu/tests/fixed/worker_cleanup.rs` — 7
- `crates/ritsu/tests/fixed/worker_park.rs` — 140

### Fixed queue, admission and shutdown projections — 2,783 whole-file lines

Successors: `room`, `queue`, `place`, `term`, `closing`, `task_rights`, `closing-proof.py`, and the shared-core conditional vacancy proof above. The linked retirement/join composition covers the latter at the named seams above. **No equivalent proof** for the full transfer/publication history.

- `crates/ritsu/proofs/return_handshake.rs` — 289
- `crates/ritsu/proofs/returns.rs` — 60
- `crates/ritsu/proofs/shutdown.rs` — 183
- `crates/ritsu/proofs/steal_dispatch.rs` — 73
- `crates/ritsu/proofs/support/drive.rs` — 66
- `crates/ritsu/proofs/vacancy.rs` — 1,621
- `crates/verus-async/proofs/shared/vacancy.rs` — 80
- `crates/verus-async/proofs/stealing.rs` — 239
- `crates/verus-async/temporal/vacancy.rs` — 172

### Fixed driver projections and model roots — 3,577 whole-file lines

Successors: `readiness`, `source_attempt`, `slab`, `timers`, `watch`, `lookout_park`, `readiness-proof.py`, `timer-control.sh`, `readiness_check`, `alarm_loom`, and the conditional driver and native migration checks above. **No equivalent successor** for the full system-to-callback temporal chain or the fixed lookup contract.

- `crates/ritsu/loom/tests/io_driver.rs` — 725
- `crates/ritsu/loom/tests/readiness.rs` — 338
- `crates/ritsu/loom/tests/vacancy.rs` — 375
- `crates/ritsu/proofs/clock_owner.rs` — 48
- `crates/ritsu/proofs/edge.rs` — 319
- `crates/ritsu/proofs/edge_budget.rs` — 30
- `crates/ritsu/proofs/native_subscription.rs` — 640
- `crates/ritsu/proofs/readiness.rs` — 208
- `crates/ritsu/proofs/registry.rs` — 319
- `crates/ritsu/proofs/registry_delivery.rs` — 152
- `crates/ritsu/proofs/support/driver_token.rs` — 215
- `crates/verus-async/temporal/driver.rs` — 165
- `crates/verus-async/temporal/edge.rs` — 43

### Fixed weak-memory roots — 1,316 whole-file lines

Successors: bounded `runtime_loom`, `call_loom`, `room_loom`, `local_park`, GenMC `park`/`seat`. **No successor** for an equivalent weak-memory proof of the combined queue/stock/interrupt/shutdown chain.

- `crates/verus-memory/irc11/driver_occupancy.rs` — 142
- `crates/verus-memory/irc11/driver_stop.rs` — 50
- `crates/verus-memory/irc11/driver_token.rs` — 153
- `crates/verus-memory/irc11/interrupt.rs` — 50
- `crates/verus-memory/irc11/vacancy_hint.rs` — 208
- `crates/verus-memory/irc11/worker_credits.rs` — 215
- `crates/verus-memory/irc11/worker_returns.rs` — 498

### Fixed-only proof and suite entry scripts — 2,616 whole-file lines

Successors: `room-proof.py`, `closing-proof.py`, `token-proof.py`, `readiness-proof.py`, public admission/shutdown/transfer probes. **No successor** for the exact fixed negative controls wherever the corresponding claim above has no successor. Preserve the shared projections and each live negative control before taking out dispatch entries.

- `scripts/dispatch-cuts.py` — 135
- `scripts/drive-proof.py` — 122
- `scripts/driver-token.py` — 557
- `scripts/edge-control.sh` — 23
- `scripts/shutdown-proof.py` — 114
- `scripts/spawn-probe.py` — 158
- `scripts/subscription.py` — 400
- `scripts/vacancy-proof.py` — 880
- `scripts/worker-tcp.py` — 227

### Fixed-only measuring programs — 874 whole-file lines

Successors: baseline public `counts`/`probe`, `perf/swap_checks.py` and the `perf/baseline.py swap` command, and public protocol/soak replay. **No successor** for exact pinned-worker skew, separate worker cold paths and fixed reactor polling intervals; keep all recorded results and fixed-tag compare builds.

- `perf/poll_intervals.py` — 95
- `perf/poll_probe.py` — 78
- `perf/src/bin/returns.rs` — 103
- `perf/src/bin/started_skew.rs` — 156
- `perf/src/bin/worker_cold.rs` — 40
- `perf/src/bin/worker_tcp.rs` — 402

Whole-file candidate subtotal: **21,532 lines in 88 files**.

### Mixed dependants — 4,613 input lines to review, **not** deletion credit

Cut only the fixed-core projection after naming and checking its replacement. Keep actual file, buffer, pool, loan, and permit claims. Candidates below come from a conservative transitive `mod`/`include!` scan; this is an upper bound on files to inspect, not proof of a live dependency. `check-arena.py` and `join_arena.rs` additionally need a replacement for the fixed receipt cut; the generic ready-set proof is not that replacement.

- `crates/ritsu/loom/tests/deadline.rs` — 135
- `crates/ritsu/loom/tests/remote.rs` — 383
- `crates/ritsu/loom/tests/steal.rs` — 178
- `crates/ritsu/loom/tests/wait_map.rs` — 590
- `crates/ritsu/proofs/flight_descriptor.rs` — 100
- `crates/ritsu/proofs/flight_settlement.rs` — 66
- `crates/ritsu/proofs/pooled_recovery.rs` — 107
- `crates/ritsu/proofs/recycle.rs` — 206
- `crates/ritsu/proofs/shared/buffer_storage.rs` — 34
- `crates/verus-async/proofs/fleet.rs` — 466
- `crates/verus-async/proofs/group.rs` — 443
- `crates/verus-async/proofs/worker.rs` — 123
- `crates/verus-async/temporal/credit_service.rs` — 286
- `crates/verus-async/temporal/group.rs` — 382
- `crates/verus-async/temporal/inventory.rs` — 223
- `crates/verus-async/temporal/loans.rs` — 86
- `crates/verus-async/temporal/ownership.rs` — 263
- `crates/verus-async/temporal/permit.rs` — 282
- `crates/verus-memory/irc11/file_credit.rs` — 45
- `crates/verus-memory/irc11/file_pool.rs` — 49
- `crates/verus-memory/loom/tests/detached_event.rs` — 166

### Worker-owned event layout and rejected scheduler trials — 10,023 input lines (not a deletion count)

Remove the owned queue/epoll path and its `replacement-candidate` owned switch; preserve the measured shared arm and its 100-look hold. Retire the wake slot, one-CPU yield, few-CPU cutoff, and shortest/home spread trial selectors and their named model and harness cells. Keep common queue, lookout, release, proof and measurement paths; do not delete the prototype shell or its model clients as a unit. Shared successor: `ritsu/src/core`, `queue`, `watch`, `lookout_park`, shared `runtime_loom`/`runtime_shuttle` and public `probe swap`/quota/help cells. **No successor** for owned-queue, rejected cutoffs or alternative policies as such. `lazy-role`/`adaptive-lookout` switches go only after fixing the selected behavior in the shared replay. Preserve `exp/sleep-calls` as a separate pending experiment, not a rejected trial. The counts below are complete containing files: exact mixed deletion lines cannot be claimed until the slicing patches and proof retargets exist.

- `.github/workflows/prototype.yml` — 454
- `crates/ritsu-core-proto/Cargo.toml` — 74
- `crates/ritsu-core-proto/models/loom/Cargo.toml` — 33
- `crates/ritsu-core-proto/models/shuttle/Cargo.toml` — 36
- `crates/ritsu-core-proto/src/driver.rs` — 693
- `crates/ritsu-core-proto/src/metrics.rs` — 543
- `crates/ritsu-core-proto/src/runtime.rs` — 2,465
- `crates/ritsu-core-proto/src/runtime/lookout.rs` — 407
- `crates/ritsu-core-proto/src/runtime/queue.rs` — 278
- `crates/ritsu-core-proto/src/sys/epoll.rs` — 275
- `crates/ritsu-core-proto/tests/active_reader.rs` — 96
- `crates/ritsu-core-proto/tests/counters.rs` — 325
- `crates/ritsu-core-proto/tests/lookout.rs` — 313
- `crates/ritsu-core-proto/tests/sockets.rs` — 796
- `crates/ritsu-core-proto/tests/split_wait.rs` — 139
- `crates/ritsu-core-proto/tests/turn_counts.rs` — 89
- `perf/baseline.py` — 1,639
- `perf/baseline/Cargo.toml` — 56
- `perf/baseline/src/lib.rs` — 14
- `perf/connmem/Cargo.toml` — 41
- `perf/echo-cost.py` — 174
- `perf/test_adaptive_baseline.py` — 153
- `perf/test_few_cpus.py` — 96
- `perf/test_replacement.py` — 432
- `scripts/duty-proof.py` — 364
- `scripts/queue-proof.py` — 38

### Prototype duplicate adapters and comparison-only drivers — 4,770 input lines (not a deletion count)

Retire the production-equivalent copies when fixtures and benchmark arms can use public Ritsu, not the model app or any native/non-native backend still wired through it. Public successors are `ritsu::io`, `LocalExecutor`, `time`, `supervisor` and the `runtime` tests from the shared candidate. Model compilation and the executable proof controls still using these files must be retargeted before counting any removal.

- `crates/ritsu-core-proto/src/executor.rs` — 315
- `crates/ritsu-core-proto/src/io.rs` — 115
- `crates/ritsu-core-proto/src/net.rs` — 117
- `crates/ritsu-core-proto/src/runtime.rs` — 2,465
- `crates/ritsu-core-proto/src/source.rs` — 696
- `crates/ritsu-core-proto/src/split.rs` — 533
- `crates/ritsu-core-proto/src/supervise.rs` — 84
- `crates/ritsu-core-proto/src/sys.rs` — 105
- `crates/ritsu-core-proto/src/udp.rs` — 65
- `crates/ritsu-core-proto/src/unix.rs` — 275

### Mixed checks and controls — 9,318 input lines (not a deletion count)

Remove only fixed/mock or rejected-feature registrations, including `inline-readiness` and `retained-readiness` after promoted-waiter and marked-attempt checks run against the public core. Keep `miri-memory`, `miri-sync`, `miri-proto`, real H2/WS, file and ring tests and shared primitives; in `miri-tasks` and `miri-io`, remove only the fixed selectors and add their named replacements from the step 1 ledger. Preserve the current adapter obligations while `proof/link-ws-h2` and `audit/new-core` work; no assumed proof successor before those land.

- `.github/workflows/macos.yml` — 102
- `.github/workflows/suites.yml` — 286
- `crates/ritsu/Cargo.toml` — 82
- `crates/ritsu/src/executor.rs` — 900
- `crates/ritsu/src/internal.rs` — 118
- `crates/ritsu/src/lib.rs` — 95
- `crates/ritsu/src/primitives.rs` — 947
- `crates/verus-memory/check-arena.py` — 908
- `crates/verus-memory/proofs/support/join_arena.rs` — 1,314
- `scripts/buffer-control.sh` — 341
- `scripts/channel-control.sh` — 393
- `scripts/check.sh` — 351
- `scripts/ci-select.py` — 676
- `scripts/concurrent-types.py` — 85
- `scripts/e2e.sh` — 183
- `scripts/lookout-control.sh` — 37
- `scripts/lookout-model-control.sh` — 33
- `scripts/memory.sh` — 326
- `scripts/observer-cuts.py` — 418
- `scripts/slot-control.sh` — 46
- `scripts/sync-control.sh` — 363
- `scripts/temporal.sh` — 728
- `scripts/test-ci-select.py` — 586

### Additional measuring and model cuts

| Input | Lines in file | Disposition |
| --- | ---: | --- |
| `perf/busy_tail_shards.py` | 346 | Archive the analyzer with the rejected arm; no successor for owned-layout modeling. Shared candidate tails use `perf/busy_tail.py` and the live quota/help cells. |
| `perf/busy_tail.py`, `perf/cost-map.py` | 228, 478 | Keep shared cost and tail comparisons; remove only rejected arms. Shared candidate measurements are the successor, not a replay of the rejected results. |
| `perf/lookout_replay.py`, `perf/lookout_schedules.rs`, `perf/lookout_stress.py` | 76, 294, 162 | Keep active shared-lookout schedules; drop obsolete-policy cases only. No successor for those rejected policies. |
| `perf/test_adaptive_baseline.py`, `scripts/lookout-model-control.sh` | 153, 33 | Retire rejected-arm expectations; keep the selected lookout model and its mutations. No successor for owned-layout expectations. |
| `perf/poll_report.py` | 73 | Historical rendering only; retain to interpret archived data. Do not delete with the live fixed polling programs. |

### Exact local suite cuts (subset of mixed files, counted separately)

- `scripts/check.sh` `stress-thread|stress-worker` arm — 5 lines currently; Retire the `stress-thread` alias, keep the shared `stress-worker` seeded histories and remove the duplicated driver setting.
- `scripts/check.sh` `worker-stress` arm — 5 lines currently; Fold portable release soak into the surviving shared scheduler stress suite; preserve release-mode evidence and driver cleanup tests.
- `scripts/check.sh` `worker-tcp` arm — 7 lines at `42a83aa0`; CI now runs the unchanged control from the exact fixed snapshot. No successor for the fixed worker driver timing control itself; use public socket/protocol replay and `core-soak` for current progress and loaded delivery.

Keep `demo-2` and `demo-4`, all captured CSVs and existing measurement reports. In `scripts/ci-select.py` and `.github/workflows/suites.yml`, remove the matching selector and case aliases, never the whole shared workflow. Preserve the fixed tag as a historical benchmark reference, not a shipped backend.

### Identified owned-layout function cuts — 197 lines

These function spans exclude attributes, documentation and callers. They are
a lower bound within the mixed-file review envelope, not additional whole-file
lines. **No successor** for those owned-only mechanisms; use the shared
role, queue and park checks above for the portable invariants.

- `crates/ritsu-core-proto/src/driver.rs:owned` — 6
- `crates/ritsu-core-proto/src/driver.rs:wait_private` — 16
- `crates/ritsu-core-proto/src/driver.rs:look_owned` — 7
- `crates/ritsu-core-proto/src/duty.rs:sleep_owned` — 21
- `crates/ritsu-core-proto/src/runtime/lookout.rs:enter_owner` — 10
- `crates/ritsu-core-proto/src/runtime/lookout.rs:leave_owner` — 13
- `crates/ritsu-core-proto/src/runtime/lookout.rs:sweep` — 49
- `crates/ritsu-core-proto/src/sys/epoll.rs:wait_private` — 20
- `crates/ritsu-core-proto/src/sys/epoll.rs:wait_owned` — 16
- `crates/ritsu-core-proto/src/sys/epoll.rs:scans_leave_private_bells_and_partial_batches_visible` — 26
- `crates/ritsu-core-proto/src/sys/epoll.rs:owned_wait_arms_a_timer_after_an_empty_wait` — 13

### Adoption gates still open

The linked retirement proof and native steal schedule are successors at their
stated scope. They do not certify the final alarm/lookout/wake policy, native
kernel fairness, or all fixed weak-memory and receipt witnesses. Keep those
inputs, the intentionally retired affinity and advisory-vacancy witnesses,
and the rejected-policy controls until their disposition is approved. The
exact candidate still needs the stage 1 latency, CPU, throughput and count
replay, and the public workload and rollback checks. This branch is not an
adoption decision or authorization to delete.

### Rollback rehearsal

Set `BASE` to the green fixed parent and `SWAP` to the end of the future
contiguous, non-merge adoption range. Do not use this branch's historical
merge range. Use a disposable clone on the CI/rehearsal host:

```sh
set -eu
mkdir -p target
clone=$(mktemp -d "$PWD/target/core-rollback.XXXXXXXX")
git clone --shared --no-checkout . "$clone"
cd "$clone"
git remote remove origin
git switch --detach "$SWAP"
test "$(git rev-parse HEAD)" = "$SWAP"
test -z "$(git status --porcelain)"
git merge-base --is-ancestor "$BASE" "$SWAP"
test -z "$(git rev-list --merges "$BASE..$SWAP")"
git revert --no-commit "$BASE..$SWAP"
git diff --cached --exit-code "$BASE" --
git diff --exit-code --
cargo +stable test --locked -p ritsu --test spawn --test shutdown
```

Before an adoption cut exists, `scripts/public-core-rehearsal.sh` builds a
synthetic one-commit cut in a disposable clone below `target/`, using the
exact fixed Mini-Redis predecessor and the exact rehearsal tree. It checks
both tree identities before and after revert, builds and tests the reverted
predecessor, and runs the same public probe against both cores. It does not
revert the historical merge range, push, or tag. The local tree-only trial
on `93d4c2dc` reproduced the fixed tree
`8ccd2b5602a1f4e1b687ed4a68ec6af28fc887a5a6b68c33e47b17b3d80f06a9`;
[CI reproduced the predecessor tree](https://github.com/mkusaka/ritsu/actions/runs/53213787130/job/164788454638)
and passed all 56 fixed spawn/shutdown tests and both lifecycle probes. The
job failed afterward because it had not staged the log for artifact upload;
the workflow now puts both public arm logs in its evidence directory.

The CI rehearsal exposed fixtures that assumed the old topology or a stoppable
process driver. `worker-tcp` keeps the original topology checks on the fixed
snapshot; `remote` measures the public shared core and requires exactly one
allocation per blocked submission after warmup. The Miri promotion fixture
still checks live waiter migration and supplies a scoped foreign queue with
manual edge delivery instead of starting the permanent driver thread. Linux
Miri cannot register urgent-data interest; the native registration keeps it.
The supervisor cleanup fixture uses its existing virtual clock without
changing cleanup or report assertions. The seeded shutdown fixture checks
immediate cleanup on explicit shutdown and watchdog-bounded cleanup after
`Drop`; `a_drop_does_not_wait_for_a_thread_outside` distinguishes those
contracts. The ledger still requires exactly one destruction of every token.

Only the integrator tags `fixed-core` at `BASE`, immediately before
publishing the final range. Do not publish a tag or perform a revert now.
