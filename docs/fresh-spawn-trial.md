# Fresh connection placement (trial only)

This is a diagnostic on the Stage 2 attribution branch, not a replacement
condition. Use the original `b49c2505` runtime as control. The earlier
[readout](stage2-attribution.md#fresh-connections-on-arm64) counts Linux
thread migrations, not task moves. Its candidate and Tokio accept on an
external blocking thread; that thread cannot poll a runtime child itself.
A comparison that substitutes an asynchronous listener also changes I/O
registration and placement. Do not pool it with that control.

## Deferred local spawn: rejected before timing

`cargo +1.101.0 test --locked -p ritsu-core-proto --test fresh_spawn_schedule`
uses the production lookout state and cadence. After a look finds one sleeper
and no work to help, it can schedule its next sample 10 ms later. The owner
begins a poll just after that observation, publishes two children and waits
synchronously; no next poll, alarm or readiness edge arrives. A visible offer
and the sleeper's earlier recheck are not a notification. Even the first look
misses 3 ms, and its changed turn can require a second look (~11 ms in the
model). The ordinary second local spawn instead calls a sleeper immediately.
This is a counterexample to using the existing adaptive lookout for the
unconditional deferral, not a benchmark or an OS latency proof. Do not build
a timed arm without an independently armed, bounded help path.

## First pilot and retry

[Run 53278620808](https://github.com/mkusaka/ritsu/actions/runs/53278620808)
completed on two Ubicloud Neoverse-N1 hosts. Current and awake-home both
passed 200 blocked turns on each host with zero loss (1.981–2.004 ms p99).
All 112 native windows missed the unchanged 100 µs launch check, so no
CPU or latency balance from those windows is admissible. The hardware
placement probe did work: in these invalid H1 windows the candidate's
worker-affinity intervention reduced Linux migration counts from
1.95–1.98 to 0.017–0.024 per connection, with most unpinned moves on
`ritsu-proto-0/1`, not the accepting thread. The unqualified marked
windows show a direct acceptor wake and a switch-in to the first poll TID
for 988–1,000 of 1,000 H1 connections per candidate/awake-home capture.
Only 13–23 first polls per capture used the acceptor's CPU, despite both
CPU slots being available to the process. That observes who started the
work in this fixture, not a CPU saving or
proof that every wake was issued for that connection.

The hosted x86-64 controls produced no identity trace in the first run:
bpftrace rejected two `END` probes. The retry uses one `END`, clearing the
trace-local identity map before printing the end marker. Do not infer a
process name or modify the server/client placement from the failed run.

For the ARM64 retry, the same client CPU sleeps until 150 µs before the
original deadline and then spins until that deadline. Same workload,
threads and CPU limit; the spin is charged to the client's existing 90%
cap. Run both present and Tokio duplicate labels first for each protocol;
if any is invalid, skip that protocol on that host. This is an opt-in
pilot setting, not a retime of the first receipt or a replacement condition.
The retry uses two more ARM64 hosts, four total, with a 60-minute cap.

## Branch overlap

Only the opt-in external home choice touches product code in this trial.
Both lanes touch `crates/ritsu-core-proto/src/runtime.rs`: [burstgap](https://github.com/mkusaka/ritsu/blob/a74f9ceb/docs/tokio-burst-gap.md#portable-changes-under-test)
changes local wake home borrowing and speculative pop; [sleepfloor](https://github.com/mkusaka/ritsu/blob/a7f9cd76/docs/sleep-parts.md#who-owes-help)
changes pre-callback offers and help cadence. Sleepfloor also changes
`driver.rs`, `task.rs`, `runtime/self_wait.rs`, and `timers.rs` for alarm
coverage, while burstgap changes `source/attempt.rs`, `readiness.rs`,
`duty.rs` and `runtime/retirement.rs`. Those paths are adjacent to this
trial's notification and scheduling mechanisms, not changed by choosing
an external home. Neither branch was merged or given work.

## Criteria before timing

- Compare external candidate A/B, present and Tokio A/B, and independent
  `awake` and `pinned` trials in both process orders on two ARM64 hosts.
  Keep each executable's duplicate labels, checked requests, rate (500/s),
  16 lanes, workers (two), affinity budget, 90% client and 100 µs launch
  checks. Compare host-local medians and duplicate ranges, not pooled
  samples. A diagnostic pilot on Ubicloud is exploratory; record the
  provider, affinity, stable 1.101.0 receipt and total machine minutes.
- `awake` samples the existing sleeper bits while choosing the admission
  home; if none is awake, use the same round-robin destination. It must
  still use the ordinary publish/tell/token/recheck path. The sleeper mask
  is a hint and may go stale before publication. Expect fewer acceptor-to-
  sleeping-worker handoffs; only a CPU change beyond the two baseline
  duplicate ranges, with a corresponding handoff change, supports a cause.
- `pinned` pins two workers to different CPUs already in the same server
  set; the acceptor, lookout and controller retain their masks. Verify
  before and after. This should suppress OS worker migrations, not task
  moves. A reduction in migrations without a reduction in CPU is evidence
  against migrations as the main charge. Pinning is not a repair.
- For the local-spawn trial, first check a blocked parent with no next poll,
  one sleeper, and an available free CPU; vary the next observation and
  whether a confirmed long turn gets a call. Reject timing a policy that
  can leave the child behind a stopped turn for over 3 ms. Also keep
  immediate notification when a next poll starts with work left, and keep
  the stale-generation and sleep-recheck behavior unchanged. For tested
  arms use the existing 200-block held probe with zero loss and p99 ≤3 ms.
- For busy-tail process identity use controls only: present and Tokio,
  separate fresh processes, originals and an observer pinned away from the
  server. Retain both physical CPU sets and the existing checked load and
  join rules. Capture `comm` at each kernel switch and associate IDs with
  the actual client, server, tracer and controller. A generic name or an
  exited unmatched TID does not identify a process. Do not change placement
  based solely on TID coincidence in the old capture.
