// Each call sees the expiry bit while holding the same lock. See docs/core-scopes-proof.md.
#![allow(dead_code)]
use vstd::prelude::*;
#[path = "../../ritsu/src/core/term/steps.rs"]
mod steps;
use steps::State;
fn main() {}

verus! {
// The two orders at expiry, with arbitrary other members and waiters.
fn expiry<T, W>(mut s: State<T, W>, id: usize, task: T, first: bool)
    requires s.valid(), !s.members@.contains_key(id),
{
    let ghost before = s.members@;
    if first {
        let r = s.enter(false, id, task);
        assert(r == Ok(None));
        let _ = s.detach();
        assert(s.members@.contains_key(id) && s.members@[id] == task);
        let out = s.leave(id);
        assert(out == Some(task));
    } else {
        let _ = s.detach();
        let r = s.enter(true, id, task);
        assert(r == Err(task));
    }
    let again = s.leave(id);
    assert(again.is_none() && s.members@ =~= before);
}

// Any number of unrelated retirements, late entries (even at the same
// address), and repeated end notifications between expiry and retirement.
enum Change<T> { Enter(usize, T), End, Leave(usize) }
fn retained<T, W>(mut s: State<T, W>, id: usize, task: T, mut changes: Vec<Change<T>>)
    requires s.valid(), !s.members@.contains_key(id),
        forall|i: int| 0 <= i < changes.len() ==> changes@[i] != Change::<T>::Leave(id),
{
    let entered = s.enter(false, id, task);
    assert(entered == Ok(None));
    let _ = s.detach();
    while changes.len() > 0
        invariant s.valid(), s.members@.contains_key(id), s.members@[id] == task,
            forall|i: int| 0 <= i < changes.len() ==> changes@[i] != Change::<T>::Leave(id),
        decreases changes.len(),
    {
        let op = changes.pop().unwrap();
        assert(op != Change::<T>::Leave(id));
        match op {
            Change::Enter(k, v) => {
                let r = s.enter(true, k, v);
                assert(r == Err(v));
            },
            Change::Leave(k) => { let _ = s.leave(k); },
            Change::End => { let _ = s.detach(); },
        }
    }
    let out = s.leave(id);
    assert(out == Some(task));
    let twice = s.leave(id);
    assert(twice.is_none());
}

// A range yields a strictly ordered prefix of the remaining keys. For an
// arbitrary still-listed key, crossing it is equivalent to selecting it.
fn scan<T>(mut last: Option<usize>, tasks: &[(usize, T)], most: usize, key: usize)
    requires most > 0, tasks.len() <= most,
        forall|i: int| #![auto] 0 <= i < tasks.len() ==> last.is_none() || last.unwrap() < tasks@[i].0,
        forall|i: int, j: int| #![auto] 0 <= i < j < tasks.len() ==> tasks@[i].0 < tasks@[j].0,
        (last.is_none() || last.unwrap() < key) &&
            (tasks.len() < most || (tasks.len() > 0 && key <= tasks@.last().0)) ==>
            exists|i: int| #![auto] 0 <= i < tasks.len() && tasks@[i].0 == key,
{
    let ghost seen = last.is_some() && key <= last.unwrap();
    let more = steps::advance(&mut last, tasks, most);
    let ghost now = last.is_some() && key <= last.unwrap();
    let ghost selected = exists|i: int| #![auto] 0 <= i < tasks.len() && tasks@[i].0 == key;
    if tasks.len() > 0 { assert(tasks@.last() == tasks@[tasks.len()-1]); }
    proof {
        if selected {
            let i = choose|i: int| #![auto] 0 <= i < tasks.len() && tasks@[i].0 == key;
            assert(tasks@[i].0 <= tasks@[tasks.len()-1].0);
        }
    }
    assert(now == (seen || selected));
    assert(!(seen && selected));
    assert(!more ==> now);
}

// Repoll replaces only this ticket. Exactly one of cancellation and expiry
// takes the replacement; neither a second expiry nor a late poll can replay it.
fn waiter<T, W>(mut s: State<T, W>, a: W, b: W, c: W, cancel: bool)
    requires s.valid(), s.next < u64::MAX,
{
    let ghost before = s.waiting@;
    let mut ticket = None;
    let first = s.register(false, &mut ticket, a);
    let id = ticket.unwrap();
    assert(first == Ok(None));
    let second = s.register(false, &mut ticket, b);
    assert(second == Ok(Some(a)) && ticket == Some(id));
    if cancel {
        let out = s.withdraw(id);
        assert(out == Some(b));
    }
    let batch = s.detach();
    assert(batch@.contains_key(id) == !cancel);
    assert(!cancel ==> batch@[id] == b);
    assert(batch@.remove(id) =~= before);
    let late = s.register(true, &mut ticket, c);
    assert(late == Err(c));
    let out = s.withdraw(id);
    let again = s.detach();
    assert(out.is_none() && again@ == Map::<u64, W>::empty());
}
}
