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

// Absent keys denote empty queues. Held includes every outstanding borrower.
spec fn isolated<T,K>(queues: Map<K,Seq<T>>, held: Set<T>, opened: spec_fn(T) -> K) -> bool {
    forall|k:K| queues.contains_key(k) ==> {
        &&& queues[k].no_duplicates()
        &&& forall|i:int| 0 <= i < queues[k].len() ==>
            opened(#[trigger] queues[k][i]) == k && !held.contains(queues[k][i])
    }
}

proof fn move_owner<T,K>(queues: Map<K,Seq<T>>, held: Set<T>, opened: spec_fn(T) -> K,
    key: K, before: Seq<T>, after: Seq<T>, item: T, lending: bool)
    requires isolated(queues,held,opened),
        before == (if queues.contains_key(key) { queues[key] } else { Seq::empty() }),
        after.no_duplicates(), opened(item) == key,
        lending ==> before.contains(item) && !after.contains(item),
        !lending ==> held.contains(item) && after.contains(item),
        forall|i:int| 0 <= i < after.len() ==> before.contains(after[i]) || after[i] == item,
    ensures lending ==> !held.contains(item),
        isolated(queues.insert(key,after),
            if lending { held.insert(item) } else { held.remove(item) }, opened),
{
    if lending {
        let i = before.index_of(item);
        assert(before[i] == item);
        assert(!held.contains(queues[key][i]));
    }
    let next = queues.insert(key,after);
    let busy = if lending { held.insert(item) } else { held.remove(item) };
    assert forall|k:K| next.contains_key(k) implies {
        &&& next[k].no_duplicates()
        &&& forall|i:int| 0 <= i < next[k].len() ==>
            opened(#[trigger] next[k][i]) == k && !busy.contains(next[k][i])
    } by {
        assert forall|i:int| 0 <= i < next[k].len() implies
            opened(#[trigger] next[k][i]) == k && !busy.contains(next[k][i]) by {
            let t = next[k][i];
            if k != key {
                assert(opened(queues[k][i]) == k);
            } else if t != item {
                let j = before.index_of(t);
                assert(before[j] == t);
                assert(opened(queues[key][j]) == key);
            } else if lending {
                assert(after.contains(item));
            }
        }
    }
}

fn put<T,K>(queue: &mut VecDeque<T>, removed: &mut Vec<T>, limit: usize, item: T,
            Ghost(key): Ghost<K>, Ghost(opened): Ghost<spec_fn(T) -> K>,
            Ghost(since): Ghost<spec_fn(T) -> int>, Ghost(queues): Ghost<Map<K,Seq<T>>>,
            Ghost(held): Ghost<Set<T>>)
    requires limit > 0, old(queue)@.len() <= limit, opened(item) == key,
        ordered(old(queue)@,key,opened,since,since(item)), held.contains(item),
        isolated(queues,held,opened),
        old(queue)@ == (if queues.contains_key(key) { queues[key] } else { Seq::empty() }),
    ensures ordered(final(queue)@,key,opened,since,since(item)), final(queue)@.last() == item,
        isolated(queues.insert(key,final(queue)@),held.remove(item),opened),
{
    proof {
        if queue@.contains(item) {
            let i = queue@.index_of(item);
            assert(queues[key][i] == item);
            assert(!held.contains(queues[key][i]));
        }
    }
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
        assert forall|i:int| 0 <= i < queue@.len() implies
            old(queue)@.contains(queue@[i]) || queue@[i] == item by {
            if start+i < old(queue)@.len() { assert(old(queue)@[start+i] == queue@[i]); }
        }
        assert(queue@[queue@.len()-1] == item);
        move_owner(queues,held,opened,key,old(queue)@,queue@,item,false);
    }
}

fn take<T,K,F: Fn(&T) -> u128>(queue: &mut VecDeque<T>, removed: &mut Vec<T>, age: F,
    timeout: u128, Ghost(now): Ghost<int>, Ghost(key): Ghost<K>,
    Ghost(opened): Ghost<spec_fn(T) -> K>, Ghost(since): Ghost<spec_fn(T) -> int>,
    Ghost(queues): Ghost<Map<K,Seq<T>>>, Ghost(held): Ghost<Set<T>>) -> (out: Option<T>)
    requires ordered(old(queue)@,key,opened,since,now), isolated(queues,held,opened),
        queues.contains_key(key), old(queue)@ == queues[key],
        forall|t:&T| age.requires((t,)),
        forall|t:&T,n:u128| age.ensures((t,),n) ==> n == now - since(*t),
    ensures ordered(final(queue)@,key,opened,since,now),
        match out {
            Some(t) => opened(t) == key && now - since(t) < timeout && !held.contains(t)
                && isolated(queues.insert(key,final(queue)@),held.insert(t),opened),
            None => final(queue)@.len() == 0 && isolated(queues.remove(key),held,opened),
        },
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
            assert(old(queue)@[old(queue)@.len()-1] == t);
            assert forall|i:int| 0 <= i < queue@.len() implies old(queue)@.contains(queue@[i]) by {
                assert(old(queue)@[start+i] == queue@[i]);
            }
            move_owner(queues,held,opened,key,old(queue)@,queue@,t,true);
        }
    }
    result
}
}
