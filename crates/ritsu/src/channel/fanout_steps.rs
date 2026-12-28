// The place of each reader in the history of a broadcast.
// The proof root supplies `bucket` and `boundary`.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, PartialEq, Eq)]
enum Position {
    Wait,
    Closed,
    Lagged(u64),
    Index(usize),
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires retained <= revision, *old(seen) <= revision,
    ensures *old(seen) <= *final(seen) <= revision,
        *old(seen) < revision - retained ==> out == Position::Lagged((revision - retained - *old(seen)) as u64)
            && *final(seen) == revision - retained,
        revision - retained <= *old(seen) < revision ==> *final(seen) == *old(seen) + 1
            && out == Position::Index((*old(seen) - (revision - retained)) as usize),
        *old(seen) == revision ==> out == (if closed { Position::Closed } else { Position::Wait }),
        match out {
            Position::Index(index) => index < retained,
            Position::Lagged(lost) => lost > 0 && *final(seen) == *old(seen) + lost,
            _ => *final(seen) == *old(seen),
        },
))]
fn locate(revision: u64, retained: usize, closed: bool, seen: &mut u64) -> Position {
    let oldest = revision - retained as u64;
    if *seen < oldest {
        let lost = oldest - *seen;
        *seen = oldest;
        Position::Lagged(lost)
    } else if *seen < revision {
        let index = (*seen - oldest) as usize;
        *seen += 1;
        Position::Index(index)
    } else if closed {
        Position::Closed
    } else {
        Position::Wait
    }
}

// Bucket zero includes lagged cursors. Their exact loss remains
// encoded in seen, so reporting lag never moves a bucket.
#[cfg_attr(verus_only, verus_spec(index =>
    requires retained <= revision, seen <= revision,
    ensures index <= retained, index == bucket(revision, retained, seen),
))]
fn frontier(revision: u64, retained: usize, seen: u64) -> usize {
    let oldest = revision - retained as u64;
    if seen <= oldest {
        0
    } else {
        (seen - oldest) as usize
    }
}

#[cfg_attr(verus_only, verus_spec(
    requires *old(waiting) + count <= usize::MAX,
    ensures *final(waiting) == *old(waiting) + count,
))]
fn add_readers(waiting: &mut usize, count: usize) {
    *waiting += count;
}

#[cfg_attr(verus_only, verus_spec(requires *old(waiting) > 0, ensures *final(waiting) + 1 == *old(waiting)))]
fn leave(waiting: &mut usize) {
    *waiting -= 1;
}

// Remove the front only when no reader needs it. Its trailing
// reader count now belongs to the new front (possibly empty).
#[cfg_attr(verus_only, verus_spec(out =>
    ensures if *old(waiting) == 0 && old(history)@.len() > 0 {
        out == Some(old(history)@[0].0) && *final(waiting) == old(history)@[0].1
            && final(history)@ == old(history)@.subrange(1, old(history)@.len() as int)
    } else { out.is_none() && *final(waiting) == *old(waiting) && final(history)@ == old(history)@ },
))]
fn release_front<T>(history: &mut VecDeque<(T, usize)>, waiting: &mut usize) -> Option<T> {
    if *waiting != 0 {
        return None;
    }
    match history.pop_front() {
        Some((value, next)) => {
            *waiting = next;
            Some(value)
        }
        None => None,
    }
}

// vstd specifies VecDeque::len but not VecDeque::is_empty.
#[allow(clippy::len_zero)]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out@.len() + final(history)@.len() == old(history)@.len(),
        final(history)@ == old(history)@.skip(out@.len() as int),
        *final(waiting) == boundary(old(history)@, *old(waiting), out@.len() as int),
        *final(waiting) > 0 || final(history)@.len() == 0,
        forall|i: int| #![trigger out@[i]] 0 <= i < out@.len() ==>
            out@[i] == old(history)@[i].0 && boundary(old(history)@, *old(waiting), i) == 0,
))]
fn release_prefix<T>(history: &mut VecDeque<(T, usize)>, waiting: &mut usize) -> Vec<T> {
    let mut retired = Vec::new();
    #[cfg(verus_only)]
    proof! { assert(history@ =~= old(history)@.skip(0)); }
    #[cfg_attr(verus_only, verus_spec(
        invariant
            retired@.len() + history@.len() == old(history)@.len(),
            history@ == old(history)@.skip(retired@.len() as int),
            *waiting == boundary(old(history)@, *old(waiting), retired@.len() as int),
            forall|i: int| #![trigger retired@[i]] 0 <= i < retired@.len() ==>
                retired@[i] == old(history)@[i].0 && boundary(old(history)@, *old(waiting), i) == 0,
        decreases history@.len(),
    ))]
    while *waiting == 0 && history.len() > 0 {
        #[cfg(verus_only)]
        proof_decl! {
            let ghost before = retired@;
            assert(history@[0] == old(history)@[before.len() as int]);
        }
        retired.push(release_front(history, waiting).unwrap());
        #[cfg(verus_only)]
        proof! {
            assert(history@ =~= old(history)@.skip(retired@.len() as int));
            assert forall|i: int| #![trigger retired@[i]] 0 <= i < retired@.len() implies
                retired@[i] == old(history)@[i].0 && boundary(old(history)@, *old(waiting), i) == 0 by {
                if i < before.len() { assert(before[i] == retired@[i]); }
            }
        }
    }
    retired
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires 0 < limit, old(history)@.len() <= limit,
    ensures 1 <= final(history)@.len() <= limit,
        if old(history)@.len() == limit {
            out == Some(old(history)@[0])
                && final(history)@ == old(history)@.subrange(1, old(history)@.len() as int).push(value)
        } else { out.is_none() && final(history)@ == old(history)@.push(value) },
))]
fn append<T>(history: &mut VecDeque<T>, limit: usize, value: T) -> Option<T> {
    let old = if history.len() == limit {
        history.pop_front()
    } else {
        None
    };
    history.push_back(value);
    old
}
