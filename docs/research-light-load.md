# What still costs a small ARM64 reply?

**No new prototype. Keep present Ritsu.** On the isolated path the shared
prototype trades five of the present core's locks and a receive for more
atomic bookkeeping. Against Tokio it saves no syscall and still writes the
sleep mask three times. That is not evidence that changing atomic ordering
will close the gap. The sharded experiment already removed almost every
single enqueue and most inspections; it still missed CPU parity and hurt
blocked-worker p99. It is a different driver, not a faster build of this tree.

## One reply, not a timing

[Server](../perf/baseline/src/bin/server.rs) at `43226a12`, Linux AArch64,
two workers, 5,000 singles/s, 64 **or** 1,000 established sockets. Same path
at either width: one readable edge from wait to next blocking wait, one full
64-byte read, writable, then no more data. Warm capacities, no contention,
retry, yield, other edge, periodic maintenance or helper turn. Peer asleep;
in P it holds the watch with a limit, not resting. Count successful RMWs
including mutexes, not failed CAS probes, loads or stores. This is a ledger
of the named synchronization paths, not whole-process hardware totals.

| Per reply | Present R | Shared `proto-lazy` P | Tokio 1.55.0 multi T |
|---|---:|---:|---:|
| RMW relaxed / acquire / release / AcqRel / SeqCst | 3 / 16 / 19 / 5 / 0 | 3 / 9 / 12 / 0 / 15 | 1 / 7 / 7 / 6 / 5 |
| Total; explicit fences (SC / other) | 43; 1 / 0 | 39; 0 / 0 | 26; 0 / 0 |
| Mutex acquisitions | 14 | 9 | 7 |
| Wait + read + send + EAGAIN reads | 1+1+1+2 | 1+1+1+1 | 1+1+1+1 |
| Task wakes / event returns / peer calls / allocations | 1 / 1 / 0 / 0 | 1 / 1 / 0 / 0 | 1 / 1 / 0 / 0 |
| Distinct RMW words / upper bound on 64-byte lines written by them | 10 / 10 | 12 / 10 | 8 / 7 |

One acquire CAS and release swap per uncontended Linux mutex. Count one
line per naturally aligned word unless offsets prove sharing. No assumption
that an allocation starts a line. Excludes ordinary stores (including frame,
stack and queue slots); exact distinct dirty lines and cache transfers need
addresses and a trace, not a sum of store instructions.

- **R**: [Signal and ready queue](../crates/ritsu/src/executor.rs) lock
  3 (wake, begin, pending) and 4 times (enqueue, resume, empty, recheck
  after consuming the local notification). [Edge](../crates/ritsu/src/io/edge.rs)
  locks 5 times (detach, repoll, drop, listen, poll), plus the poll-listener
  and [descriptor table](../crates/ritsu/src/io/linux.rs) locks. Two weak
  upgrades (interest, queue), three signal clones (enqueue and two polls),
  five releases. [Token](../crates/ritsu/src/io/parker.rs) resume, notify,
  clear and successful prepare plus [looks](../crates/ritsu/src/io/worker.rs)
  increment; `Rest::disturb` fences even when not resting. Five distinct
  locks, three counts, token and looks. [Subscribe then retry](../crates/ritsu/src/io/readiness.rs)
  costs the second miss. No socket re-registration or mandatory futex here.
- **P**: [worker](../crates/ritsu-core-proto/src/runtime.rs) locks 5 times
  (post-wait check, publish, pop, empty pop, sleep check), plus sources,
  alarm and two waiter locks. Three clone/drop pairs: home, poll waker,
  stored waker. SC: [wake/begin/pause](../crates/ritsu-core-proto/src/task/rights.rs)
  3, [edge/no-waiter/clear/waiter](../crates/ritsu-core-proto/src/readiness.rs)
  4, [park cycle](../crates/ritsu-core-proto/src/duty.rs) 8: role claim,
  park/take token, set/clear deep, arm/stay-awake/leave asleep mask.
  Four locks, two counts, task and readiness words, token and three
  [marks](../crates/ritsu-core-proto/src/marks.rs) at +0x80/88/b8 on one
  line. A second clear is not another dirty line.
- **T**: [ScheduledIo](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/io/scheduled_io.rs)
  locks twice; readiness and waiter mutex share +0x10/18 in an aligned
  object. Driver once, [timer](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/time/mod.rs)
  twice, [idle list](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/idle.rs)
  twice. SC park/reset and unpark/search/park accounting. AcqRel readiness
  set/clear and [task](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/task/state.rs)
  notify, wake-reference drop, running, idle; one relaxed waker clone.
  Four locks plus readiness, task, idle and parker words.

**Disassembly check.** Stable 1.101.0, AArch64 GNU/Linux target, Zig cc
cross-linker. Build twice with `RUSTFLAGS="-C target-feature=$features"`
for `+lse` and `-lse,-outline-atomics` (rustc warns the latter switch is
unstable): `cargo +stable build --locked --release --target aarch64-unknown-linux-gnu --manifest-path perf/baseline/Cargo.toml --bin server --features proto-lazy`.
Use `llvm-objdump -Cdr --no-show-raw-insn` on each runtime rlib, following
only the branches above. R `Poller::serve` +94/a0/a8 hex: `swpalb`,
`ldaddal`, `dmb ish`; P `Duty::park` +94/e4/114/148: `casalb`, `swpalb`,
`ldclral`, `casal`; T `ScheduledIo::wake` +38/1f0: `casa`, `swpl`.
Non-LSE T +34/3c and +1f0/1f4: `ldaxr/stxr`, `ldxr/stlxr`; P +b4/c0:
`ldaxrb/stlxrb`. Thus one LSE instruction or at least two exclusive
instructions per successful RMW, retries extra. Both N1 and V3 support
LSE; neither build identifies CI's actual outlined dispatch. SC and AcqRel
can both use `al`; source determines the column. Last-reference `dmb ishld`
branches don't execute here.

**Counter check, not Linux rates.** Native arm64, same release server with
`--features proto-lazy,proto-counters`, `server proto 2 64 plain`. Warm one
round per socket, difference stdin `counts` snapshots over 10,000 checked
round-robin echoes, one outstanding, offered every 200 µs. Per reply:

| Sockets | polls | worker locks / contended | source locks | wake_event / spare / look | migrations |
|---|---:|---:|---:|---:|---:|
| 64 | 1 | 8.8712 / .0003 | 2 | 2 / .1318 / .1902 | .4810 |
| 1,000 | 1 | 8.8936 / .0008 | 1.9998 | 1.9996 / .1281 / .2029 | .4846 |

Two batches per poll, not one: never multiply a static event path by the
reply count without checking. These are kqueue returns, not Linux context
switches. [Earlier Linux counts](task-core-idle.md#what-the-order-costs)
found ≤.005 sleeper calls on singles; don't transfer the Mac wake mix.

## Which work can disappear?

Tokio's [current-thread local queue](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/current_thread/mod.rs)
needs no peer; **not** the comparison arm. A [local LIFO slot](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/worker.rs#L1374)
avoids FIFO traffic and first-fill notification; one [driver winner](https://github.com/tokio-rs/tokio/blob/5fb19a83dcd29e63fbd1c185c3a478607b67bd67/tokio/src/runtime/scheduler/multi_thread/park.rs#L132)
waits while a peer can stay parked. [Go netpoll](https://github.com/golang/go/blob/96d8ff00c2d6/src/runtime/netpoll.go#L494)
uses a CAS slot per direction and links ready goroutines into a list, not
arbitrary cloned Rust wakers. [Chromium](https://github.com/chromium/chromium/blob/d15e666b76a19f3fa39ca97ff335910dcb0d4bb9/base/task/sequence_manager/work_deduplicator.cc#L29)
marks pending work and rechecks after searching, suppressing redundant pump
calls. [PostgreSQL](https://github.com/postgres/postgres/blob/3ad2af9495aa1e3ef924a23e0b5cd947e884d85c/src/backend/storage/ipc/latch.c#L290)
keeps barriers but skips signalling an already-set latch or non-sleeper.
Neither saves a peer call when there is none, nor replaces blocked-owner
service. No steady allocation or successful data syscall to remove.

## Decision 0291

**2026-12-30 — Reject another singleton wake shortcut for ARM64.**
This refines [the stopped-callback decision](decisions.md#decisions) with
counts and the blocked-worker result. Ranked by plausible saving, not additive:

1. **Skip singleton publication and slow empty looks: no.** On the
   [sharded trial](https://github.com/mkusaka/ritsu/blob/9e8e53df/docs/direct-handoff.md),
   6.0055 → 4.9769 worker locks and .2313 → .0434 scans/reply at 64.
   High risk: less evidence of a stalled peer. Confirmation ARM CPU/control
   .9887/.9568 at 64/1,000, CPU/Tokio 1.123/1.071, CPU/present .988/.947;
   blocked p99 51.8 → 57.6 µs (x64 95.5 → 139.1). Duplicate and checks
   failed: descriptive, not a win. [No helpers](https://github.com/mkusaka/ritsu/blob/1d907354/docs/price-of-help.md)
   can strand work; a private slot also failed the stopped-callback replay.
2. **Replace the waiter table with a slot: no.** At most two lock pairs
   on this path before paying for slot ownership. A foreign waker can
   block; keeping it alive across racing delivery, cancellation and multiple
   waiters needs a new protocol. No saving over T's two waiter locks shown.
3. **Elide the duplicate mask clear: no.** One SC RMW, zero distinct
   lines saved. `leave` also covers non-event departures. Splitting the
   [proved paths](task-core-idle.md) for one operation lacks a CPU case.

## What would change the answer?

No dispatch for this docs-only branch. To refute the first rejection use
**only** the existing sharded repeat below, not this shared tree (no
independent all-blocked rescue). Fixed before any new timing: stable 1.101.0,
500 ms warmup, eight rotated rounds, ~165 min per host, cap 180, checks
separate. Follow the [paired rules](https://github.com/mkusaka/ritsu/blob/9e8e53df/docs/direct-handoff.md#decision-fixed-before-ci):
≥3 valid equal-load pairs per host, launch lag p99 ≤100 µs, duplicate within
3% on every host, checks pass or inconclusive. Median paired ratios per
host then across hosts, architectures separate. Predict >3% CPU saving on
**both** singles on each architecture. Require no worse p99, idle increase
≤0.1 ms/s, lone-child p99 ≤1 ms, socket/timer maxima ≤20 ms all blocked,
and [better-reference parity](task-core.md#conditions-for-replacing-the-present-core)
within 3% including bursts. A screen cannot authorize replacement.

```sh
for runner in ubuntu-24.04 ubuntu-24.04-arm; do
  gh workflow run prototype.yml --ref exp/direct-handoff-2 -f runner="$runner" -f groups='["lookout"]' -f only='.*' \
    -f runtimes=ritsu,tokio,proto-lazy+d65a1fdb,proto-lazy+d65a1fdb@h32,proto-lazy+c88214fe,proto-lazy+a52aaa0b,proto-lazy \
    -f traffic_control=proto-lazy+0a580979 -f workers=2 -f hosts='[1,2,3]' -f rounds=8 -f window=10000 -f checks=true
done
```

## Result of the repeat

**2026-12-30, at `9e8e53df`: not accepted by the rules above.** Runs
[x64](https://github.com/mkusaka/ritsu/actions/runs/52659064092) and
[ARM64](https://github.com/mkusaka/ritsu/actions/runs/52659068069), three hosts each, eight rounds, checks
passed. CPU/reply ratios, median of the hosts (lowest to highest):

| Cell | x64: control | x64: Tokio | ARM64: control | ARM64: Tokio |
| --- | --- | --- | --- | --- |
| Duplicate, 5k singles, 64 | 0.999 (0.998–1.003) | | 0.983 (0.980–1.004) | |
| Duplicate, 5k singles, 1,000 | 1.002 (0.988–1.009) | | **0.961 (0.938–0.989)** | |
| Handoff and deadlines, 5k singles, 64 | 0.895 (0.865–0.909) | **1.041** (1.038–1.063) | 0.941 (0.893–0.978) | **1.127** (1.050–1.141) |
| Handoff and deadlines, 5k singles, 1,000 | 0.901 (0.897–0.924) | 1.019 (1.017–1.053) | 0.913 (0.912–0.924) | 1.050 (1.037–1.085) |
| No helper, 5k singles, 64 | 0.849 (0.832–0.874) | | 0.907 (0.834–0.927) | |
| Deadlines only, 5k singles, 64 | 0.997 (0.983–1.004) | | 0.940 (0.923–1.028) | |

- On x64 the duplicate is valid and the handoff saves about 10%, but parity fails: 4.1%
  over Tokio for 64 connections and 8.0% over the present core for `even-paced`.
- ARM64 is inconclusive, because the duplicate left 3%. No verdict from its other numbers.
- Deadlines without the handoff save nothing on x64 and cost 4% to 6% at 20k singles.
- With a blocked worker p99 is 1.12 times the control on x64; the present core and Tokio are
  about 160 times the control there, as neither helps a blocked worker.
- Even without helpers x64 is at about 0.99 of Tokio. So most of what remains
  above Tokio on x64 pays for that help, not for the queue.
