# New core: readiness and waiter obligations

The [Verus root](../crates/ritsu-core-proto/proofs/readiness.rs) checks
[production readiness steps](../crates/ritsu-core-proto/src/readiness.rs),
not the whole socket operation. In particular, a nonempty row is not evidence
that the right task will wake. The table separates proof from bounded Loom
schedules, native tests and assumptions.

| Property | Production functions | Evidence and open boundary | What a peer could gain if it fails |
| --- | --- | --- | --- |
| No lost readiness after a failed attempt: retry or a covering wake, including replacement, cancellation and migration | `Readiness::{may_try,nothing_left,wait,wait_alone,edge,leave}`, `Io::{attempt,place_after,poll_registered}`, `Operation::poll` | Proved: SC word and lock invariant for row counts. `readiness_check` exercises production steps. Open: connect clear history, retry loop and current waker across places. | Leave a request asleep with data queued. |
| A short transfer cannot hide a terminal event | `Seen::trusts_short`, `is_short`, `split::{poll_read,poll_write,read_append}` | Tested on sockets and halves. Open: syscall and stream preconditions. | Delay EOF or strand a partial transfer. |
| A stale ticket cannot remove or replace another waiter; both rows refine numbered sequences through promotion | `Table::{lines,put,put_alone,remove,take_all}`, `Registration::drop`, `Operation::leave` | Tested by `a_table_is_two_plain_rows` and `an_old_number_never_names_a_later_waiter`. Open: concrete storage, freshness and table identity. | Cancel an unrelated wait or divert a wake. |
| A stale key cannot wake, read for or remove a replacement source | `Driver::{add_with_limit,look,remove_with}`, `Io::unregister` | Generation boundary tested. Open: key reuse, slab ownership and lookup through delivery. | Interfere with another connection after slot reuse. |
| Refusal or driver close wakes every live waiter on both sides | `Io::enter`, `Driver::close`, `Readiness::{set,edge}`, `Woken::wake` | Tested by `a_waker_that_panics_at_a_refused_source_harms_nobody_else` and `sockets_outlive_their_runtimes`. Open: both batches and deferred delivery. | Keep tasks and their resources alive after failure. |
| At most one call per registration, never under a lock | `Readiness::{edge,wait,wait_alone,leave}`, `Table::take_all`, `Woken::wake` | Proved: settled counts at explicit unlock. Tested: order, replacement and panicking drop. Open: individual callback ownership and lock scope. | Amplify wakes or block the driver by reentry. |
