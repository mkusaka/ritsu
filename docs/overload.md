# Overload and recovery

Protocol fixed before rehearsal. This measures overload of a service with an
outstanding-work limit, not the maximum packet rate of the scheduler. No
replacement decision depends on these numbers.

One round per free job (two physical cores x64, four arm64), three rounds
on the large host. Rotate new, present, Tokio left one place each round.
Use one server worker on two cores and two on four. Use separate physical
cores for server and open-loop client, excluding SMT siblings. One process
per arm and round, same process through recovery and cleanup. Eight slots per
worker: new runtime task limit, present per-worker capacity, or Tokio owned
semaphore permit held through completion. A common blocking accept loop
submits one task per connection. B means no slot: one planned request refused
at admission, not a failed TCP connect. A admits one byte of request and a
50 ms asynchronous backend delay before reply. Separate connection, admission
and request errors by stage, exception and errno. There is no retry.

* First offer twice the delay-only ceiling (320/s per worker) for five seconds.
  Require busy replies and at least two successes/s. Capacity C is successful
  requests per second in this cohort, rounded. Drain and settle one second.
* At each of 1.2, 2 and 10 C, schedule 10 s at floor(C/2), 20 s high,
  immediately 20 s at floor(C/2). Never wait for responses to issue arrivals.
  Assign replies by scheduled start; nearest-rank p99 and p99.9 in ms from
  that instant through successful response. Report errors separately. Recovery
  is the end of the first two consecutive nonempty one-second post-load
  windows whose p99 is at most pre-load p99; null means not observed in 20 s.
* Void the factor if calibration or any component misses planned outcomes,
  client CPU reaches 90% of one CPU, p99 launch lag exceeds 5 ms, any launch
  lags over 100 ms or a generic OS error suggests local resource exhaustion.
  Two-second client timeout. Do not discard poor server outcomes as outliers.
* Finally send incomplete bodies for 10 s at C rounded down to even. Alternate
  leaving after byte one (EOF cancels a timer) and waiting for a 25 ms server
  deadline (cancels a pending read). Require exactly half each and a valid
  generator. Two seconds after drain compare with warmed post-calibration idle:
  exact task, place, source, timer and descriptor counts; RSS no more than
  1024 KiB above baseline for allocator retention. Linux VmHWM is cumulative
  peak, VmRSS sampled after each recovery and after storm, both KiB. New uses
  driver inventory. Present counts outstanding tasks as places; Tokio counts
  alive tasks and used permits. Both use application socket and sleep lifetime
  gauges, not private driver registrations. All arms also report those gauges.
