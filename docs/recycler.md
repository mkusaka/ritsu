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
- A retained waker, queued signal or still-live sender prevents admission.
  Even at the same registry index the next task uses distinct allocations.
  The old signal therefore fails the owner's pointer identity check. Fresh
  ghost names increase along the projected sequence so exclusion of a stale
  name is preserved by later acquisitions.
- A miss releases one owner reference to each allocation. Remaining aliases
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
