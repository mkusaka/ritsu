// Relay operations run under the observer or state lock. Return any
// displaced value to the caller for retirement after unlocking.
#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(slot), *final(slot) == next))]
fn relay_swap<T>(slot: &mut T, next: T) -> T {
    let mut value = next;
    std::mem::swap(slot, &mut value);
    value
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(waiting)),
    ensures btree_map_wf(final(waiting)), final(waiting)@ == old(waiting)@.insert(id, waker),
        out == if old(waiting)@.contains_key(id) { Some(old(waiting)@[id]) } else { None },
))]
fn relay_enroll<W>(waiting: &mut BTreeMap<u64, W>, id: u64, waker: W) -> Option<W> {
    waiting.insert(id, waker)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(waiting)),
    ensures btree_map_wf(final(waiting)), final(waiting)@ == old(waiting)@.remove(id),
        out == if old(waiting)@.contains_key(id) { Some(old(waiting)@[id]) } else { None },
))]
fn relay_remove<W>(waiting: &mut BTreeMap<u64, W>, id: u64) -> Option<W> {
    waiting.remove(&id)
}
