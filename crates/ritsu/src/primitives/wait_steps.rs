// Shared by Event, Mutex and permit selection.
macro_rules! wait_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn next_ticket(id: u128) -> Option<u128> {
                if id == u128::MAX { None } else { Some(id + 1) }
            }
            fn forward(removed: bool) -> bool {
                !removed
            }
        }
    };
}

// Map operations are shared by runtime, Verus and Loom. No observer is
// invoked or destroyed by a successful mutation under the queue lock.
macro_rules! ticket_map {
    ($wrapper:ident) => {
        $wrapper! {
            fn book<W>(m: &mut BTreeMap<u128,W>, next: &mut u128, value: W) -> u128 {
                let id = *next;
                *next = next_ticket(id).unwrap();
                let replaced = m.insert(id, value);
                assert!(replaced.is_none());
                id
            }
            fn refresh<W>(m: &mut BTreeMap<u128,W>, id: u128, value: W) -> Result<W,W> {
                match m.get_mut(&id) {
                    Some(old) => {
                        let mut prior = value;
                        std::mem::swap(old, &mut prior);
                        Ok(prior)
                    }
                    None => Err(value),
                }
            }
            fn withdraw<W>(m: &mut BTreeMap<u128,W>, id: u128) -> Option<W> {
                m.remove(&id)
            }
            fn first<W>(m: &BTreeMap<u128,W>) -> Option<u128> {
                let keys = m.keys();
                let mut iter = keys;
                match iter.next() {
                    Some(k) => Some(*k),
                    None => None,
                }
            }
            fn extract<W>(m: &mut BTreeMap<u128,W>) -> Option<(u128,W)> {
                match first(m) {
                    Some(key) => Some((key, withdraw(m, key).unwrap())),
                    None => None,
                }
            }
            fn detach<W>(m: &mut BTreeMap<u128,W>) -> BTreeMap<u128,W> {
                let mut batch = BTreeMap::new();
                std::mem::swap(m, &mut batch);
                batch
            }
        }
    };
}
