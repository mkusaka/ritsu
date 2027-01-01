#![allow(dead_code)]
use vstd::prelude::*;
#[path = "../../ritsu/src/core/slab.rs"]
mod slab;
use slab::Entry;
pub(crate) use slab::Slab;
fn main() {}

verus! {
impl<T> Slab<T> {
    pub(crate) proof fn outside(&self, i: u32)
        requires i >= self.size(),
        ensures self.at(i).is_none(),
    {}
}

// The free stack in push order. Its last element is the next slot to reuse.
spec fn top(p: Seq<u32>) -> Option<u32> {
    if p.len() == 0 { None } else { Some(p.last()) }
}
spec fn next<T>(e: Entry<T>) -> Option<u32> {
    match e { Entry::Free(n) => n, _ => None }
}
#[verifier::opaque]
spec fn linked<T>(a: Seq<Entry<T>>, head: Option<u32>, p: Seq<u32>) -> bool {
    &&& head == top(p)
    &&& p.no_duplicates()
    &&& forall|j: int| 0 <= j < p.len() ==> #[trigger] p[j] < a.len()
        && a[p[j] as int] == Entry::<T>::Free(if j == 0 { None } else { Some(p[j-1]) })
    &&& forall|i: int| 0 <= i < a.len() && #[trigger] a[i] is Free ==> p.contains(i as u32)
}

proof fn grow<T>(a: Seq<Entry<T>>, value: T)
    requires a.len() < u32::MAX, exists|p: Seq<u32>| linked(a, None, p),
    ensures exists|p: Seq<u32>| linked(a.push(Entry::Full(value)), None, p),
{
    reveal(linked);
    let p = choose|p: Seq<u32>| linked(a, None, p);
    assert(p.len() == 0);
    assert(linked(a.push(Entry::Full(value)), None, p));
}

proof fn edit_value<T>(a: Seq<Entry<T>>, head: Option<u32>, slot: u32, v: T)
    requires slot < a.len(), a[slot as int] is Full,
        exists|p: Seq<u32>| linked(a, head, p),
    ensures exists|p: Seq<u32>| linked(a.update(slot as int, Entry::Full(v)), head, p),
{
    let p = choose|p: Seq<u32>| linked(a, head, p);
    reveal(linked);
    let b = a.update(slot as int, Entry::Full(v));
    assert forall|j: int| 0 <= j < p.len() implies #[trigger] p[j] < b.len()
        && b[p[j] as int] == Entry::<T>::Free(if j == 0 { None } else { Some(p[j-1]) }) by {
        assert(p[j] != slot);
    }
    assert forall|i: int| 0 <= i < b.len() && #[trigger] b[i] is Free implies p.contains(i as u32) by {
        assert(a[i] is Free);
    }
    assert(linked(b, head, p));
}

proof fn release<T>(a: Seq<Entry<T>>, head: Option<u32>, slot: u32)
    requires a.len() <= u32::MAX, slot < a.len(), a[slot as int] is Full,
        exists|p: Seq<u32>| linked(a, head, p),
    ensures exists|p: Seq<u32>| linked(a.update(slot as int, Entry::Free(head)), Some(slot), p),
{
    let p = choose|p: Seq<u32>| linked(a, head, p);
    reveal(linked);
    let q = p.push(slot);
    let b = a.update(slot as int, Entry::Free(head));
    assert(!p.contains(slot));
    assert(q.no_duplicates());
    assert(q.last() == slot);
    assert forall|i: int| 0 <= i < b.len() && #[trigger] b[i] is Free implies q.contains(i as u32) by {
        if i != slot {
            assert(a[i] is Free);
            let j = choose|j: int| 0 <= j < p.len() && p[j] == i as u32;
            assert(q[j] == i as u32);
        }
    }
    assert(linked(b, Some(slot), q));
}

proof fn reuse<T>(a: Seq<Entry<T>>, slot: u32, value: T)
    requires a.len() <= u32::MAX, exists|p: Seq<u32>| linked(a, Some(slot), p),
    ensures slot < a.len(), a[slot as int] is Free,
        exists|p: Seq<u32>| linked(a.update(slot as int, Entry::Full(value)), next(a[slot as int]), p),
{
    let p = choose|p: Seq<u32>| linked(a, Some(slot), p);
    reveal(linked);
    let q = p.drop_last();
    let b = a.update(slot as int, Entry::Full(value));
    assert(p[p.len()-1] == slot);
    assert(q.no_duplicates());
    assert forall|i: int| 0 <= i < b.len() && #[trigger] b[i] is Free implies q.contains(i as u32) by {
        assert(a[i] is Free);
        let j = choose|j: int| 0 <= j < p.len() && p[j] == i as u32;
        assert(j < q.len());
        assert(q[j] == i as u32);
    }
    assert(linked(b, next(a[slot as int]), q));
}

fn distinct<T>(mut s: Slab<T>, held: u32, value: T)
    requires s.valid(), s.at(held).is_some(), s.capacity_left(),
{
    let ghost old_value = s.at(held);
    let slot = s.insert(value);
    assert(slot != held);
    let returned = s.remove(slot);
    assert(returned == Some(value));
    let twice = s.remove(slot);
    assert(twice.is_none() && s.at(held) == old_value);
}
}
