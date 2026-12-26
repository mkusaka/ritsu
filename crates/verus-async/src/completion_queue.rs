// Ready keys and a single parent subscription share one serialized state.
// Displaced observers are always returned for callbacks outside the guard.
macro_rules! completion_steps {
    ($wrapper:ident) => {
        $wrapper! {
            pub fn publish<K,W>(queue:&mut VecDeque<K>, waiter:&mut Option<W>, key:K)->Option<W> {
                queue.push_back(key);
                waiter.take()
            }
            pub fn take_ready<K>(queue:&mut VecDeque<K>)->Option<K> {
                queue.pop_front()
            }
            pub fn select<K,W>(queue:&mut VecDeque<K>, waiter:&mut Option<W>, next:W)->(Option<K>,Option<W>) {
                match take_ready(queue) {
                    Some(key) => (Some(key),Some(next)),
                    None => {
                        let mut retired=Some(next);
                        std::mem::swap(waiter,&mut retired);
                        (None,retired)
                    }
                }
            }
        }
    };
}
