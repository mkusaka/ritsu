# Recycler identity and lifetime

Run `.tools/verus-x86-linux/verus crates/verus-async/proofs/recycler.rs`
with the configured toolchain, or run `bash scripts/check.sh proofs`.

[The model](../crates/verus-async/proofs/recycler.rs) projects one completed
task in the [local executor](../crates/ritsu/src/executor.rs) through result
consumption, cache admission and a later acquisition. The registry index,
signal allocation, join allocation and logical task generation are separate
identities. The generation is a proof variable. No runtime generation counter
is required.

## Checked properties

- Taking a finished join leaves it taken. A second take cannot produce the
  result. A cached join is empty and cannot yield the previous result.
- Admission requires unique signal and join ownership, at most 256 bytes for
  the join type and fewer than 256 existing entries. The new cache length
  stays within the entry limit.
- A retained waker, queued signal or still-live sender prevents immediate admission.
  Even at the same registry index the next task uses distinct allocations.
  The old signal therefore fails the owner's pointer identity check. Fresh
  ghost names increase along the projected sequence so exclusion of a stale
  name is preserved by later acquisitions.
- A final miss releases one owner reference to each allocation. Remaining aliases
  retain their references. On a hit the signal can be reused after a second
  uniqueness check. An incompatible result type releases the unique old
  join and uses a fresh empty one. A failed signal check replaces both.

## Trust boundary

The proof assumes that the owner calls release only after taking the result,
that cached entries stay private to the same executor, and that Rust's
`Arc::get_mut`, `Rc::get_mut`, downcast and destruction contracts hold.
Reference counts abstract every alias blocking exclusive access, including
weak references. Zero remaining references describes the model's lifetime
boundary. It does not prove allocator behavior.

Fresh names stand for identities distinct from retained aliases, including
when another private spare supplies the next task. Their order has no relation
to pointer addresses. The model abstracts the cache as a single candidate and
assumes a distinct spare cannot alias the tracked one. It does not verify the
Rust implementation, synchronization, arbitrary destructor behavior or
eventual reclamation after external holders disappear.

The executable checks `old_wakers_cannot_schedule_recycled_slots` and
`remote_wake_reaches_owner_and_stale_wake_is_inert` exercise the same-index
and cross-thread cases.

## Notification and one delayed uniqueness check

The local and compact schedulers now insert under the same signal and
ready locks but return the notification to the caller. A consuming wake
releases its own Arc before notifying. A borrowed wake cannot release
the caller's Arc. The signal lock is released before either notification.
A spurious return still checks the protected queue. The shared return
helper and [probe proof](../crates/ritsu/proofs/root_probe.rs) preserve
the notification obligation. Drop order and OS wakeup are trusted.
The park Loom model includes a second publication before reacquisition.

The local recycler can withhold one empty, uniquely owned join and its
nonunique signal from the available list. Only a subsequent eligible
return retries the old signal's uniqueness. Failure drops the pair.
Success admits it to the list, with another uniqueness check on use.
A pending pair occupies one of the 256 places. It contains no future
or user result. This adds one optional pair of handles to the recycler.
The delayed-return lemma separately checks the bound and exclusion of a
still-shared signal. Arc uniqueness and the concrete destructor remain
outside the model.

### Remote publication through join

Run the [e2e binary](../perf/src/bin/e2e.rs) in release mode with
taskset on CPU 8 or CPUs 7 and 8. The shared Linux 6.18.64 host used
an AMD EPYC 9V74, rustc 1.101.0 and Tokio 1.55.0. A producer thread
gets its sender only after the child polls Pending. Each timer starts
before channel allocation and stops after the parent's join. The
bounded command channel and clock calls are common to all engines.
Allocation totals include producer startup, sample storage and the 32
warmup requests. Each measured round times 2,048 subsequent requests.

[Paired data](../perf/e2e.csv) alternate the new notification order
and the old order on a2e04df8 in new, old, old, new order. Ignore
round zero in each process. Single-CPU medians over 24 rounds follow
in microseconds. The Tokio column uses the new binary's control.

| Operation | Local old p50 / p99 | Local new | Compact old | Compact new | Tokio |
| --- | ---: | ---: | ---: | ---: | ---: |
| Send | 6.34 / 10.73 | 2.11 / 6.41 | 6.22 / 7.81 | 2.07 / 6.32 | 2.55 / 6.94 |
| Sender close | 6.34 / 10.77 | 2.11 / 6.45 | 6.20 / 10.88 | 2.08 / 6.44 | 2.54 / 6.73 |

Two-CPU placement was unstable. Even the Tokio send median shifted
from 19.80 to 3.13 µs. No speedup claim is based on that placement.
Exchanging the two channel implementations exposed an allocation cost
for local tasks using Tokio's borrowed wake. Their single-CPU median
rose from 4,237 to 6,614 allocations per send round. This motivated
the delayed uniqueness check. A separate [single-CPU rerun](../perf/e2e-retry-single.csv)
and [two-CPU rerun](../perf/e2e-retry-pair.csv) returned that median to
4,168. Local native send p50 was 2.10 µs on one CPU in the rerun.
The benchmark does not time abort or forced worker migration.
