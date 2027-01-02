# Attribution before the next replacement candidate

The subject is `b49c2505e3b73a00d25816e8ffacad0a710bc2443da721872b8570204b2458bf`,
not the adopted runtime. The [rehearsal at `a7e91fa6`](https://github.com/mkusaka/ritsu/blob/7ab50476e19b120296b691f1575aacf82066aa0c2ec052111dbe13f0cd950161/docs/task-core-stage2-rehearsal.md)
sets the questions, not the outcomes for this subject. Use official Rust
1.101.0 on free hosted Linux with physically separate server/client CPU
sets. Publish raw receipts, arm order and failures. No diagnostic changes
production code or judges a replacement condition.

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
