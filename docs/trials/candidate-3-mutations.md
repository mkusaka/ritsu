# Candidate 3 wake and ownership mutations

## Round 2 — Merged attendance repair and trace fix

Merged the latest standalone candidate at `3264d54e`. It contains the audited
[attendance repair](https://github.com/mkusaka/ritsu/blob/475e3e17/docs/audit-candidate-3.md#repair-and-checks)
as `8207486b` plus the follow-up `3a173069` (decision 0689 at `475e3e17`,
renumbered 0676 in the standalone port). The old High stranded timer T when the
lookout and the event waiter both blocked in callbacks without calling an idle
worker. No new scheduler defect was established in this round.

**Trace-only defect fixed in `30ddb600`.** On the old code, the event wait
returned a readable descriptor and a due timer; a second collection cleared
the readiness attribution before delivering the batch. On the merged code,
a different sequence also failed: a second collection appended readiness
behind a timer and labelled the earlier timer as readiness. Both controls
failed before the fix. The driver now records exactly the readiness ranges
as each collection detaches them, preserves callback order, and clears that
metadata when it drains the batch. Both regressions run with `runtime-debug`;
they do not assert that any wake was lost. `check_delivery()` still accepts the
unmodified driver after the delivery link update.

**Attendance replay.** With `replacement-candidate`, the native `lookout`
integration tests rejected both no-op bodies (`Driver::lookout_calling`,
`Driver::attend_if_calling`) and the negation deletion at the alarm-batch
publication. The negation deletion at regular shared rescue survived that
suite; `regular_rescue_marks_socket_callbacks_before_delivery` rejects it
with a ready Unix stream and the only worker held in a poll. Thus all four
ordinary attendance mutants were rejected on the merged candidate. This is
not a weak-memory check.

| Additional single-cut control | Native `lookout` | Independent check |
| --- | --- | --- |
| Omit the lookout entry's attendance request or the worker delivery recheck | Both rejected | `duty-proof.py:check_delivery` rejects both. |
| Omit the entry fence, pre-poll recheck, or either post-callback clearing | All four survived | `duty-proof.py:check_delivery` rejects each exact cut. The fence and poll also have planted `lookout_park` model faults. |
| Omit the retirement recheck | Survived | `premise-links.py:help_claim` refuses the altered retirement release before Verus. `lookout_park` models the omission separately. |

**Public-core port sites** (reference `61e00c2d`; no public-core edits here):

- `crates/ritsu/src/core/driver.rs`: `Scratch` (152), `Driver::collect` (241)
  and `collect_timers` (271) need per-batch attribution. `Driver::wait`'s
  `end_event_wait` closure (360) must carry it forward rather than replacing
  it. `Driver::deliver` (225) and `rescue` (233) must use or pass the same batch
  to the trace-aware drain without changing the self-wait or attendance guards.
- `crates/ritsu/src/core/runtime/lookout.rs`: both callback drains in
  `Shared::keep_watch` (176 and 271); update the rescue caller in
  `crates/ritsu/src/core/runtime/model_tests.rs` (106). Port the two driver
  regressions when the public core wires in the trace hooks (they are absent
  from that snapshot).

### Closing the historical gaps

Of the 90 open Class 3 edits, 40 failed exact native replays, one moved to
Class 1, and 49 remain open. `Socket::forget` for the simulated socket moved
because its entire `Watch` implementation is `cfg(ritsu_model = "shuttle")`:
ordinary builds do not execute it. This is not a verdict for Shuttle. No open
edit was moved to Class 2 on the strength of a new source-link guess.

| Function or group | Rejected | Control |
| --- | ---: | --- |
| `Locked::hand`, `Shared::note_turns`, `Shared::give_surplus`, `Shared::place` | 22 | Hold both workers during transfer. Check an open recipient, busy/sleeping turn samples, each side of the surplus threshold, and preservation of the delivered suffix including the pinned load. For `give_surplus`, this rejects its no-op, both load operators, both half-difference operators and the threshold flip. For `place`, it rejects the no-op, all three all-asleep gate edits, the mode flip, both load operators and the suffix subtraction edit. |
| `Shared::has_work`, `Runtime::finish`, `Seat::give_back` | 3 | One real pinned runnable with an empty shared queue; a finite external shutdown that must join the foreign lookout within its budget; a returned seat reserved before its deferred retry wake. |
| `Part::take`, `Room::refill`, `Room::give_back_at`, `Stock::collect` | 5 | Follow cached credits through refill, debit, and the refund threshold. The maximum credit at stamp zero catches XOR in `Stock::collect`; the two live-sampling edits stay open. |
| `Publication::read` | 1 | Insert and cancel a minimum exactly one nanosecond after `begin`, then check the replacement minimum. |
| `Ended::drop`, `Reference::is`, `Runnable::wake_data`, `JoinError` | 9 | One unclaimed destructor invocation with panic containment; match the actual waker address and distinguish two task allocations; a classification and equality matrix including panic. |

Stable macOS passed 209 candidate unit, runtime, lookout and shutdown tests
with `-j4`, all 15 runtime-debug driver tests, and five selected
`lookout_park` controls. The native replays applied one cargo-mutants diff at a
time from the merged inventory. The model tests are separate evidence and do
not replay OS waits. No Linux mutation counts below changed.

### Work left after this round

These groups need a longer fixture or modeling pass (budget more than an hour
per group). Counts are edits, not evidence that the unmutated runtime fails.
Exact keys are `open` in [the baseline](../mutation-gaps.txt).

| Open | Risk | Next step |
| ---: | --- | --- |
| 8 — `Duty` sleep/watch and `Asleep` delivery/offer sampling | A live event role might go unattended, or workers might miss visible work or leave sleep for no reason. | Drive the two-worker deep-to-limited transition with a deterministic `Sleeper`; exercise both event-queue ownership modes and an empty/stale versus live peer offer. |
| 3 — `Shared::keep_watch` cadence | An alarm or movable task may wait through a long rest despite live demand. | Couple the first confirmation, a changed turn, and the published alarm to an explicit clock/barrier and assert the retry or call before the next rest. |
| 10 — `Shared::work` turn paths | Due I/O or a pinned task may be delayed indefinitely by runnable work. | Separate the turn-budget and elapsed-time triggers in a controlled clock run, then queue pinned and movable work while toggling the crowded branch. |
| 1 — fatal worker unwind | An internal panic could leave retirement or cleanup incomplete. | In a disposable subprocess, plant an internal panic outside user-panic containment and assert the required exit path. |
| 2 — concurrent `Stock::collect` | An empty sampled part that receives a return concurrently may change when a waiter can claim credit. | Pause between the hint read and the flush; check credit conservation and observer notification for both orderings. |
| 21 — surplus, placement masks and search order | Skewed peer selection, unnecessary self-handoffs, or unserved queued work under contention. | Use three workers with distinct queues and controlled asleep/stuck bits. Check conservatively that transfers preserve work and use an eligible recipient; test equal-load tie handling separately. |
| 4 — `Builder::build` crowded cut and worker seed | Boundary oversubscription policy or correlated peer picks. | Fix the reported CPU count on both sides of the threshold, then test candidate coverage with deterministic seeds (including zero), not a performance threshold. |

The [protocol lane's checker mechanism](https://github.com/mkusaka/ritsu/blob/42e4c4bb/scripts/protocol-mutants.sh)
now baselines 223 carried-over keys (84 Class 1, 90 Class 2, 49 open). Three
historical branch sites disappeared: the old event flag in `Driver::collect`,
the old split in `Scratch::deliver_traced`, and the old rescue guard in
`Shared::keep_watch`. The 84 Class 3 edits rejected by the two rounds of native
controls are intentionally not on the list. Keys use source text, with
operator and surrounding statements when needed to distinguish repeated lines.
Replaying the carried-over keys through `mutation-gaps.py` reported no new
survivors; adding one unlisted edit from the same inventory reported exactly
one. This is a gate check, not another sweep, and does not say what an
unexecuted shard would find.

## Round 1 — Linux, 2027-01-03

[Deep checks 53337590487](https://github.com/mkusaka/ritsu/actions/runs/53337590487)
mutated `3bce7727` with `replacement-candidate`. This report does not ascribe
those verdicts to the later main merge (`647cd1af`). Each row below uses source
positions from the run, not the post-merge lines. See the
[campaign plan](../checking.md#candidate-3-ordinary-mutations).

All 24 shards returned complete artifacts. The three snapshots collected 14,
23 and then 24 shards, at least 20 minutes apart. The gap checker found no
incomplete shard or timeout without a still-running test in its log.

| Tested | Killed by Linux suite | Did not compile | Class 1 | Class 2 | Class 3 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,267 | 670 (537 failures + 133 hangs) | 287 | 84 | 92 | 134 (90 open) |

The 310 survivors are the three class columns. The Linux kill
rate is 68.4% of edits that compiled. Local regression replays rejected
55 distinct sampled survivors, including some already rejected by an
independent guard; these do not add to the original Linux kill count.

Class 1 is equivalent behavior or diagnostics, including edits that have no
execution in this feature/platform cut; an inactive edit is not a waiver for a
different configuration. Class 2 names an existing guard replayed with the
exact artifact edit against the run revision. A source-link refusal checks
that the proved path is still wired, not that the OS schedules it. Verus
refusals here mean an actual failed assertion, precondition or postcondition,
not setup failure or solver timeout. Class 3 is a test gap: a new regression
rejects some of these; the others remain open for review. No new baseline
scheduler defect was established by the killed controls.

### Native controls after the merge

Stable macOS with `-j4` passed 187 tests across `--lib`, `--test runtime`,
`--test lookout` and `--test shutdown`; the two obsolete fixtures are still ignored. Replay one edit at a time, restore the
source, then rerun the unchanged command. The commands below do not run the
mutations themselves; use the artifact's `diff/` for the specific edit.

```sh
cargo +stable test --locked -j4 -p ritsu-core-proto --features replacement-candidate --lib
cargo +stable test --locked -j4 -p ritsu-core-proto --features replacement-candidate,runtime-debug \
  --lib trace_
```

The positive fixtures cover the readiness prefix before handoff, the next
alarm after detachment, exclusive ownership of a timer's last use, a real
readiness observer retaining its FIFO position across repoll, distinct
registrations of logical watches, dropped sleeps and close observers, poll and
delivery guard cleanup, FIFO/give/refusal in the queue, and a lookout thread
initiating shutdown without joining itself. Native replays use one edit each;
these are regression tests, not proof of arbitrary scheduling.

The largest open groups are placement/surplus policy, live lookout cadence,
worker turn and sleep choices, and room credit boundaries. Keep these open
rather than treating an uncovered configuration or a still-untried schedule
as evidence of equivalence. Do not qualify the candidate from this campaign.

## Round 1 function inventory

The dispositions below are the Round 1 snapshot. Round 2 additions and the
active open keys are recorded above and in [mutation-gaps.txt](../mutation-gaps.txt).

### `driver.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `Driver::after_wait` | 1 | 458:9 `body → ()`, 461:43 `replace \|\| with &&`, 461:46 `delete !`, 467:60 `replace >= with <` | Only counters, trace attribution, or stall-report text; not the wake itself. |
| `Driver::alarm` | 2 | 648:22 `replace && with \|\|`, 664:29 `replace && with \|\|`, 669:23 `delete !`, 669:30 `replace && with \|\|` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Driver::before_wait` | 1 | 442:9 `body → ()`, 443:13 `replace && with \|\|`, 446:63 `replace <= with >` | Only counters, trace attribution, or stall-report text; not the wake itself. |
| `Driver::collect` | 1 | 277:42 `delete !` | Only counters, trace attribution, or stall-report text; not the wake itself. |
| `Driver::collect_timers` | 1 | 322:12 `delete !`, 324:65 `replace - with +` | Only counters, trace attribution, or stall-report text; not the wake itself. |
| `Driver::collect_timers` | 2 | 324:65 `replace - with /` | `counters` / `equal_targets_still_receive_one_call_per_timer` rejects the exact edit. |
| `Driver::cover_first` | 3 | 629:9 `body → ()` | Native regression rejected this edit. |
| `Driver::describe` | 1 | 701:9 `body → "xyzzy".into()`, 701:9 `body → String::new()` | Only counters, trace attribution, or stall-report text; not the wake itself. |
| `Driver::end_event_wait` | 2 | 369:48 `replace <= with >`, 370:38 `delete !` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Driver::overdue` | 1 | 715:9 `body → None`, 715:9 `body → Some(Default::default())`, 716:10 `delete !` | Only counters, trace attribution, or stall-report text; not the wake itself. |
| `Driver::rescue_alarms` | 2 | 304:9 `body → None` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Driver::split_wait` | 1 | 383:9 `body → Ok(Default::default())` | The edited arm is Linux few-cpus or one-cpu-yield, not enabled by replacement-candidate. |
| `Driver::wait_private` | 2 | 393:9 `body → ()` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Scratch::deliver_traced` | 2 | 179:9 `body → ()` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Scratch::deliver_traced` | 2 | 187:12 `delete !` | `runtime-debug` / `equal_targets_still_receive_one_call_per_timer` rejects the exact edit. |

### `duty.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `Duty::describe_seat` | 1 | 708:9 `body → "xyzzy".into()`, 708:9 `body → String::new()` | Model diagnostics or a macOS-only test fixture, not a change to the scheduler. |
| `Duty::is_asleep` | 3 | 551:34 `replace << with >>` | Native regression rejected this edit. |
| `Duty::is_over` | 3 | 437:9 `body → true` | Open: show a predicate-false worker really waits and departure or work makes it leave. |
| `Duty::is_used` | 3 | 638:9 `body → true` | Native regression rejected this edit. |
| `Duty::keep_watch` | 3 | 399:23 `replace && with \|\|` | Open: take a first unquiet sample and then two quiet samples. |
| `Duty::leave` | 2 | 499:25 `replace && with \|\|` | proofs/watch.rs rejects the exact edit. |
| `Duty::needs_waiter` | 3 | 670:9 `body → true`, 670:32 `replace && with \|\|` | Native regression rejected this edit. |
| `Duty::park_for_test` | 1 | 130:9 `body → ()` | Model diagnostics or a macOS-only test fixture, not a change to the scheduler. |
| `Duty::remove` | 2 | 659:9 `body → ()` | proofs/watch.rs rejects the exact edit. |
| `Duty::sleep_deep` | 3 | 338:9 `body → false`, 347:24 `replace && with \|\|` | Open: cover the deep sleeper before and after a watcher confirms its role. |
| `Duty::sleep_owned` | 3 | 170:13 `replace && with \|\|`, 171:13 `replace && with \|\|` | Native regression rejected this edit. |
| `Duty::sleepers` | 3 | 557:9 `body → 0`, 557:9 `body → 1` | Native regression rejected this edit. |
| `Duty::withdraw` | 3 | 581:9 `body → ()` | Native regression rejected this edit. |

### `room.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `<impl Drop for Closed<'_>>::drop` | 3 | 477:9 `body → ()` | Native regression rejected this edit. |
| `<impl fmt::Display for NoRoom>::fmt` | 1 | 66:9 `body → Ok(Default::default())` | Only text written by the Debug or Display formatter. |
| `Part::take` | 3 | 130:9 `body → false` | Open: no independent rejection recorded. |
| `Room::give_back_at` | 3 | 247:62 `replace * with +`, 247:62 `replace * with /` | Open: no independent rejection recorded. |
| `Room::refill` | 3 | 271:24 `replace && with \|\|` | Open: cover zero and nonzero proposed credit and an unsuccessful stock CAS. |
| `Room::sample` | 1 | 336:9 `body → (0, HashSet::from_iter([Default::default()]))`, 336:9 `body → (0, HashSet::new())`, 336:9 `body → (1, HashSet::from_iter([Default::default()]))`, 336:9 `body → (1, HashSet::new())`, 340:27 `replace >= with <` | Counters-only snapshot; it never grants or revokes credit. |
| `Room::with_batch` | 3 | 217:31 `replace > with <`, 217:31 `replace > with ==`, 217:31 `replace > with >=` | Native regression rejected this edit. |
| `Room::with_stock` | 3 | 209:45 `replace / with %`, 209:45 `replace / with *`, 209:50 `replace * with +`, 209:50 `replace * with /` | Native regression rejected this edit. |
| `Stock::collect` | 3 | 152:40 `replace & with ^`, 152:40 `replace & with \|`, 152:48 `replace > with >=` | Open: cover an empty stamped part and a simultaneous return without losing a credit. |

### `runtime.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `<impl Sleeper for Asleep<'_, SWEEP>>::deliver` | 3 | 696:39 `replace && with \|\|`, 696:43 `delete !` | Open: no independent rejection recorded. |
| `<impl Sleeper for Asleep<'_, SWEEP>>::note` | 1 | 715:9 `body → ()` | Only disabled counters; queue publication and ringing are unchanged. |
| `<impl Sleeper for Asleep<'_, SWEEP>>::wait` | 1 | 671:37 `replace != with ==`, 672:58 `replace != with ==` | Only disabled counters; queue publication and ringing are unchanged. |
| `<impl Sleeper for Asleep<'_, SWEEP>>::waits_at` | 3 | 645:9 `body → false`, 645:9 `body → true` | Open: no independent rejection recorded. |
| `Builder::build` | 2 | 2124:88 `replace > with <`, 2124:88 `replace > with ==`, 2124:88 `replace > with >=` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Builder::build` | 1 | 2151:31 `delete !`, 2152:17 `replace && with \|\|`, 2152:33 `replace > with <`, 2152:33 `replace > with ==`, 2152:33 `replace > with >=`, 2153:17 `replace && with \|\|`, 2153:85 `replace == with !=` | The edited arm is Linux few-cpus or one-cpu-yield, not enabled by replacement-candidate. |
| `Builder::build` | 3 | 2160:48 `replace > with <`, 2160:48 `replace > with ==`, 2160:48 `replace > with >=` | Open: no independent rejection recorded. |
| `Locked<'_>::hand` | 3 | 486:9 `body → None` | Open: exercise successful handoff and a recipient that retires before handoff. |
| `Runtime::finish` | 3 | 2433:41 `replace \|\| with &&` | Open: distinguish inside shutdown, finite outside wait and the lookout closing from its callback. |
| `Runtime::finish` | 3 | 2435:45 `replace != with ==` | Native regression rejected this edit. |
| `Seat::give_back` | 3 | 1843:9 `body → Default::default()` | Open: drop a live seat while a retry observer is already waiting. |
| `Shared::deliver` | 2 | 874:31 `replace \|\| with &&`, 874:46 `replace == with !=` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::give_surplus` | 3 | 950:9 `body → ()`, 957:41 `replace + with *`, 957:41 `replace + with -`, 961:22 `replace ^= with &=`, 961:22 `replace ^= with \|=`, 961:34 `replace << with >>`, 962:22 `replace ^= with &=`, 962:22 `replace ^= with \|=`, 962:34 `replace >> with <<`, 963:22 `replace ^= with &=`, 963:22 `replace ^= with \|=`, 963:34 `replace << with >>`, 964:78 `replace & with ^`, 964:78 `replace & with \|`, 964:86 `replace - with /`, 968:35 `replace < with <=`, 968:35 `replace < with ==`, 968:35 `replace < with >`, 969:63 `replace / with %`, 969:63 `replace / with *`, 970:20 `replace <= with >` | Open: check the chosen peer is inside the offer mask and that a transfer preserves every runnable. |
| `Shared::hand` | 2 | 999:9 `body → false` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::hand_or_keep` | 2 | 984:29 `replace \|\| with &&` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::has_work` | 3 | 1184:40 `replace > with <` | Open: test the pinned hint when there is no movable candidate in the queue. |
| `Shared::level` | 3 | 1168:9 `body → ()`, 1170:19 `replace > with ==`, 1170:19 `replace > with >=`, 1170:23 `replace * with +`, 1170:30 `replace + with *`, 1171:70 `replace - with +`, 1171:78 `replace / with %`, 1171:78 `replace / with *` | Native regression rejected this edit. |
| `Shared::measure` | 1 | 1036:9 `body → ()`, 1039:63 `replace + with *`, 1039:63 `replace + with -` | Only disabled counters; queue publication and ringing are unchanged. |
| `Shared::note_turns` | 2 | 1013:9 `body → ()`, 1019:27 `replace &= with \|=`, 1019:30 `delete !`, 1019:34 `replace << with >>`, 1021:27 `replace \|= with &=`, 1021:32 `replace << with >>` | gapclose-control.py:adapters rejects the exact edit (source link, not a native failure). |
| `Shared::note_turns` | 3 | 1014:59 `replace >= with <`, 1017:43 `replace == with !=`, 1018:16 `delete !`, 1025:37 `replace & with ^`, 1025:37 `replace & with \|`, 1025:42 `replace << with >>`, 1025:51 `replace != with ==` | Open: compare a steady busy turn, an advancing turn, and a sleeping peer on the next sample. |
| `Shared::place` | 3 | 892:9 `body → ()`, 894:51 `delete !`, 894:55 `replace << with >>`, 896:19 `replace & with ^`, 896:19 `replace & with \|`, 896:28 `replace == with !=`, 901:24 `replace == with !=`, 902:43 `delete !`, 902:53 `delete !`, 905:54 `replace + with *`, 905:54 `replace + with -`, 912:46 `replace - with +`, 916:13 `delete match arm Spread::Stay` | Open: exercise a delivered suffix with one asleep peer, one long poll, and one eligible recipient. |
| `Shared::registration` | 2 | 767:21 `replace == with !=` | gapclose-control.py:adapters rejects the exact edit (source link, not a native failure). |
| `Shared::schedule` | 2 | 827:13 `replace && with \|\|`, 840:60 `replace + with *`, 840:60 `replace + with -` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::search` | 3 | 1118:40 `replace << with >>` | Open: compare victim rotation with both low and high peer bits set. |
| `Shared::steal` | 2 | 1087:33 `replace < with <=`, 1087:33 `replace < with ==` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::work` | 3 | 1205:19 `replace += with *=`, 1212:25 `replace && with \|\|`, 1212:35 `replace >= with <`, 1212:53 `replace \|\| with &&`, 1212:83 `replace >= with <`, 1236:24 `delete !`, 1236:33 `replace && with \|\|`, 1274:75 `replace && with \|\|`, 1274:78 `delete !`, 1290:28 `replace \|\| with &&` | Open: separate due/early and used/empty cuts, followed by pinned and movable work. |
| `Shared::work` | 2 | 1207:31 `replace && with \|\|`, 1208:32 `replace && with \|\|`, 1331:36 `delete !` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::work` | 1 | 1214:43 `replace == with !=`, 1214:48 `replace && with \|\|`, 1214:78 `replace >= with <`, 1243:44 `delete !`, 1243:51 `replace && with \|\|`, 1243:76 `replace && with \|\|`, 1243:89 `replace && with \|\|`, 1243:92 `delete !` | The edited arm is Linux few-cpus or one-cpu-yield, not enabled by replacement-candidate. |
| `Shared::work` | 1 | 1332:62 `replace && with \|\|` | Only disabled counters; queue publication and ringing are unchanged. |
| `Spawner::probe` | 1 | 1613:9 `body → Box::leak(Box::new(Default::default()))` | test-clock is off here; enabling it rejects this replacement at compile time (Probe: Default, E0277). |
| `count` | 1 | 163:5 `body → ()` | Only disabled counters; queue publication and ringing are unchanged. |
| `has_driver` | 3 | 369:5 `body → true` | Native regression rejected this edit. |
| `nearest_for` | 2 | 386:8 `delete !` | gapclose-control.py:adapters rejects the exact edit (source link, not a native failure). |
| `run_worker` | 3 | 2265:34 `replace + with *` | Open: no independent rejection recorded. |
| `run_worker` | 1 | 2269:17 `delete !` | The edited arm is Linux few-cpus or one-cpu-yield, not enabled by replacement-candidate. |
| `run_worker::<impl Drop for Fatal>::drop` | 3 | 2221:13 `body → ()` | Open: test a fatal worker panic only in a disposable subprocess. |

### `runtime/alarm_look.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `AlarmLook<T>::cover` | 2 | 49:45 `replace < with <=` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `AlarmLook<T>::event_waiting` | 3 | 37:9 `body → false` | Native regression rejected this edit. |

### `runtime/lookout.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `file constants` | 1 | 23:9 `delete match arm b"8"`, 24:9 `delete match arm b"16"`, 25:9 `delete match arm b"100"` | The compile-time trial override is unset; the candidate uses the None arm. |
| `Lookout::cover_alarm` | 2 | 149:34 `replace \|\| with &&` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Lookout::enter_owner` | 3 | 109:53 `replace \| with &`, 109:58 `replace << with >>` | Native regression rejected this edit. |
| `Lookout::enter_owner` | 1 | 109:53 `replace \| with ^` | The worker sets its previously clear bit once under the gate; only that worker clears it on departure. |
| `Lookout::leave` | 2 | 96:9 `body → ()` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::keep_watch` | 2 | 249:25 `replace < with <=`, 249:25 `replace < with ==`, 249:25 `replace < with >`, 269:36 `replace >= with <`, 308:17 `delete match arm Action::Rest`, 356:36 `delete !`, 362:24 `replace match guard adaptive && gate.clock.sleepers > 0 && gate.clock.sleepers < now.len() with false`, 362:24 `replace match guard adaptive && gate.clock.sleepers > 0 && gate.clock.sleepers < now.len() with true`, 362:33 `replace && with \|\|`, 362:56 `replace > with >=`, 362:60 `replace && with \|\|`, 362:83 `replace < with <=`, 362:83 `replace < with ==`, 362:83 `replace < with >`, 367:37 `replace << with >>`, 368:48 `replace & with ^`, 368:48 `replace & with \|`, 368:54 `replace == with !=`, 368:59 `replace && with \|\|`, 368:91 `replace != with ==`, 370:48 `replace \|= with &=`, 379:42 `replace - with /`, 388:36 `replace match guard !first && self.driver.duty.is_used() with true`, 388:43 `replace && with \|\|`, 401:30 `replace != with ==`, 401:35 `replace \|\| with &&` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::keep_watch` | 1 | 300:23 `replace != with ==` | Only the optional lookout metric is incremented. |
| `Shared::keep_watch` | 3 | 333:34 `replace \|\| with &&`, 334:35 `replace \|= with &=`, 334:43 `replace \|\| with &&` | Open: drive owned and shared patrols through rest, confirmation and a published alarm. |
| `Shared::sweep` | 2 | 186:9 `body → ()`, 223:28 `replace > with <`, 223:28 `replace > with ==`, 223:28 `replace > with >=`, 223:32 `replace && with \|\|` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Shared::sweep` | 1 | 208:41 `delete !` | The edited arm is Linux few-cpus or one-cpu-yield, not enabled by replacement-candidate. |
| `since` | 2 | 43:5 `body → Default::default()` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `since` | 1 | 48:5 `body → Default::default()` | This substitute for elapsed time is specific to the Shuttle build. |
| `wait_timeout` | 2 | 58:5 `body → MutexGuard::from(Default::default())`, 58:5 `body → MutexGuard::from_iter([Default::default()])`, 58:5 `body → MutexGuard::new()`, 58:5 `body → MutexGuard::new(Default::default())` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |

### `runtime/queue.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `Queue<T, R>::deque_len` | 2 | 268:9 `body → 0`, 268:9 `body → 1` | proofs/queue.rs (wake-slot) rejects the exact edit. |
| `Queue<T, R>::enqueue` | 1 | 179:18 `replace && with \|\|`, 179:21 `delete !` | wake-slot is off; these instructions do not exist in the candidate build. |
| `Queue<T, R>::hand` | 2 | 238:9 `body → None` | proofs/queue.rs (wake-slot) rejects the exact edit. |
| `Queue<T, R>::movable` | 2 | 81:35 `replace + with *`, 81:35 `replace + with -` | proofs/queue.rs (wake-slot) rejects the exact edit. |
| `Queue<T, R>::pop` | 1 | 97:24 `replace < with <=`, 97:24 `replace < with ==`, 97:24 `replace < with >`, 97:33 `replace \|\| with &&`, 97:60 `replace && with \|\|` | wake-slot is off; these instructions do not exist in the candidate build. |
| `Queue<T, R>::pop` | 2 | 97:55 `replace == with !=`, 97:81 `replace == with !=` | proofs/queue.rs (wake-slot) rejects the exact edit. |
| `Queue<T, R>::pop` | 3 | 108:28 `delete !` | Native regression rejected this edit. |
| `Queue<T, R>::surplus` | 3 | 262:9 `body → ()` | Native regression rejected this edit. |
| `Queue<T, R>::take` | 3 | 151:9 `body → vec![]` | Native regression rejected this edit. |
| `Queue<T, R>::take_into` | 2 | 167:24 `replace < with <=`, 167:24 `replace < with ==` | proofs/queue.rs (wake-slot) rejects the exact edit. |
| `Queue<T, R>::take_into` | 1 | 167:24 `replace < with >` | wake-slot is off; these instructions do not exist in the candidate build. |

### `runtime/self_wait.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `Turn::direct` | 2 | 21:9 `body → false` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Turn::known` | 2 | 15:9 `body → true` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `Turn::transfer` | 2 | 29:9 `body → ()`, 29:33 `replace && with \|\|`, 29:36 `delete !` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `begin_poll::<impl Drop for Polling>::drop` | 3 | 39:13 `body → ()` | Native regression rejected this edit. |
| `defer_alarm` | 2 | 88:9 `replace && with \|\|` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `deferred_here` | 3 | 78:5 `body → false`, 78:5 `body → true` | Native regression rejected this edit. |
| `delivering` | 2 | 69:20 `replace match guard c.turn.known(w) with false`, 69:20 `replace match guard c.turn.known(w) with true` | duty-proof.py:check_delivery rejects the exact edit (source link, not a native failure). |
| `delivering::<impl Drop for Delivery>::drop` | 3 | 62:13 `body → ()` | Native regression rejected this edit. |

### `source.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `<impl Drop for Sleep>::drop` | 3 | 719:9 `body → ()` | Native regression rejected this edit. |
| `<impl Future for Operation<'_, S, F>>::poll` | 3 | 597:16 `delete !` | Native regression rejected this edit. |
| `<impl Watch for ritsu_check::sim::Socket>::forget` | 3 | 211:9 `body → ()` | Open: no independent rejection recorded. |
| `<impl std::fmt::Debug for Io<S>>::fmt` | 1 | 516:9 `body → Ok(Default::default())` | Only text written by the Debug or Display formatter. |
| `Sleep::cancel` | 3 | 711:9 `body → ()` | Native regression rejected this edit. |
| `Watch::descriptor` | 3 | 183:9 `body → Some(-1)`, 183:9 `body → Some(0)`, 183:9 `body → Some(1)` | Native regression rejected this edit. |

### `task.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `<impl Drop for Ended<T>>::drop` | 3 | 707:9 `body → ()` | Open: no independent rejection recorded. |
| `<impl Join<F::Output> for Task<F, K, H>>::debug_id` | 1 | 639:9 `body → 0`, 639:9 `body → 1` | Only instrumentation or the reported footprint; not the allocated layout or wake right. |
| `<impl Join<T> for Ended<T>>::debug_id` | 1 | 718:9 `body → 1` | Only instrumentation or the reported footprint; not the allocated layout or wake right. |
| `<impl PartialEq for JoinError>::eq` | 3 | 122:9 `body → true`, 122:26 `replace && with \|\|` | Open: no independent rejection recorded. |
| `<impl fmt::Debug for AbortHandle>::fmt` | 1 | 777:9 `body → Ok(Default::default())` | Only text written by the Debug or Display formatter. |
| `<impl fmt::Debug for Handle<T>>::fmt` | 1 | 851:9 `body → Ok(Default::default())` | Only text written by the Debug or Display formatter. |
| `<impl fmt::Debug for JoinError>::fmt` | 1 | 95:9 `body → Ok(Default::default())` | Only text written by the Debug or Display formatter. |
| `Handle<T>::join_at` | 1 | 794:9 `body → Region::from(Default::default())`, 794:9 `body → Region::from_iter([Default::default()])`, 794:9 `body → Region::new()`, 794:9 `body → Region::new(Default::default())` | Runtime-debug-only scope wrapper; not reached by this build. The offered constructor substitutions are not a normal join path. |
| `JoinError::is_cancelled` | 3 | 57:9 `body → true` | Open: compare successful, panicking and cancellation outcomes. |
| `JoinError::is_closed` | 3 | 67:9 `body → true` | Open: compare the neighboring cancellation variants. |
| `JoinError::is_late` | 3 | 62:9 `body → true` | Open: compare the neighboring cancellation variants. |
| `Reference<H>::identity` | 1 | 581:9 `body → (Box::leak(Box::new(Default::default())), Default::default())` | Only instrumentation or the reported footprint; not the allocated layout or wake right. |
| `Reference<H>::is` | 3 | 586:9 `body → false`, 586:9 `body → true` | Open: no independent rejection recorded. |
| `Runnable<H>::wake_data` | 3 | 534:9 `body → Default::default()` | Open: no independent rejection recorded. |
| `Schedule::finished` | 1 | 141:9 `body → Default::default()` | The default body already returns the same empty Later. |
| `new` | 1 | 319:52 `replace > with >=`, 320:32 `replace > with >=` | Only the allocation strategy at exactly LARGE changes; the payload and execution right are unchanged. |
| `size_of` | 1 | 354:5 `body → 0`, 354:5 `body → 1` | Only instrumentation or the reported footprint; not the allocated layout or wake right. |

### `timers.rs`

| Function | Class | Edit at run revision | Disposition |
| --- | ---: | --- | --- |
| `Publication<'_>::read` | 3 | 70:9 `body → 1` | Open: observe the previous minimum during replacement and cancellation. |
| `Timers<U>::scan_part` | 1 | 175:9 `body → None`, 175:9 `body → Some(Default::default())` | Mac-only test probe; neither publishes nor delivers alarms. |
