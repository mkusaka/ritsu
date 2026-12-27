// The cursor names the next tick. Wrap by subtraction so that even
// near u64::MAX a valid deadline never needs now + width.
#[cfg_attr(verus_only, verus_spec(r =>
    requires cursor < width, delta <= width,
    ensures r < width, r == at(cursor as int, width as int, delta as int),
))]
fn bucket(cursor: usize, width: usize, delta: usize) -> usize {
    let tail = width - cursor;
    if delta < tail {
        cursor + delta
    } else {
        delta - tail
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires cursor < width,
    ensures r.is_some() == admitted(now, deadline, width),
        r.is_some() ==> r.unwrap() < width &&
            r.unwrap() == at(cursor as int, width as int, deadline - now - 1),
))]
fn schedule(now: u64, deadline: u64, cursor: usize, width: usize) -> Option<usize> {
    if deadline <= now || deadline - now > width as u64 {
        None
    } else {
        Some(bucket(cursor, width, (deadline - now - 1) as usize))
    }
}

#[cfg_attr(verus_only, verus_verify)]
enum Migration {
    Later,
    Due,
    Near(usize),
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires cursor < width,
    ensures match out {
        Migration::Due => tick <= now,
        Migration::Later => tick > now && tick - now > width,
        Migration::Near(i) => admitted(now, tick, width) && i < width
            && i == at(cursor as int, width as int, tick - now - 1),
    },
))]
fn migration(now: u64, tick: u64, cursor: usize, width: usize) -> Migration {
    if tick <= now {
        Migration::Due
    } else {
        match schedule(now, tick, cursor, width) {
            None => Migration::Later,
            Some(index) => Migration::Near(index),
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires cursor < width, index < width,
    ensures 1 <= r <= width, at(cursor as int, width as int, r - 1) == index,
        r == if index >= cursor { index - cursor + 1 } else { width - cursor + index + 1 },
))]
fn distance(cursor: usize, width: usize, index: usize) -> usize {
    if index >= cursor {
        index - cursor + 1
    } else {
        width - cursor + index + 1
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires c < w, n <= w,
    ensures c <= r.0 <= w, r.1 <= c, r.0 - c + r.1 == n, r.1 > 0 ==> r.0 == w,
))]
fn ranges(c: usize, w: usize, n: usize) -> (usize, usize) {
    let first = if n < w - c { n } else { w - c };
    (c + first, n - first)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires lo < 64, 0 < hi <= 64,
    ensures r == bits & (u64::MAX << lo) & (u64::MAX >> (64 - hi)),
))]
fn mask(bits: u64, lo: usize, hi: usize) -> u64 {
    bits & (u64::MAX << lo) & (u64::MAX >> (64 - hi))
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r <= width, r == if now >= target { 0 }
        else if target - now >= width { width as int } else { target - now },
))]
fn visits(now: u64, target: u64, width: usize) -> usize {
    if target <= now {
        0
    } else if target - now >= width as u64 {
        width
    } else {
        (target - now) as usize
    }
}
