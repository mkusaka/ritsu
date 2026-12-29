# HTTP/2 server stream proof obligations

The target is one invariant at `Streams::new` and after every legal step,
including refusals and stale commands. A connection error terminates the
history: for example, SETTINGS can update a prefix before failing. A stream
reset does not terminate it. This is **not** yet a proof of `Streams`.

| Property | Production steps | Evidence today; obstacle and next step for open claims | Impact if false |
| --- | --- | --- | --- |
| At most 100 live plus idle entries; live IDs odd, distinct and increasing in admission order | `new`, `process`, `head`, `remove` | `claim` proved; `priority_ids_and_active_bound` tests the table. Open: `swap_remove` destroys physical order. Prove membership below `high` and uniqueness over indices, with idle targets above `high`, through retain, push and removal. | Unbounded state or request aliasing |
| No DATA delivery or command effects on retired streams; at most one dispatch per ID | `receive`, `active`, `find`, `head`, `data`, `close`, `cancel`, `discard_data`, `tick` and keyed calls below | `matches`, `finish` proved; `server_states_and_late_frames` tested. Open: scalar retirement does not relate lookup to membership across fragmented heads. Specify `find` over the live vector and prove only a fresh claim can return Open, including after cancellation between fragments. | Duplicate application effects or cross-request delivery |
| Connection receive total 1 MiB, stream total 65,535; held connection bytes equal sum of live held bytes | `new`, `head`, `data`, `consume`, `grant`, `remove`, `reject` | Credit steps and successful padded round trip proved; discard and replay tested. Open: stream errors charge only the connection and removal releases unread bytes. Prove the sum under deletion, then both branches with held ≤ received. | Memory overcommit or lost credit |
| Send windows conserve grants minus commits and SETTINGS deltas; connection in [0, 2³¹−1], stream in [−(2³¹−1), 2³¹−1] | `new`, `head`, `process`, `writable`, `commit` | `adjust`, `debit` proved; settings order tested. Open: successive settings apply only to locally open entries. Give the inner loop a prefix invariant and compose with validated initial values and commit. | Excess transmission or blocked responses |
| Queued total equals live sum, ≤1 MiB and ≤65,536 per stream | `queue`, `commit`, `remove`, `close` | Commit tests and `history`; open: close can delete the modified entry. Prove equal deltas for both counters and subtract exactly the removed summand. | Bypassed backpressure or underflow |
| Neither GOAWAY boundary increases | `new`, `stop`, `process`, `head` | `lower` proved, refusal tested. Open: two independent fields, one optional. Interpret None as LAST and prove all other writes preserve both cuts. | Inconsistent retry boundary |
| Work respects separate burst and refill budgets | `Rates::new`, `pay`, `process`, `data`, `discard_data`, `reject` | `budget` proved over production charges; separate bursts and fractional refill tested. Open: a frame is not a charge. Trace `process` branches to costs, including probe pings and NoError exceptions. | CPU or control queue exhaustion |
| Retained header storage bounded | `process`, `receive`, `fields::decode` | Continuation tests; open: the 65,536-byte block and 16 continuations do not bound decoded ownership by themselves. Prove append bounds, then compose HPACK table and decoded field limits with the owner's outstanding deliveries. | Retained memory growth |
| No panic, overflow or invalid index; codec output satisfies input contracts | All above plus `control`, `control_sent`, `settings_written`, `written`, `tick` | `Progress::begin`, `record`, `slow` and bucket arithmetic proved; controls and deadlines tested. Open: a control retirement needs a reservation and time subtraction needs ordered timestamps. Track outstanding actions (≤128), bound every timestamp by now and connect frame lengths and setting ranges to codec postconditions. | Connection or worker failure |

## Second pass: induction boundary

Check one state predicate on entry and return, including `Err`. Check history
properties as two-state clauses: admission strictly above the previous high,
no resurrection below it, exact credit and window deltas, and nonincreasing
cuts. A terminal SETTINGS failure can leave a prefix adjusted. The frame API
supplies validated payloads and ordered setting pairs; the field decoder may
return any length or error. Neither boundary may mutate the live table.

## What the rate proof covers

For any bucket of rate `r`, any valid starting table and any sequence of
nondecreasing timestamps in an interval of `d` milliseconds, `budget` proves
`1000 × successful charges ≤ (1000 + d) × r`. The first payment can draw on
a full burst even when the previous timestamp precedes the interval. After
that, the proof keeps the remaining milli-tokens on the left of the inequality.
Failed payments and calls to other buckets can interleave arbitrarily.
`Rates::new` sets peer and local resets to 64 each, ping to 16, settings to 8,
tiny to 4096 and priority to 256. This bounds payments, not CPU time or all
PING frames: a probe after committed DATA can spend tiny credit instead.

Run `python3 scripts/run-proofs.py crates/ritsu-http-proto/proofs/h2_streams.rs`.
The HTTP/2 stream section of `scripts/sync-control.sh` changes production
rules, including undercharging, misrouting and relaxing a deadline, and
requires the corresponding postcondition failure.

## Open composition and assumptions

The joint invariant is open. The root does not include `Streams`: its concrete
decoder and `process` callback cross the HPACK and field validation boundary.
Start with contracts on the live vector lookup and removal, carrying both sums
and ID membership together. Then specify decoder outcomes and connect the
input loop to those contracts, including the early error exits. Neither the
rate history nor the credit round trip proves those call-site preconditions.

`feed` and `open` are test helpers, not extra production transitions. The
[Verus root](../crates/ritsu-http-proto/proofs/h2_streams.rs) checks only
included production functions under their contracts. Trust Rust and standard
collections, successful allocation, monotone milliseconds, unique connection
epochs while commands survive, and owner/application discipline: reserve
output, never replay selected actions, retire each control once and stop on
connection error. Peer input must not be assumed well behaved.
