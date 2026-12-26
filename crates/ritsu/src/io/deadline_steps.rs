// All callbacks and destruction of displaced observers happen after the
// caller releases the clock lock. The deadline is rechecked under that lock.
macro_rules! deadline_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn advance_sleep<D:Ord+Copy>(waiting:&mut Option<D>,due:D)->bool {
                match *waiting {
                    Some(old) if old<=due => false,
                    _ => { *waiting=Some(due); true }
                }
            }
            fn elapsed<D:Ord>(due:D,now:D)->bool { due<=now }
            fn deadline_head<K:Ord+Copy,W>(queue:&BTreeMap<K,W>)->Option<K> {
                let keys=queue.keys();
                let mut iter=keys;
                match iter.next() {
                    Some(key)=>Some(*key),
                    None=>None,
                }
            }
            fn remove_timer<K:Ord,W>(queue:&mut BTreeMap<K,W>,key:K)->Option<W> {
                queue.remove(&key)
            }
            fn check_clock<D:Ord+Copy,W>(queue:&mut BTreeMap<(D,u64),W>,now:D)->(Option<D>,Option<W>) {
                match deadline_head(queue) {
                    None => (None,None),
                    Some(key) => {
                        if elapsed(key.0,now) {
                            (None,Some(remove_timer(queue,key).unwrap()))
                        } else {
                            (Some(key.0),None)
                        }
                    }
                }
            }
            fn update_timer<K:Ord,W>(queue:&mut BTreeMap<K,W>,key:K,next:W,elapsed:bool)->(Option<W>,Option<W>) {
                if elapsed {
                    (remove_timer(queue,key),Some(next))
                } else {
                    (queue.insert(key,next),None)
                }
            }
        }
    };
}
