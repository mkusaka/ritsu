#![feature(proc_macro_hygiene)]
#[path = "../src/idle_steps.rs"]
mod steps;
use std::collections::VecDeque;
use steps::*;
use vstd::prelude::*;
fn main() {}

verus! {
fn borrow<T, F: Fn(&T) -> bool>(queue: &mut VecDeque<T>, removed: &mut Vec<T>, expired: F)
    -> (out: Option<T>)
    requires
        forall|i: int| 0 <= i < old(queue)@.len() ==> expired.requires((&old(queue)@[i],)),
        forall|i: int, j: int| 0 <= i <= j < old(queue)@.len()
            && expired.ensures((&old(queue)@[i],), false)
            ==> !expired.ensures((&old(queue)@[j],), true),
        old(queue)@.no_duplicates(),
    ensures
        match out {
            Some(item) => {
                &&& old(queue)@.len() > 0 && old(queue)@.last() == item
                &&& expired.ensures((&old(queue)@[final(removed)@.len() - old(removed)@.len()],), false)
                &&& final(removed)@.len() >= old(removed)@.len()
                &&& !expired.ensures((&item,), true)
                &&& !final(queue)@.contains(item)
                &&& old(removed)@ + old(queue)@ == final(removed)@ + final(queue)@.push(item)
            },
            None => final(queue)@.len() == 0 && old(removed)@ + old(queue)@ == final(removed)@,
        },
{
    expire(queue, removed, expired);
    let ghost rest = queue@;
    let ghost start = removed@.len() - old(removed)@.len();
    proof {
        assert(0 <= start <= old(queue)@.len());
        assert forall|k: int| 0 <= k < rest.len() implies rest[k] == old(queue)@[start + k] by {
            let pos = removed@.len() + k;
            assert((removed@ + rest)[pos] == rest[k]);
            assert((old(removed)@ + old(queue)@)[pos] == old(queue)@[start + k]);
        }
        if rest.len() > 0 {
            assert(rest[0] == old(queue)@[start]);
            assert(rest.last() == old(queue)@.last());
            assert(!expired.ensures((&rest.last(),), true));
        }
    }
    let out = checkout(queue);
    proof {
        if out.is_some() {
            let item = out.unwrap();
            assert(item == rest.last());
            assert forall|i: int| 0 <= i < queue@.len() implies queue@[i] != item by {
                assert(queue@[i] == rest[i]);
                assert(rest[i] == old(queue)@[start + i]);
                assert(old(queue)@[start + i] != old(queue)@[old(queue)@.len() - 1]);
            }
        } else {
            assert(removed@ + rest =~= removed@);
        }
    }
    out
}

// K can include the TLS configuration as well as the normalized origin.
spec fn ordered<T,K>(q: Seq<T>, key: K, opened: spec_fn(T) -> K, since: spec_fn(T) -> int,
                     now: int) -> bool {
    &&& q.no_duplicates()
    &&& forall|i:int| 0 <= i < q.len() ==> opened(#[trigger] q[i]) == key && since(q[i]) <= now
    &&& forall|i:int,j:int| 0 <= i <= j < q.len() ==> since(q[i]) <= since(q[j])
}

proof fn retain_range<T,K>(q: Seq<T>, part: Seq<T>, start: int, key: K,
                           opened: spec_fn(T) -> K, since: spec_fn(T) -> int, now: int)
    requires ordered(q,key,opened,since,now), 0 <= start, start + part.len() <= q.len(),
        forall|i:int| 0 <= i < part.len() ==> part[i] == q[start+i],
    ensures ordered(part,key,opened,since,now),
{
    assert forall|i:int,j:int| 0 <= i < j < part.len() implies part[i] != part[j] by {
        assert(q[start+i] != q[start+j]);
    }
}

fn put<T,K>(queue: &mut VecDeque<T>, removed: &mut Vec<T>, limit: usize, item: T,
            Ghost(key): Ghost<K>, Ghost(opened): Ghost<spec_fn(T) -> K>,
            Ghost(since): Ghost<spec_fn(T) -> int>)
    requires limit > 0, old(queue)@.len() <= limit, opened(item) == key,
        ordered(old(queue)@,key,opened,since,since(item)), !old(queue)@.contains(item),
    ensures ordered(final(queue)@,key,opened,since,since(item)), final(queue)@.last() == item,
{
    insert(queue, removed, limit, || -> (v:T) ensures v == item { item });
    proof {
        let all = old(queue)@.push(item);
        assert(all.no_duplicates());
        assert(ordered(all,key,opened,since,since(item)));
        let start = removed@.len() - old(removed)@.len();
        assert((old(removed)@ + all).len() == (removed@ + queue@).len());
        assert(start + queue@.len() == all.len());
        assert forall|i:int| 0 <= i < queue@.len() implies queue@[i] == all[start+i] by {
            assert((removed@ + queue@)[removed@.len()+i] == queue@[i]);
            assert((old(removed)@ + all)[removed@.len()+i] == all[start+i]);
        }
        retain_range(all,queue@,start,key,opened,since,since(item));
    }
}

fn take<T,K,F: Fn(&T) -> u128>(queue: &mut VecDeque<T>, removed: &mut Vec<T>, age: F,
    timeout: u128, Ghost(now): Ghost<int>, Ghost(key): Ghost<K>,
    Ghost(opened): Ghost<spec_fn(T) -> K>, Ghost(since): Ghost<spec_fn(T) -> int>) -> (out: Option<T>)
    requires ordered(old(queue)@,key,opened,since,now),
        forall|t:&T| age.requires((t,)),
        forall|t:&T,n:u128| age.ensures((t,),n) ==> n == now - since(*t),
    ensures ordered(final(queue)@,key,opened,since,now),
        match out { Some(t) => opened(t) == key && now - since(t) < timeout, None => true },
{
    let expired = |t:&T| -> (expired:bool)
        ensures expired == (now - since(*t) >= timeout)
    { elapsed(age(t),timeout) };
    let result = borrow(queue,removed,expired);
    proof {
        let start = removed@.len() - old(removed)@.len();
        if result.is_some() {
            let t = result.unwrap();
            assert(0 <= start);
            assert(old(removed)@ + old(queue)@ == removed@ + queue@.push(t));
            assert((old(removed)@ + old(queue)@).len() == (removed@ + queue@.push(t)).len());
            assert(start + queue@.len() + 1 == old(queue)@.len());
            assert(now - since(old(queue)@[start]) < timeout);
            assert(since(old(queue)@[start]) <= since(t));
            assert forall|i:int| 0 <= i < queue@.len() implies queue@[i] == old(queue)@[start+i] by {
                assert((removed@ + queue@.push(t))[removed@.len()+i] == queue@[i]);
                assert((old(removed)@ + old(queue)@)[removed@.len()+i] == old(queue)@[start+i]);
            }
            retain_range(old(queue)@,queue@,start,key,opened,since,now);
        }
    }
    result
}
}
