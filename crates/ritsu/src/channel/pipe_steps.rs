// Reserve exactly one contiguous prefix. The caller copies the prefix
// while holding the same lock, before exposing the new cursors.
// The proof root supplies `at`, the place of the i-th byte.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Yield,
    Closed,
    Prefix(usize, usize),
}

#[cfg_attr(verus_only, verus_spec(step =>
    requires *old(head) < cap, *old(used) <= cap,
    ensures *final(head) < cap, *final(used) <= cap,
        match step {
            Step::Wait => !closed && request > 0 && *old(used) == (if write { cap } else { 0usize })
                && *old(used) == *final(used) && *old(head) == *final(head),
            Step::Yield => exhausted && (request == 0 || closed || *old(used) != (if write { cap } else { 0usize }))
                && *old(used) == *final(used) && *old(head) == *final(head),
            Step::Closed => !exhausted && closed && request > 0 && (write || *old(used) == 0)
                && *old(used) == *final(used) && *old(head) == *final(head),
            Step::Prefix(start, n) => !exhausted && n <= request && start + n <= cap && (n == 0) == (request == 0)
                && (if write {
                    *final(used) == *old(used) + n && *final(head) == *old(head)
                    && (n > 0 ==> !closed && start == at(cap as int, *old(head) as int, *old(used) as int))
                } else {
                    *final(used) + n == *old(used)
                    && (n > 0 ==> start == *old(head))
                    && *final(head) == at(cap as int, *old(head) as int, n as int)
                }),
        },
))]
fn prefix(
    cap: usize,
    head: &mut usize,
    used: &mut usize,
    write: bool,
    closed: bool,
    request: usize,
    exhausted: bool,
) -> Step {
    let room = if write { cap - *used } else { *used };
    if request != 0 && !closed && room == 0 {
        return Step::Wait;
    }
    if exhausted {
        return Step::Yield;
    }
    if request == 0 {
        return Step::Prefix(0, 0);
    }
    if closed && (write || *used == 0) {
        return Step::Closed;
    }
    let offset = if !write {
        *head
    } else if *used >= cap - *head {
        *used - (cap - *head)
    } else {
        *head + *used
    };
    let limit = if request < room { request } else { room };
    let n = if limit < cap - offset {
        limit
    } else {
        cap - offset
    };
    if write {
        *used += n;
    } else {
        *used -= n;
        *head = if offset + n == cap { 0 } else { offset + n };
    }
    Step::Prefix(offset, n)
}
