// The public Key wraps the monotonically increasing integer used here.
macro_rules! future_registry_steps {
    ($wrap:ident) => {
        $wrap! {
            fn register_parent<W>(slot:&mut Option<W>,next:W) -> Option<W> {
                let old=slot.take();
                *slot=Some(next);
                old
            }

            fn pop_child<T>(ready:&mut VecDeque<T>) -> Option<T> {
                ready.pop_front()
            }

            fn restore_child<T>(ready:&mut VecDeque<T>,child:T) {
                ready.push_front(child);
            }

            fn queue_child<T>(ready:&mut VecDeque<T>,child:T) {
                ready.push_back(child);
            }

            fn take_parent<W>(slot:&mut Option<W>) -> Option<W> {
                slot.take()
            }

            fn registry_next(next:&mut u64) -> Option<u64> {
                let current = *next;
                match current.checked_add(1) {
                    Some(value) => {
                        *next = value;
                        Some(current)
                    }
                    None => None,
                }
            }

            fn registry_put<E>(active:&mut BTreeMap<u64,E>, id:u64, entry:E) {
                active.insert(id, entry);
            }

            fn registry_live<E>(active:&BTreeMap<u64,E>, id:u64) -> bool {
                active.contains_key(&id)
            }

            fn registry_pull<E>(active:&mut BTreeMap<u64,E>, id:u64) -> Option<E> {
                active.remove(&id)
            }
        }
    };
}
