// What the steps of the lock for readers and writers do to its queue and its shares.
verus! {
// The whole rule of admission for the oldest waiter.
spec fn room(write: bool, readers: usize, writer: bool) -> bool {
    !writer && if write { readers == 0 } else { readers < usize::MAX }
}
spec fn oldest<W>(queue: Map<u128, (bool, W)>, id: u128) -> bool {
    queue.contains_key(id) && forall|j: u128| #[trigger] queue.contains_key(j) ==> id <= j
}
// Nobody waits who could be served.
spec fn settled<W>(queue: Map<u128, (bool, W)>, readers: usize, writer: bool) -> bool {
    forall|id: u128| #[trigger] oldest(queue, id) ==> !room(queue[id].0, readers, writer)
}
spec fn admitted<W>(q: Map<u128, (bool, W)>, readers: usize, writer: bool, id: u128,
    observer: W, q2: Map<u128, (bool, W)>, readers2: usize, writer2: bool) -> bool {
    &&& oldest(q, id) && room(q[id].0, readers, writer) && q[id].1 == observer
    &&& q2 == q.remove(id)
    &&& readers2 == readers + if q[id].0 { 0int } else { 1int }
    &&& writer2 == q[id].0
}
spec fn polled<W>(q: Map<u128, (bool, W)>, next: u128, ticket: Option<u128>, readers: usize,
    writer: bool, write: bool, observer: W, q2: Map<u128, (bool, W)>, next2: u128,
    ticket2: Option<u128>, readers2: usize, writer2: bool, out: (bool, Option<W>)) -> bool {
    match ticket {
        Some(id) => {
            &&& readers2 == readers && writer2 == writer && next2 == next
            &&& if q.contains_key(id) {
                ticket2 == ticket && out == (false, Some(q[id].1)) && q2 == q.insert(id, (write, observer))
            } else {
                ticket2.is_none() && out == (true, Some(observer)) && q2 == q
            }
        },
        None => if q == Map::<u128, (bool, W)>::empty() && room(write, readers, writer) {
            &&& ticket2.is_none() && out == (true, Some(observer)) && q2 == q && next2 == next
            &&& readers2 == readers + if write { 0int } else { 1int }
            &&& writer2 == write
        } else {
            &&& ticket2 == Some(next) && next2 == next + 1 && out == (false, None::<W>)
            &&& q2 == q.insert(next, (write, observer))
            &&& readers2 == readers && writer2 == writer
        },
    }
}
spec fn cancelled<W>(q: Map<u128, (bool, W)>, ticket: Option<u128>, readers: usize,
    writer: bool, write: bool, q2: Map<u128, (bool, W)>, readers2: usize, writer2: bool,
    out: Option<W>) -> bool {
    match ticket {
        None => q2 == q && readers2 == readers && writer2 == writer && out.is_none(),
        Some(id) => if q.contains_key(id) {
            q2 == q.remove(id) && readers2 == readers && writer2 == writer && out == Some(q[id].1)
        } else {
            &&& q2 == q && out.is_none()
            &&& readers2 == readers - if write { 0int } else { 1int }
            &&& writer2 == (writer && !write)
        },
    }
}
}
