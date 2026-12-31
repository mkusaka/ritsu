# Atomic access review

`python3 scripts/checkers/atomics.py` compares these rows in source order to
explicit atomic operations and fences in `crates/{ritsu,ritsu-core-proto}/src`
across cfgs, including in-tree test instrumentation. Insert `/src/` after the
crate name. Nested operations and multiple calls per line have separate rows.
CAS/update lists success then failure. Shared macro bodies count once at the
ordering-bearing call, not per expansion. Initialization, exclusive `get_mut`,
implicit formatting, library internals, examples and external test callers
aren't atomic instructions in this inventory. This is a lexical drift check,
not type inference; review aliases, new methods and macro indirection by hand.
The sequential Kani harnesses (`kani_*.rs`) are not part of any build and are left out.

Tools name the narrowest relevant evidence, not complete path coverage.
iRC11 names a history client; Loom names a bounded test or model family, not
an SC proof. `Loom follow-up` labels native-only evidence where a bounded
schedule check still needs to be added. Miri means sampled test scope (CI), not systematic exploration.
herd7 names a [compiled cut](checkers.md#compiled-memory-checks). GenMC
followed by a case name means a [bounded IR cut](checkers.md#genmc-on-stable-rust-ir)
under RC11 and IMM. Its `seat` is room stock, not herd7's sleeping seat.
The mutex-based one-shot has no explicit production atomic here: GenMC
`oneshot` and Loom `native_sync` check its slot transitions. GenMC results
need independent evidence: the registered `spin-fmutex` counts differ with
new Clang IR. For both herd7 and GenMC, `+handoff`
assumes a separate release/acquire transfer and **does not** justify relying
on a racy hint. `→ GenMC` marks candidates, **not results**.

`GenMC test TYPE +handoff` maps a test access to `test_TYPE_METHOD_ORDER`
in `python3 scripts/checkers/genmc.py sites`. For example, a `Bool` load
with `Acquire` maps to `test_Bool_load_Acquire`. The source supplies the
method and ordering; the reviewed row supplies the atomic type. Identical
operations share a visibility check with representative operands. It does
not check the surrounding test, actual timing or whether a handoff occurs.

| Site | Operation | Order | Tool | Argument and limit |
| --- | --- | --- | --- | --- |
| ritsu/blocking/shared.rs:226 | self.refuse.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/blocking/shared.rs:398 | pool.refuse.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs:402 | pool.refuse.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs:451 | pool.refuse.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs:465 | pool.refuse.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs:469 | pool.refuse.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs:492 | live.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs:493 | ran.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs:494 | live.fetch_sub | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/blocking/shared.rs:504 | ran.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/blocking.rs:414 | group.failed.load | Acquire | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs:194 | self.1.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel/oneshot.rs:220 | signal.1.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs:237 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel/oneshot.rs:255 | drops.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs:256 | signal.1.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs:272 | signal.1.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/oneshot.rs:274 | signal.1.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs:319 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel/rendezvous.rs:335 | signal.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs:373 | observed.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel/rendezvous.rs:377 | unlocked.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs:432 | signal.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs:518 | signal.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel/rendezvous.rs:520 | signal.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1049 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/channel.rs:1078 | next.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1081 | next.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1122 | signal.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1146 | signal.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1213 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1218 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1235 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1240 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1266 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1284 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1316 | new.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1318 | old.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel.rs:1319 | new.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/channel_hint.rs:26 | self.misses.load | Relaxed | Loom channel_hint; herd7 +handoff | Miss history only tunes bounded spinning; lock decides. |
| ritsu/channel_hint.rs:33 | self.misses.store | Relaxed | Loom channel_hint; herd7 +handoff | Miss history only tunes bounded spinning; lock decides. |
| ritsu/channel_hint.rs:35 | self.misses.store | Relaxed | Loom channel_hint | Miss history only tunes bounded spinning; lock decides. |
| ritsu/diagnostic_steps.rs:8 | counter.fetch_add | Relaxed | iRC11 poll_meter | Approximate count, no payload or joint snapshot. |
| ritsu/diagnostics.rs:31 | POLLS.load | Relaxed | iRC11 poll_meter | Approximate count, no payload or joint snapshot. |
| ritsu/diagnostics.rs:32 | BUDGET_YIELDS.load | Relaxed | iRC11 poll_meter | Approximate count, no payload or joint snapshot. |
| ritsu/diagnostics.rs:33 | EXPLICIT_YIELDS.load | Relaxed | iRC11 poll_meter | Approximate count, no payload or joint snapshot. |
| ritsu/executor.rs:95 | self.announced.store | Relaxed | Loom root_probe; herd7 +handoff | Stop spinning early only; recheck queue under lock. |
| ritsu/executor.rs:149 | self.announced.store | Relaxed | Loom root_probe | Stop spinning early only; recheck queue under lock. |
| ritsu/executor.rs:155 | self.announced.load | Relaxed | Loom root_probe; herd7 +handoff | Stop spinning early only; recheck queue under lock. |
| ritsu/fs/cursor.rs:98 | self.shared.store | SeqCst | herd7 cursor | Sharing invalidates private offset optimization; not the cursor lease proof. |
| ritsu/fs/cursor.rs:123 | self.shared.load | SeqCst | herd7 cursor | Sharing invalidates private offset optimization; not the cursor lease proof. |
| ritsu/future/gate_steps.rs:7 | cell.swap | AcqRel | iRC11 future_gate | RMW carries wakes through coalescing and retirement. |
| ritsu/io/deadline_tests.rs:242 | looks.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/deadline_tests.rs:356 | self.0.store | SeqCst | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/deadline_tests.rs:367 | called.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/deadline_tests.rs:369 | called.store | SeqCst | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/deadline_tests.rs:374 | called.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/delayed.rs:14 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/delayed.rs:48 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/delayed.rs:50 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/delayed.rs:52 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/edge.rs:115 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/edge.rs:144 | first.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/edge.rs:145 | second.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/interrupt.rs:4 | cell.swap | AcqRel | iRC11 interrupt | Chain pending changes through exchange; OS delivery assumed. |
| ritsu/io/kqueue.rs:528 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/kqueue.rs:580 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/kqueue.rs:603 | deletes.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/kqueue.rs:614 | deletes.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/kqueue.rs:787 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs:444 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/linux.rs:502 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs:523 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs:617 | old.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs:618 | live.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/linux.rs:619 | count.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/occupancy_access.rs:8 | self.0.store | Relaxed | iRC11 driver_occupancy; herd7 +handoff | Owner adds before checking; concurrent removal may cost an extra look. |
| ritsu/io/occupancy_access.rs:11 | self.0.load | Relaxed | iRC11 driver_occupancy; herd7 +handoff | Owner adds before checking; concurrent removal may cost an extra look. |
| ritsu/io/parker.rs:42 | self.0.load | Acquire | Loom io_driver | Acquire the current token before selecting or resuming a wait. |
| ritsu/io/parker.rs:57 | self.0.store | SeqCst | Loom io_driver; herd7 watchdog | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs:58 | fence | SeqCst | Loom io_driver; herd7 watchdog | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs:61 | self.0.store | SeqCst | Loom io_driver | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs:74 | fence | SeqCst | Loom io_driver; herd7 watchdog | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs:75 | self.0.load | SeqCst | Loom io_driver; herd7 watchdog | Single owner; announce before scanning, clear on abort. |
| ritsu/io/parker.rs:80 | self.0.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/plain.rs:27 | self.chosen.store | Relaxed | Loom io_driver; herd7 plain | Park CAS publishes choice to notifying exchange; late wakes may see next choice. |
| ritsu/io/plain.rs:42 | self.chosen.load | Relaxed | Loom io_driver; herd7 plain | Park CAS publishes choice to notifying exchange; late wakes may see next choice. |
| ritsu/io/plain.rs:54 | self.chosen.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs:68 | self.reports.fetch_add | AcqRel | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs:70 | self.reports.load | Acquire | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs:76 | self.reports.update | AcqRel/Acquire | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs:96 | self.stream.update | AcqRel/Acquire | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs:306 | stream.load | Acquire | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs:316 | stream.compare_exchange | AcqRel/Acquire | Loom readiness (model); → GenMC | Version ties clear to observation; new edge must survive stale clear. No wrap in cut. |
| ritsu/io/readiness.rs:463 | stream.load | Acquire | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs:533 | self.1.store | SeqCst | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs:545 | check.1.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs:552 | self.0.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs:557 | self.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs:579 | self.0.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs:584 | self.0.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs:605 | count.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs:617 | count.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs:631 | self.returned.store | SeqCst | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs:665 | pause.returned.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs:696 | self.completed.store | SeqCst | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness.rs:715 | nested.completed.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/readiness.rs:1103 | source.reports.store | Release | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/readiness_steps.rs:69 | flag.store | Release | iRC11 driver_stop; herd7 stop | Publish shutdown before stop is observed; not delivery. |
| ritsu/io/readiness_steps.rs:70 | flag.load | Acquire | iRC11 driver_stop; herd7 stop | Publish shutdown before stop is observed; not delivery. |
| ritsu/io/test_clock.rs:217 | self.woken.store | Release | herd7 clock | Exchange consumes published root wake; assumes clock driver service. |
| ritsu/io/test_clock.rs:412 | root.woken.swap | AcqRel | herd7 clock | Exchange consumes published root wake; assumes clock driver service. |
| ritsu/io/token_access.rs:5 | cell.compare_exchange | AcqRel/Acquire | iRC11 driver_token; Loom io_driver; herd7 plain | Single RMW order carries notification and park choice. |
| ritsu/io/token_access.rs:11 | cell.swap | AcqRel | iRC11 driver_token; Loom io_driver; herd7 plain | Single RMW order carries notification and park choice. |
| ritsu/io/worker.rs:88 | self.attended.load | SeqCst | herd7 watchdog; GenMC depart | Attendance orders watchdog rest against owner activation or departure. |
| ritsu/io/worker.rs:119 | owner.looks.load | Acquire | herd7 look → GenMC | Look counter publishes a completed look; not proof of timely service. |
| ritsu/io/worker.rs:235 | self.parker.looks.fetch_add | AcqRel | herd7 look → GenMC | Look counter publishes a completed look; not proof of timely service. |
| ritsu/io/worker.rs:375 | poller.driver.parker.attended.store | SeqCst | herd7 watchdog | Attendance orders watchdog rest against owner activation or departure. |
| ritsu/io/worker.rs:387 | parker.attended.store | SeqCst | GenMC depart | Attendance orders watchdog rest against owner activation or departure. |
| ritsu/io/worker.rs:445 | self.place.load | SeqCst | herd7 place → GenMC | Place orders migration and selection; table lock authorizes registration. |
| ritsu/io/worker.rs:465 | self.place.load | SeqCst | herd7 place → GenMC | Place orders migration and selection; table lock authorizes registration. |
| ritsu/io/worker.rs:489 | self.place.store | SeqCst | herd7 place → GenMC | Place orders migration and selection; table lock authorizes registration. |
| ritsu/io/worker_tests.rs:42 | place.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs:231 | self.0.attended.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs:422 | parker.attended.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs:431 | parker.looks.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs:433 | parker.looks.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs:503 | place.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs:624 | looks.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/io/worker_tests.rs:674 | done.store | SeqCst | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/io/worker_tests.rs:677 | done.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/occupancy_steps.rs:10 | slot.store | Relaxed | iRC11 channel_hint; herd7 +handoff | Stale occupancy affects probe only; lock rechecks. |
| ritsu/occupancy_steps.rs:13 | slot.load | Relaxed | iRC11 channel_hint; herd7 +handoff | Stale occupancy affects probe only; lock rechecks. |
| ritsu/primitives/park_atomic.rs:8 | word.fetch_sub | Acquire | iRC11 park; Loom park | Advertise releases preceding writes; consuming RMW acquires the signal. |
| ritsu/primitives/park_atomic.rs:9 | word.load | Acquire | iRC11 park; Loom park | Advertise releases preceding writes; consuming RMW acquires the signal. |
| ritsu/primitives/park_atomic.rs:10 | word.swap | Acquire | iRC11 park; Loom park | Advertise releases preceding writes; consuming RMW acquires the signal. |
| ritsu/primitives/park_atomic.rs:11 | word.swap | Release | iRC11 park; Loom park | Advertise releases preceding writes; consuming RMW acquires the signal. |
| ritsu/primitives.rs:838 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/primitives.rs:849 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/primitives.rs:888 | calls.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/primitives.rs:889 | peer.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/primitives.rs:958 | self.0.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/primitives.rs:973 | flag.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/primitives.rs:975 | flag.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/runtime/reply.rs:379 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/runtime/reply.rs:396 | old.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/runtime/reply.rs:397 | new.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/runtime/return_handshake.rs:23 | pending.fetch_add | Release | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs:24 | parked_full.swap | AcqRel | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs:31 | pending.load | Acquire | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs:32 | pending.swap | Acquire | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs:50 | parked_full.swap | AcqRel | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/return_handshake.rs:55 | parked_full.swap | Release | iRC11 worker_returns; Loom credit | Gate exchange orders pending credit against full scan; reset preserves RMW chain. |
| ritsu/runtime/vacancy.rs:42 | self.waiting.store | Relaxed | Loom vacancy; herd7 vacancy | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime/vacancy.rs:49 | fence | SeqCst | Loom vacancy; herd7 vacancy | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime/vacancy.rs:50 | self.waiting.load | Relaxed | Loom vacancy; herd7 vacancy | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime/vacancy.rs:58 | self.waiting.load | Relaxed | Loom vacancy; herd7 offered | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime/vacancy.rs:92 | self.waiting.load | Relaxed | Loom vacancy | Exact only after taking all relevant inbox locks. |
| ritsu/runtime/vacancy.rs:119 | fence | SeqCst | Loom vacancy; herd7 vacancy | Register before scan, publish before look. Paired fences exclude two misses. |
| ritsu/runtime.rs:248 | self.0[id / WORD].fetch_or | SeqCst | herd7 discovery; GenMC claim | Idle and work bits must not both be missed. Locks authorize transfer. |
| ritsu/runtime.rs:251 | fence | SeqCst | herd7 discovery | Idle and work bits must not both be missed. Locks authorize transfer. |
| ritsu/runtime.rs:259 | self.0[id / WORD].fetch_and | SeqCst | GenMC claim | Claim one bit only; stale hint does not transfer work. |
| ritsu/runtime.rs:268 | self.0[index].load | SeqCst | herd7 discovery | Idle and work bits must not both be missed. Locks authorize transfer. |
| ritsu/runtime.rs:397 | self.cursor.fetch_add | Relaxed | GenMC cursor | Round-robin start only; no task publication. |
| ritsu/sim/completion.rs:43 | NEXT.try_update | Relaxed/Relaxed | Miri completion_wins_before_cancel | Checked RMW allocates identity only; no reuse on exhaustion. |
| ritsu/stdio.rs:371 | first.swap | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/supervisor.rs:588 | self.next.fetch_add | Relaxed | Miri supervisor | Ticket identity only; uniqueness requires no wrap. |
| ritsu/sync/token_steps.rs:5 | flag.swap | AcqRel | iRC11 token | Sticky cancellation carries prior writes to observer. |
| ritsu/sync/token_steps.rs:8 | flag.load | Acquire | iRC11 token | Sticky cancellation carries prior writes to observer. |
| ritsu/timed/condvar.rs:38 | self.timed.store | Relaxed | Loom timed; herd7 +handoff | Condition lock orders choice; late notification may end another wait early. |
| ritsu/timed/condvar.rs:43 | self.timed.store | Relaxed | Loom timed | Condition lock orders choice; late notification may end another wait early. |
| ritsu/timed/condvar.rs:53 | self.timed.load | Relaxed | Loom timed; herd7 +handoff | Condition lock orders choice; late notification may end another wait early. |
| ritsu/uring/owner.rs:372 | hide_first_drain.swap | SeqCst | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/uring/owner.rs:472 | hide_first_drain.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/uring/owner.rs:838 | self.1.store | Release | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/uring/owner.rs:881 | probe.1.load | Acquire | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/uring/owner.rs:1409 | probe.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/uring/owner.rs:1415 | count.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/uring/owner.rs:1858 | monitor.0.hide_first_drain.store | SeqCst | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu/uring/owner.rs:1927 | hide_first_drain.load | SeqCst | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu/uring/wake.rs:9 | self.0.store | SeqCst | Loom uring | Arm then locked inbox recheck or notifier takes the flag. |
| ritsu/uring/wake.rs:18 | self.0.swap | SeqCst | Loom uring | Arm then locked inbox recheck or notifier takes the flag. |
| ritsu/uring_transition.rs:47 | self.state.load | Acquire | Loom uring | CAS arbitrates dispatch and cancellation; retry uses observed phase. |
| ritsu/uring_transition.rs:49 | self.state.compare_exchange | AcqRel/Acquire | Loom uring | CAS arbitrates dispatch and cancellation; retry uses observed phase. |
| ritsu/worker_error_steps.rs:6 | flag.store | Release | iRC11 worker_error; herd7 failure | Publish failure before finishing; observer acquires it. |
| ritsu/worker_error_steps.rs:10 | flag.load | Acquire | iRC11 worker_error; herd7 failure | Publish failure before finishing; observer acquires it. |
| ritsu-core-proto/closing.rs:62 | self.0.load | SeqCst | Loom publication_loom; Miri | Monotone phase; only now acquires, stale seems_open cannot grant admission. |
| ritsu-core-proto/closing.rs:68 | self.0.load | Relaxed | Loom publication_loom; Miri | Monotone phase; only now acquires, stale seems_open cannot grant admission. |
| ritsu-core-proto/closing.rs:466 | self.1.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/closing.rs:481 | unlocked.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/closing.rs:486 | unlocked.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/closing_steps.rs:36 | word.fetch_max | SeqCst | Loom closing_links; Verus closing | Monotone phase through the production step; callback delivery is separate. |
| ritsu-core-proto/driver.rs:446 | self.closed.load | SeqCst | herd7 driver | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu-core-proto/driver.rs:583 | self.closed.load | SeqCst | GenMC closed | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu-core-proto/driver.rs:588 | self.closed.store | SeqCst | herd7 driver; GenMC closed | Closing flag publishes earlier state, not descriptor lifetime. |
| ritsu-core-proto/driver.rs:651 | self.0.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/driver.rs:665 | waiter.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/mark_steps.rs:12 | word.compare_exchange | SeqCst/SeqCst | Loom call_loom; herd7 alarm | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/mark_steps.rs:17 | word.store | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/mark_steps.rs:25 | word.store | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/mark_steps.rs:33 | word.swap | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/mark_steps.rs:40 | word.fetch_add | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/mark_steps.rs:47 | word.fetch_sub | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/mark_steps.rs:59 | word.compare_exchange | SeqCst/SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/mark_steps.rs:67 | bits.fetch_or | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/mark_steps.rs:75 | bits.fetch_and | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:168 | self.asleep.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:175 | self.asleep.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:185 | self.deep.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:195 | self.limited.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:203 | self.watcher.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:219 | self.resting.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:228 | self.used.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:233 | self.role.load | SeqCst | Loom call_loom; → GenMC | Exclusive event role; order claim and release against registration and scan. |
| ritsu-core-proto/marks.rs:238 | self.searching.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:243 | self.asleep.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:249 | self.offered.0.load | SeqCst | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu-core-proto/marks.rs:255 | self.offered.0.fetch_or | SeqCst | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu-core-proto/marks.rs:261 | self.offered.0.load | SeqCst | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu-core-proto/marks.rs:264 | self.offered.0.fetch_and | SeqCst | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu-core-proto/marks.rs:270 | self.offered.0.load | SeqCst | Loom call_loom; → GenMC | Offer spare work before checking searchers; clear under queue lock. |
| ritsu-core-proto/marks.rs:286 | self.searching.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:300 | self.used.load | SeqCst | Loom call_loom; → GenMC | Total order for competing sleep, duty and wake decisions; no OS guarantee. |
| ritsu-core-proto/marks.rs:303 | self.role.load | SeqCst | Loom call_loom; → GenMC | Exclusive event role; order claim and release against registration and scan. |
| ritsu-core-proto/marks.rs:312 | self.role.load | SeqCst | Loom call_loom; → GenMC; herd7 alarm | Exclusive event role; order claim and release against registration and scan. |
| ritsu-core-proto/metrics.rs:98 | slot.store | Relaxed | Miri metrics::observations; GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:98 | slot.load | Relaxed | Miri metrics::observations; GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:102 | slot.load | Relaxed | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:183 | block.0[i].load | Relaxed | GenMC count +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:312 | self.previous.load | Relaxed | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:319 | self.previous.store | Relaxed | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:367 | self.publisher.store | Relaxed | GenMC publisher +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:372 | self.ready.store | Relaxed | GenMC ready +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:375 | self.ready.load | Relaxed | Miri metrics::observations; GenMC ready +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:380 | self.publisher.load | Relaxed | Miri metrics::observations; GenMC publisher +handoff | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:394 | block.2[at].store | Relaxed | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:407 | slot.load | Relaxed | Miri metrics::observations | Lossy instrumentation; samples need not agree or publish tasks. |
| ritsu-core-proto/metrics.rs:422 | stamp.ready.store | Relaxed | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/metrics.rs:423 | stamp.publisher.store | Relaxed | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/probe.rs:67 | self.turns.busy.fetch_add | SeqCst | herd7 busy | Busy count orders last departure against idle observation; callbacks require lock. |
| ritsu-core-proto/probe.rs:79 | self.turns.busy.fetch_sub | SeqCst | GenMC idle | Busy count orders last departure against idle observation; callbacks require lock. |
| ritsu-core-proto/probe.rs:95 | self.turns.busy.load | SeqCst | herd7 busy; GenMC idle | Busy count orders last departure against idle observation; callbacks require lock. |
| ritsu-core-proto/probe.rs:146 | self.1.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/probe.rs:159 | dropped.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/readiness.rs:283 | self.word(side).load | SeqCst | Loom publication_loom; Miri; → GenMC | Edge CAS publishes to ready reader. Version wrap and OS reports outside cut. |
| ritsu-core-proto/readiness.rs:306 | self.word(side).compare_exchange | SeqCst/SeqCst | Loom publication_loom; Miri; → GenMC | Edge CAS publishes to ready reader. Version wrap and OS reports outside cut. |
| ritsu-core-proto/room/stock_word.rs:73 | word.load | Acquire | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. No retry; a failed attempt transfers nothing. |
| ritsu-core-proto/room/stock_word.rs:99 | word.compare_exchange | AcqRel/Acquire | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. No retry; a failed attempt transfers nothing. |
| ritsu-core-proto/room.rs:114 | self.0.fetch_or | AcqRel | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. Acquire refreshes retry; no wrap proof. |
| ritsu-core-proto/room.rs:119 | self.0.load | Acquire | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. Acquire refreshes retry; no wrap proof. |
| ritsu-core-proto/room.rs:121 | self.0.compare_exchange | AcqRel/Acquire | Loom room_loom; GenMC seat | One stock word binds count, stop and return version. Acquire refreshes retry; no wrap proof. |
| ritsu-core-proto/room.rs:325 | part.0.fetch_and | AcqRel | Loom room_loom; → GenMC | One stock word binds count, stop and return version. Acquire refreshes retry; no wrap proof. |
| ritsu-core-proto/room.rs:626 | self.0.fetch_add | Relaxed | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/room.rs:643 | line.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/room.rs:644 | watch.0.load | Relaxed | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/room.rs:716 | 0.store | Release | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/room.rs:730 | 0.store | Release | GenMC test U64 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/inspect.rs:39 | worker.queued.load | Relaxed | GenMC queued +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu-core-proto/runtime/inspect.rs:39 | worker.pinned.load | Relaxed | GenMC pinned +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu-core-proto/runtime/inspect.rs:110 | worker.turns.load | SeqCst | GenMC report +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu-core-proto/runtime/inspect.rs:177 | turn.load | SeqCst | GenMC turns +handoff | Diagnostic samples are not a simultaneous snapshot. |
| ritsu-core-proto/runtime/lookout.rs:72 | self.parked_owners.store | Relaxed | Loom follow-up | Owned parked-bit updates are serialized by the lookout state mutex; the bit does not publish socket data. |
| ritsu-core-proto/runtime/lookout.rs:72 | self.parked_owners.load | Relaxed | Loom follow-up | Read-modify-store uses the state mutex; native lookout tests exercise this path, not all interleavings. |
| ritsu-core-proto/runtime/lookout.rs:84 | self.parked_owners.store | Relaxed | Loom follow-up | Owned parked-bit updates are serialized by the lookout state mutex; the bit does not publish socket data. |
| ritsu-core-proto/runtime/lookout.rs:84 | self.parked_owners.load | Relaxed | Loom follow-up | Read-modify-store uses the state mutex; native lookout tests exercise this path, not all interleavings. |
| ritsu-core-proto/runtime/lookout.rs:187 | worker.turns.load | Relaxed | Loom lookout (model) | Turn changes adjust sampling cadence only, not evidence of service. |
| ritsu-core-proto/runtime/lookout.rs:216 | parked_owners.load | Relaxed | Loom follow-up | Snapshot under the lookout state mutex; a parked owner can service its own queue. |
| ritsu-core-proto/runtime/lookout.rs:223 | movable.load | Relaxed | Loom follow-up | Only a scheduling hint; a thief still rechecks work under the owner queue lock. |
| ritsu-core-proto/runtime/lookout.rs:257 | worker.movable.load | Relaxed | herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime/model_tests.rs:253 | replacement.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs:162 | turn.store | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs:208 | slot.store | SeqCst | GenMC test U32 +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs:219 | worker.queued.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs:221 | worker.queued.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs:221 | worker.movable.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs:263 | count.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs:267 | gone.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs:271 | gone.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retirement.rs:288 | count.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs:294 | count.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retirement.rs:305 | gone.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs:54 | self.0.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retry_tests.rs:64 | self.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs:346 | calls.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs:353 | calls.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs:366 | calls.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs:377 | self.0.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retry_tests.rs:498 | self.1.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/runtime/retry_tests.rs:550 | disposed.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs:559 | disposed.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs:721 | replacement.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime/retry_tests.rs:739 | replacement.0.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/runtime.rs:362 | shared.turn.fetch_add | Relaxed | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu-core-proto/runtime.rs:380 | slot.store | Relaxed | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/runtime.rs:399 | count.store | Relaxed | Loom runtime_loom; herd7 +handoff; GenMC pinned +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:406 | count.store | Relaxed | Loom runtime_loom; herd7 +handoff; GenMC pinned +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:470 | self.worker.movable.store | Relaxed | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:471 | self.worker.queued.store | Relaxed | Loom runtime_loom; herd7 +handoff; GenMC queued +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:508 | self.slot.load | Relaxed | Loom runtime_loom; → GenMC | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/runtime.rs:538 | self.slot.load | Relaxed | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/runtime.rs:645 | queued.load | Relaxed | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:731 | self.next_source.fetch_add | Relaxed | Loom follow-up | Native foreign-shard registration exercises the cursor. Relaxed rotation does not publish a registration or grant ownership. |
| ritsu-core-proto/runtime.rs:813 | self.turn.fetch_add | Relaxed | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu-core-proto/runtime.rs:868 | worker.queued.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:868 | worker.pinned.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:892 | slot.load | Relaxed | Loom runtime_loom; → GenMC | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/runtime.rs:920 | worker.queued.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:920 | worker.pinned.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:979 | worker.turns.load | Relaxed | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1002 | worker.queued.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1002 | worker.pinned.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1104 | turns.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1123 | movable.load | Relaxed | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1124 | movable.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1139 | worker.pinned.load | Relaxed | Loom runtime_loom; herd7 +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1159 | worker.turns.store | Relaxed | Loom runtime_loom; herd7 +handoff; GenMC turns, report +handoff | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1229 | worker.queued.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1233 | worker.movable.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1327 | turns.store | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1327 | worker.turns.load | Relaxed | Loom runtime_loom | Scheduling estimate only; locked queue or owner decides, not snapshot. |
| ritsu-core-proto/runtime.rs:1546 | turn.fetch_add | Relaxed | Loom runtime_loom | Rotation selects a starting worker only. |
| ritsu-core-proto/runtime.rs:1724 | slot.store | Relaxed | Loom runtime_loom; → GenMC; herd7 +handoff | Index set before task transfer; retirement requires ownership, not a hint. |
| ritsu-core-proto/seat.rs:33 | token.load | SeqCst | Loom call_loom; → GenMC | Moved parked-token test; the snapshot alone cannot deliver a ring. |
| ritsu-core-proto/sleep.rs:60 | bed.store | SeqCst | Loom call_loom; herd7 seat; GenMC park | Choice before PARKED; notifier reads after claiming that seat. |
| ritsu-core-proto/sleep.rs:67 | bed.load | SeqCst | Loom call_loom; herd7 seat; GenMC park | Choice before PARKED; notifier reads after claiming that seat. |
| ritsu-core-proto/source/attempt_tests.rs:17 | self.0.store | Relaxed | GenMC test Bool +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/source/attempt_tests.rs:26 | target.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:75 | target.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:77 | other.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:79 | target.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:85 | other.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:119 | current.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:167 | io.promoted.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:168 | old.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:169 | current.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:173 | current.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:213 | target.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:235 | io.promoted.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:237 | io.promoted.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:240 | current.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:240 | other.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:241 | old.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source/attempt_tests.rs:241 | cancelled.0.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source.rs:93 | socket.shared.load | Relaxed | GenMC test Bool +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/source.rs:218 | self.shared.store | Relaxed | herd7 +handoff | Exclusive teardown follows all completed descriptor borrows. |
| ritsu-core-proto/source.rs:294 | self.promoted.store | Relaxed | herd7 +handoff; GenMC promotion +handoff | Promotion hint under owner/registration transfer; does not order kernel operations. |
| ritsu-core-proto/source.rs:300 | self.shared.load | Relaxed | herd7 +handoff | Exclusive teardown follows all completed descriptor borrows. |
| ritsu-core-proto/source.rs:488 | self.promoted.load | Relaxed | herd7 +handoff | Promotion hint under owner/registration transfer; does not order kernel operations. |
| ritsu-core-proto/source.rs:544 | self.promoted.load | Relaxed | GenMC promotion +handoff | Promotion hint under owner/registration transfer; does not order kernel operations. |
| ritsu-core-proto/task/word.rs:26 | self.bits.load | SeqCst | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu-core-proto/task/word.rs:33 | self.bits.fetch_or | SeqCst | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu-core-proto/task/word.rs:34 | self.bits.fetch_and | SeqCst | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu-core-proto/task/word.rs:35 | self.bits.fetch_add | SeqCst | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu-core-proto/task/word.rs:43 | self.bits.compare_exchange_weak | SeqCst/SeqCst | Loom task_loom; Miri; → GenMC | RMW passes cell ownership and visibility; retry uses actual word. |
| ritsu-core-proto/term.rs:63 | self.over.store | SeqCst | Loom publication_loom; Miri; herd7 term | Publish end under lock; fast reader acquires; registration also holds lock. |
| ritsu-core-proto/term.rs:79 | self.over.load | SeqCst | Loom publication_loom; Miri; herd7 term | Publish end under lock; fast reader acquires; registration also holds lock. |
| ritsu-core-proto/term.rs:115 | this.term.over.load | SeqCst | Loom publication_loom; Miri | Publish end under lock; fast reader acquires; registration also holds lock. |
| ritsu-core-proto/term.rs:150 | self.1.fetch_add | SeqCst | GenMC test Usize +handoff | Test update visible after transfer; no concurrent overwrite. |
| ritsu-core-proto/term.rs:163 | released.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/term.rs:165 | released.load | SeqCst | GenMC test Usize +handoff | Test access after transfer; no claim about a racing sample. |
| ritsu-core-proto/timers.rs:55 | self.first.load | SeqCst | Loom alarm_loom; → GenMC; herd7 alarm | Locked writer publishes first deadline before looking for waiter; no clock proof. |
| ritsu-core-proto/timers.rs:67 | self.slot.load | SeqCst | Loom alarm_loom; → GenMC | Locked writer publishes first deadline before looking for waiter; no clock proof. |
| ritsu-core-proto/timers.rs:71 | self.slot.store | SeqCst | Loom alarm_loom; → GenMC; herd7 alarm | Locked writer publishes first deadline before looking for waiter; no clock proof. |
| ritsu-core-proto/token.rs:18 | bits.fetch_or | SeqCst | Loom call_loom; GenMC park | Order arming, observation and claim against competing publication. |
| ritsu-core-proto/token.rs:27 | bits.fetch_and | SeqCst | Loom call_loom; GenMC park | Order arming, observation and claim against competing publication. |
| ritsu-core-proto/token.rs:35 | bits.load | SeqCst | Loom call_loom; → GenMC | Order arming, observation and claim against competing publication. |
| ritsu-core-proto/token.rs:43 | word.compare_exchange | SeqCst/SeqCst | Loom call_loom; herd7 seat; GenMC park | One seat RMW order links park, notification and consumption. |
| ritsu-core-proto/token.rs:50 | word.swap | SeqCst | Loom call_loom; iRC11 core_token; GenMC park | One seat RMW order links park, notification and consumption. |
| ritsu-core-proto/token.rs:57 | word.swap | SeqCst | Loom call_loom; iRC11 core_token; herd7 seat; GenMC park | One seat RMW order links park, notification and consumption. |
