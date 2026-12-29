# Blocking jobs and file ownership

| Property | Production functions | Evidence at entry | Consequence if wrong |
| --- | --- | --- | --- |
| Cancelling a waiter cannot release a submitted buffer. A terminal receipt takes its own loan once. | `Operation::drop`, `Request::execute`, `Flight::finish`, `defer`, `reap_window` | Gate, slot claims and routing proved separately. Disconnect and receipt loop source checked; late receipts tested. | Reuse another client's storage during a write or read |
| Shutdown drains or reports loss without freeing a live loan | `Pool::drain`, `Driver::shutdown`, `recover_slots`, `reap_window`, `retire_prefix` | Prefix withdrawal, single marker and retirement proved. Worker exits tested. Kernel witness assumed. | Corrupt data after shutdown or report success too early |
| One execution and one settlement per accepted job | `Pool::submit`, `submit_wait`, `pack`, `Elastic::run`, `serve` | Channel and reply steps proved with supplied outcomes, panic and cancellation tested. | Duplicate a side effect or strand a caller |
| Bounded admission and worker growth; no last-worker exit with work queued | `Elastic::admit`, `start`, `limit`, `serve`, `Pool::new` | Individual policies proved, timeout race tested. Permit conservation across pools assumed. | Exhaust threads or stop a class of clients indefinitely |

## Recovery after disconnection

[The production loops](../crates/ritsu/src/uring/recovery_steps.rs) remove only the reply from each occupied slot. `abandoned` in [the proof root](../crates/ritsu/proofs/recovery_window.rs) composes that pass with an arbitrary window of late receipts. For every slot, either its original descriptor and storage are still frozen together, or the window had a matching full tag at that index or an armed, successful drain. Data receipts after a marker still win before the drain sweep. Only the remaining occupied slots count as retired by drain. A duplicate cannot take an empty slot. An empty window without a witness leaves every loan intact. This proves slot ownership, not a count of callback side effects.

The iterator contract records exactly the tags and successful marker it yields, starting empty. Its production adapter calls `next`; the kernel must supply truthful single-shot receipts. `ring-prefix-cuts.py` checks the adapter, callback wiring, marker arming and handoff text. The production controls in `scripts/blocking-control.sh` clear a loan at disconnect, truncate a tag and retire without confirmation. The existing [gate and typed rights proofs](uring.md#disconnection-after-a-typed-claim) are separate. The lock-free gate, actual descriptor close, callback effects, kernel access and eventual retirement are not one verified execution. Missing witnesses can retain memory forever.

## Scope

The prototype calls `base::blocking::spawn` in `scope.rs`; there is no second pool. A fixed pool closes admission and finishes accepted work. The process-wide pools survive runtime shutdown, not process exit. The shared worker limit is a growth bound: lowering it can leave existing workers above the new limit until they see an empty queue. It is not a hard immediate cap. A permit covers a queued job, not a running job. A failed first start refuses admission.

Check the locked transitions and the owner loops on production code, not the operating system. A FIFO rank can decrease only with service. Assume successful allocation, functioning locks and condition variables, scheduling of started threads, terminating jobs or caught unwinds, terminating callbacks, and accurate syscall counts and final kernel witnesses. No clock deadline proves quiescence. See [ring recovery](uring.md#loss-and-recovery) and [trusted boundaries](tcb.md).
