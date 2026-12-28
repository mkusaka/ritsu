// The public Key wraps the monotonically increasing integer used here.
#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(slot), *final(slot) == Some(next)))]
fn register_parent<W>(slot: &mut Option<W>, next: W) -> Option<W> {
    let old = slot.take();
    *slot = Some(next);
    old
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures if old(ready)@.len() > 0 {
        out == Some(old(ready)@[0]) && final(ready)@ == old(ready)@.drop_first()
    } else { out.is_none() && final(ready)@ == old(ready)@ },
))]
fn pop_child<T>(ready: &mut VecDeque<T>) -> Option<T> {
    ready.pop_front()
}

#[cfg_attr(verus_only, verus_spec(ensures final(ready)@ == seq![child] + old(ready)@))]
fn restore_child<T>(ready: &mut VecDeque<T>, child: T) {
    ready.push_front(child);
}

#[cfg_attr(verus_only, verus_spec(ensures final(ready)@ == old(ready)@.push(child)))]
fn queue_child<T>(ready: &mut VecDeque<T>, child: T) {
    ready.push_back(child);
}

#[cfg_attr(verus_only, verus_spec(out => ensures out == *old(slot), final(slot).is_none()))]
fn take_parent<W>(slot: &mut Option<W>) -> Option<W> {
    slot.take()
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures if *old(next) < u64::MAX {
        out == Some(*old(next)) && *final(next) == *old(next) + 1
    } else { out.is_none() && *final(next) == *old(next) },
))]
fn registry_next(next: &mut u64) -> Option<u64> {
    let current = *next;
    match current.checked_add(1) {
        Some(value) => {
            *next = value;
            Some(current)
        }
        None => None,
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires btree_map_wf(old(active)), !old(active)@.contains_key(id),
    ensures btree_map_wf(final(active)), final(active)@ == old(active)@.insert(id, entry),
))]
fn registry_put<E>(active: &mut BTreeMap<u64, E>, id: u64, entry: E) {
    active.insert(id, entry);
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(active),
    ensures out == active@.contains_key(id),
))]
fn registry_live<E>(active: &BTreeMap<u64, E>, id: u64) -> bool {
    active.contains_key(&id)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires btree_map_wf(old(active)),
    ensures btree_map_wf(final(active)), final(active)@ == old(active)@.remove(id),
        out == if old(active)@.contains_key(id) { Some(old(active)@[id]) } else { None },
))]
fn registry_pull<E>(active: &mut BTreeMap<u64, E>, id: u64) -> Option<E> {
    active.remove(&id)
}
