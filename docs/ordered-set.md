# Ordered output ownership

## Feasibility

`OrderedSet` owns a live child map and a completed output map. A
monotone key and a disjointness invariant suffice to check capacity
and delivery without modeling scheduling or every future poll. The
proof reuses the existing executable registry operations. It models
`first_entry` as selection of a minimum followed by removal. The
standard library's iterator order, the mutex around external wakeups
and normal behavior of destructors remain assumptions.

## Checks

[ordered_set.rs](../crates/ritsu/proofs/ordered_set.rs) checks admission,
transfer of a completed output, delivery and removal of a panicking
child. Admission includes undelivered outputs in the count. A full set
returns the supplied future unchanged. The non-full case assumes the
next insertion key is available. Poll completion transfers ownership
without changing occupancy. A delivered key precedes all surviving
keys in both maps. If an older child is pending, the held output remains
owned. Removing a child after a panic leaves a gap and frees one slot.

[ordered-set.py](../scripts/ordered-set.py) compares the production
wrapper statements against those decisions. Its mutations change
capacity, ordering, held retirement or the empty and pending exits.
Run `python3 scripts/ordered-set.py` and the runtime Verus checks.
These checks complement the child registry and wake proofs. They do
not establish that all earlier children eventually finish or that a
foreign destructor returns.

## Progress of an admitted prefix

**Feasibility.** After admission, younger children cannot enter the
prefix ending at that key. This permits a decreasing rank even when
producers keep adding work. The same registry bodies check that admission
after this point leaves the prefix unchanged, successful completion moves
a key to the held map and output or failure frees one place. A poll that
cannot deliver a held value has an older live child. An empty held prefix
also permits a poll that produces no output for that prefix.

The [temporal proof](../crates/verus-async/temporal/ordered.rs) charges
two steps per unfinished child and one per held output. The responsible
child must eventually return or panic while it remains responsible. If
only held results remain, the caller must keep polling the set. A
failure that stops the caller invalidates this second premise. Once
retired, every key in the prefix stays retired. Later admissions may
reuse the released capacity, so the result does not promise an open
slot for any particular producer.

The temporal controls count an idle step as child progress and swap
the capacity accounting of active and held work. Run
`bash scripts/temporal.sh` to check both controls.
