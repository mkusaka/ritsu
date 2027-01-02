# Candidate 3: public sleep-floor port

The public rehearsal ports the shared event-queue arm of `39c8cbef`. The
follow-up through `a7f2c7c1` carries tests, diagnostic tooling and rejected
trials, not a different runtime. No code from the rejected burst-gap package
is part of the port. Both candidate branches take the shared attendance
repair from `475e3e17`: publish lookout callback entry, then recheck service
when a worker gives up the event role or the search claim before it calls
user code. The acceptance criteria remain at most 2.7 calls per
1 ms serial sleep and 6.8 per HTTP request in the existing Linux count
windows, and the blocked-lookout audit regression must pass without losing
socket seats. No native call-count result transfers across the two builds.

| Source in `crates/ritsu*/src` | Relationship and review cut |
| --- | --- |
| `runtime/alarm_look.rs`, `runtime/self_wait.rs` | Verbatim selected state and ownership logic in the same files under `ritsu/src/core` on the public branch; its prototype includes them. The standalone candidate retains the original paths and the prototype-specific self-wait tests remain there. |
| `timers.rs`, `timers/queue.rs`, `timers/detach.rs`, `timers/deadline.rs` | The public branch uses the same timer store, credited detach and 32-entry prefix for both crates. The published-minimum cancellation shortcut is enabled for the public arm and for the prototype replacement feature, not the prototype controls. |
| `task.rs` | The two crates in the public branch share the task file. A native poll owns its exact waker identity until after the caught poll returns. Non-replacement prototype controls use an empty guard. |
| `runtime/lookout.rs` | The public gate uses the selected enrollment and due-loop protocol. Unlike the prototype it has no split-queue sweep or parked-owner mask. It clears committed lookout waits before delivery and keeps the next alarm covered even if an earlier callback blocks. |
| `driver.rs` | The public driver keeps its shared-only event wait. Only the adaptive worker driver attaches a lookout; single-thread and foreign drivers keep their own alarm route. The event wait hands back the next deadline under the gate; callback delivery follows unlock. Linux local waits with no deadline skip only the timerfd alarm check. |
| `runtime.rs`, `duty.rs` | The public façade retains admission, diagnostics, pinned-task and teardown adapters. Its shared path performs the selected post-poll checked wait, immediate outside/foreign offers, and the same patrol interval. There is no prototype split-queue sleep path. |
| `sys/epoll.rs`, `sys/kqueue.rs`, `sys/model.rs` | The public Linux driver uses its existing single epoll/timerfd pair, not the prototype's split/owned descriptors. Non-Linux and modeled waits keep their own clock adapters. |
| `io.rs`, `io/driver.rs`, `core/source.rs`, `core/readiness.rs` | TCP admission still precedes registration. `Keep` shares the registration, which releases the per-client seat once, after its last owner. The seat starts in the unused inline write slot and moves to the promoted write row. Closing the descriptor precedes releasing its registration, including registration failure. This is separate from timer cover. |

The [public native regression](../crates/ritsu/tests/alarm_coverage.rs) passed
on macOS. Restoring the earlier `covers` predicate failed that same test
(exit 101, pending deadline), after which the repaired text was restored.
The [prototype fixture](../crates/ritsu-core-proto/tests/lookout.rs), the
bounded timer-store controls and the accepted-seat source link cover
separate obligations. They do not establish Linux timing, scheduler
fairness, or proof of callback termination. The linked Rust alarm and
self-wait adapters still have proof gaps; the separately checked models
are not end-to-end proofs of those adapters.

Replay `bash scripts/check.sh counts` on the exact public port before
making a syscall claim. The selected prototype recorded 2.108 / 2.104
calls per sleep and 4.262 / 4.184 per HTTP request (x86-64 / ARM64);
the previous public counts were 4.096 and 7.188 respectively on its
Linux count job. See the [cost readout](candidate-3-public-costs.md) for
unresolved limits. This is not a freeze or a replacement decision.
