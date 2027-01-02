# Attribution before the next replacement candidate

The subject is `b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf`,
not the adopted runtime. The [rehearsal at `a7e91fa6`](https://github.com/mkusaka/ritsu/blob/7ab50476e19b120296b691f1575aacf82066aa0c2ec052111dbe13f0cd950161/docs/task-core-stage2-rehearsal.md)
sets the questions, not the outcomes for this subject. Use official Rust
1.101.0 on free hosted Linux with physically separate server/client CPU
sets. Publish raw receipts, arm order and failures. No diagnostic changes
production code or judges a replacement condition.

## What the other branches already change

These are source-level exclusions, not measurements of the fresh, tail, or
upload cells on this subject.

| Fixed trial | Work it removes | Work it does not establish |
| --- | --- | --- |
| [Burstgap portable changes](https://github.com/mkusaka/ritsu/blob/1916a8d8/docs/tokio-burst-gap.md#portable-changes-under-test) | One home Arc increment/decrement for same-runtime scheduling; a repeat lookup on an already registered source; a separate initial readiness load on a successful clear; a duplicate single-park sleeper clear; some speculative empty pops. | Initial accept/spawn/registration and retirement stay; a foreign wake still clones, and a real readiness edge still has to be matched and delivered. The empty hint cannot certify sleep. Nothing here establishes fewer upload data calls or removes time behind a long computing poll. |
| [Sleepfloor repaired protocol](https://github.com/mkusaka/ritsu/blob/a7f9cd76/docs/sleep-parts.md#who-owes-help) | Avoids coupling timer coverage to lookout attendance, covers new foreign minima, offers remaining work before a potentially blocking callback, and avoids scans or cancel locks under stated coverage/detachment conditions. The portable trial keeps timerfd. | The offer helps only eligible work that can be seen and serviced by a free peer; it does not preempt an executing poll, shorten host scheduling delay, or remove TCP/readiness work. The actual busy-tail path has to use the offer before claiming a saving. |

The burstgap trial that delayed rings saved 0.18% CPU, below its repeat
spread, and does not justify weakening the offer schedule. The older
[sleepfloor combined trial](https://github.com/mkusaka/ritsu/blob/35311290/docs/sleep-floor.md#six-host-results)
saved serial sleep calls but missed concurrent sleep and echo limits. Neither
result measures this subject's fresh or busy-tail cells.

## Repair hypotheses, in order of the measured headroom at rehearsal

1. **Tail: deliver the socket notification before the competing turn can
   delay it.** Only pursue if the slow requests show a non-host dispatch or
   queue interval that the existing pre-callback offer does not cover. The
   old p99.9 would need a 69% reduction to reach 1.10× present; that is the
   size of the miss, not the expected saving of a change. Preserve
   [offer-before-callback, the sleeper recheck and the lone blocked-turn schedule](core-park-proof.md#one-task-behind-a-blocked-turn);
   never consume a kernel bell owed to another waiter or hold the event
   role across an arbitrary callback.
2. **Fresh: remove work on the common setup/teardown path, not the protocol
   handler.** Prefer the measured dominant excess in task admission/retire
   or first registration, once a one-change control identifies it. A 1.10–1.20×
   ratio leaves 9–17% candidate CPU to recover for parity, an upper bound if
   all excess is removable. Keep stale-waker and single-retirement ownership
   and drop before unlisting; if it is registration, preserve
   [generation, ticket and fresh-read evidence](core-readiness-proof.md).
3. **Upload: keep a productive large read loop running while it has budget.**
   Only if returned-byte/call sizes and a separate window control show
   repeated early yields, reconsider when a short read ends the turn.
   [Earlier bulk probes](task-core-prototype.md#short-reads-of-a-bulk-upload)
   saw this pattern on another revision; the saved time here is unknown.
   Keep bounded cooperative turns, exclude urgent/EOF and nonstream cases
   from the short-read inference, and keep the observed-empty rule and
   [marked fresh syscall](core-readiness-proof.md#fresh-read-evidence).

## Rules fixed before running

- **Tail:** two x86-64 hosts, two logical server workers, 64 persistent 64-byte
  exchanges at 20,000 singles/s, and the existing computing task. Use five
  10 s rounds, separate fresh processes and an `@again` label for each of
  present, Tokio and the candidate. Require checked replies, 100,000 latency
  samples and client launch p99 ≤100 µs. Compare the host median of the two
  equally weighted labels against each control and report each binary's
  high/low duplicate ratio. Do not explain a ratio of the same size as that
  spread. Separate traces join the slowest 0.1% by frame ID, not by matching
  separate percentiles. Require 99.5% joins overall and 99% of the tail band,
  physical separation, unchanged server threads, complete kernel edges and
  replies. Report marked-vs-native p99.9 and do not transfer time attribution
  to an untraced regression if it changes by over 15%. Measure actual
  computing-turn overlap separately from waiting to run; when an event or
  task is not identified, report the remaining interval unassigned.
- **Protocols:** ARM64 fresh HTTP/1.1, HTTPS, WebSocket and cleartext HTTP/2
  at the same 500/s load and 16 lanes; closed 1 MiB uploads for x86-64 HTTPS
  and ARM64 HTTP/1.1, HTTPS and WebSocket. Start fresh processes, rotate the
  same three binaries and their duplicates. Keep all payload, request-id,
  close and server-count checks. Keep the 90% client CPU and 100 µs launch
  limits. Snapshot performance counters and outstanding or cumulative Rust
  heap only for the server; require complete counter coverage and report
  unsupported hardware or separate sampling overhead as such. Trace socket
  calls and returned bytes separately, not syscall time as native CPU. Require
  the captured TCP payload count to cover every checked application byte;
  count unsuccessful attempts but give them zero bytes. For CPU-clock samples,
  assign only a recognizable frame to a phase; `read` means any read, not
  necessarily the first. The remainder and absent per-task wake or migration
  events are unknown. Linux CPU migrations count threads, not tasks.
- **One-change controls:** keep the lifecycle and payload identical when
  changing worker count; this switches off inter-worker movement, but also
  changes runnable placement. A persistent connection with the same request
  is a control for the combined setup/teardown cost, not a way to split it
  into separate ingredients. A phase only gets a causal attribution if a
  separate intervention changes that phase and the outcome beyond duplicate
  spread. Distinguish thread-level attribution from per-task migration and
  do not report unavailable events as zero.
