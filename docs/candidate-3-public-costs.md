# Candidate 3 public cost readout

[Checks 53305007547](https://github.com/mkusaka/ritsu/actions/runs/53305007547)
failed the x86-64 public switch cost gate: 38 denied `ritsu` rows exceeded
limits. Nothing here raises a limit or approves the switch. The run used
`5bcd3bed`, Rust 1.101.0, one counted window of 16 operations per row.
The left numbers are the checked-in present-core 1.101.0 x86-64 references
used by the failed gate, not same-host repeats. The right numbers are the
moving public facade (`ritsu`, not `proto-lazy`) in `operation-costs/sample.json`.
Identical values are printed once; reallocations were identical across all rows.
The counts precede the fixed-clock fixture in `30b2aa37`; neither new fixed-clock
results nor live request timings can be inferred from them.

| Operation | Instructions | RMWs | Allocations | Bytes | System calls |
| --- | ---: | ---: | ---: | ---: | ---: |
| broadcast | 12604 → 12567 | 168 → 170 | 17 | 400 | 0 |
| channel | 6724 → 6800 | 72 → 74 | 1 | 32 | 0 |
| echo-script | 5133 → 5091 | 8 → 10 | 0 | 0 | 0 |
| file-read | 29721 → 35481 | 310 → 344 | 64 | 2608 | 113 → 114 |
| h1-first-1 | 490783 → 491707 | 1048 → 1050 | 208 | 298576 → 298832 | 0 |
| h1-first-10 | 576655 → 577579 | 1048 → 1050 | 208 | 301312 → 301568 | 0 |
| h1-first-body | 531583 → 532267 | 1240 → 1242 | 208 | 299056 → 299312 | 0 |
| h1-reuse-1 | 290024 → 290534 | 678 | 82 | 150040 → 150296 | 0 |
| h1-reuse-10 | 375896 → 376406 | 678 | 82 | 152776 → 153032 | 0 |
| h1-reuse-body | 330824 → 331094 | 870 | 82 | 150520 → 150776 | 0 |
| h2-stream | 210715 → 210686 | 6 → 8 | 16 | 224 | 0 |
| join | 3369 → 3332 | 8 → 10 | 0 | 0 | 0 |
| lock | 3849 → 3700 | 72 → 74 | 0 | 0 | 0 |
| notify | 15557 → 13628 | 264 → 266 | 1 | 368 | 0 |
| select | 2105 → 2068 | 8 → 10 | 0 | 0 | 0 |
| semaphore | 4409 → 4372 | 104 → 106 | 0 | 0 | 0 |
| spawn | 23242 → 24114 | 360 → 362 | 22 | 856 | 0 |
| timeout | 5737 → 5812 | 72 → 74 | 0 | 0 | 0 |
| timer-arm | 10742 → 10836 | 118 → 120 | 3 | 1464 | 0 |
| timer-cancel | 6541 → 6477 | 64 | 0 | 0 | 0 |
| timer-fire | 10843 → 10965 | 158 → 160 | 0 | 0 | 0 |
| tls-record | 155170 → 149874 | 1286 → 1288 | 64 | 8416 | 0 |
| wake | 5001 → 5172 | 104 → 106 | 0 | 0 | 0 |
| ws-message | 320386 → 322168 | 104 → 106 | 34 | 262308 | 0 |

## Where the counts grew

Function deltas below join the archived map against
`5bcd3bed:perf/baseline/costgate-functions.json` on operation, metric and
symbol. These are gross increases, not a sum of net changes: inlining and
moving code between symbols affect attribution. File and line are for
`5bcd3bed` unless stated otherwise.

| Operations | Growing site | Interpretation |
| --- | --- | --- |
| H1 first, including body | `Limit::timer` (`crates/ritsu/src/time/limit.rs:104`, +2,576 / +3,296 instructions); `Monotonic::new` (`crates/ritsu/src/time.rs:68`, +3,552 / +4,736 attributed) | Clock work moved among callees; not all of this is new work. Even the buffered fixture goes through timeout wrappers (`Transport::fill`, `crates/ritsu-http/src/transport.rs:179`). |
| H1 reuse, including body | Same sites, +1,130 / +1,850 at `Limit::timer`; `Timer::remove` (`crates/ritsu/src/io/time.rs:310`), +1,173 / +1,557 attributed | All six H1 cells add 256 bytes with unchanged allocation count (16 bytes per operation). The allocation counters have no function attribution; profile `ServerConnection::run_staged` (`crates/ritsu-http/src/server.rs:1031`) and its boxed waits under the new fixture before assigning those bytes. |
| TLS record | `Sending::drop`, `Shared::{sending,poll_parts}` (`crates/ritsu-tls/src/stream.rs:158,355,456`): +2,832, +768 and +1,712 instructions | Net instructions went **down** by 5,296; the denied +2 RMWs also occur in the executor wait below. The fixture uses an in-memory transport; it does not prove a socket or crypto regression. |
| WS message | `Timer::remove` (+1,152), `Frames::load` (`crates/ritsu-ws/src/outgoing.rs:363`, +976), `Limit::timer` (+624); flush turn (`crates/ritsu-ws/src/connection.rs:268`, +80 in `flush`) | About +0.56% net instructions; no new allocation or system call. A future change to the flush bound is outside this comparison. |
| Echo, broadcast, channel, H2, join, lock, notify, select, semaphore; also first H1, TLS and WS | `Queue::wait` (`crates/ritsu/src/executor.rs:91` in the merged rehearsal), +2 RMWs at the new specialized symbol in each | The fixed `+2` is visible across unrelated workloads, including H2 whose instructions fell by 29; do not charge it to HTTP/2 frame handling. Leave common executor accounting to the owner. |
| Spawn, wake | `LocalQueue::run_until_with_spin_budget` (`crates/ritsu/src/executor.rs:573`), +2,403 / +995; the spawn specialization also moves work into `spawn_local` | Net +872 / +171 instructions and +2 RMWs. Leave the executor path to the owner. |
| Timeout, timer arm, cancel, fire | `Limit::timer` +720 in timeout; timer `poll` (`crates/ritsu/src/io/time.rs:331`), +176 in arm; `Timer::remove` +720 in cancel and +576 in fire | Different inlining as well as changed timer attendance; cancel passes. Repeat under the fixed-clock build. |
| File read | `Queue::wait` +1,341, `Alarm::update` (`crates/ritsu/src/core/sys/alarm.rs:30`) +1,232 instructions | Only row with a system-call increase (+1); leave the asynchronous file/park path to the owner. |

For static source evidence, run `python3 scripts/ir-debug.py --manifest-path
perf/connmem/Cargo.toml --bin cost-work --no-default-features --features
cost-counts,cost-gate --toolchain stable --json` with the file and line ranges
above. The local release build resolved `Limit::timer` and `Monotonic::new`;
the TLS and WebSocket ranges also show inlined coverage. Static IR does not
supply executed Linux instruction counts, and callgrind's symbol map alone
cannot assign a change to a single source statement.

The focused public changes avoid reentering an already materialized timer
or creating one for `timeout_at(None, _)` under `test-clock`, and compute a
WebSocket output slice only when a new turn is needed. Absolute deadlines
still capture the test clock before polling the operation; output scheduling
and close deadlines are unchanged. Main `6ccab513` subsequently brought the
bounded flush, its empty-queue fast exit (`8d8d4237`), and main's independently
qualified HTTP byte and x86 spawn reference rows. No limit or reference row
was set by this rehearsal. A TLS inlining trial showed no change
in cost sites for `sending` in a paired local release IR build; `poll_parts`
had no out-of-line body in that build. The hint was dropped: the new Linux
fixture still owes the TLS count, and there is no demonstrated TLS-specific
repair for the shared +2 RMWs. The public rehearsal still needs a separate
alarm port and replay before claiming prototype sleep-floor parity.
