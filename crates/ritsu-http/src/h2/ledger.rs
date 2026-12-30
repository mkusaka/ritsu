//! One reservation's contributions. Do not read three shared counters as
//! one snapshot: other connections and streams can reserve between steps.
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) const MIB: usize = 1_048_576;

#[cfg_attr(verus_only, verus_spec(r => ensures
    r.is_some() == (used + n <= limit), r.is_some() ==> r.unwrap() == used + n,
))]
pub(super) fn add(used: usize, n: usize, limit: usize) -> Option<usize> {
    let total = used.checked_add(n)?;
    if total <= limit {
        Some(total)
    } else {
        None
    }
}

#[cfg(verus_only)]
verus! {
// Net contribution of this caller's successful atomic operations, not a load.
pub(super) uninterp spec fn net<C>(c: C) -> int;
pub(super) uninterp spec fn charges<C>(c: C) -> Seq<(usize, usize)>;
pub(super) uninterp spec fn refunds<C>(c: C) -> Seq<usize>;
pub(super) open spec fn transaction<C>(a: C, b: C, limit: usize, n: usize, held: bool) -> bool {
    if held {
        charges(b) == charges(a).push((limit, n)) && refunds(b) == refunds(a)
    } else {
        (charges(b) == charges(a) && refunds(b) == refunds(a)) ||
        (charges(b) == charges(a).push((limit, n)) && refunds(b) == refunds(a).push(n))
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) trait Counter: Sized {
    #[cfg_attr(verus_only, verus_spec(ok => ensures
        net(*final(self)) == net(*old(self)) + if ok { n as int } else { 0 },
        charges(*final(self)) == if ok { charges(*old(self)).push((limit, n)) } else { charges(*old(self)) },
        refunds(*final(self)) == refunds(*old(self)),
    ))]
    fn claim(&mut self, n: usize, limit: usize) -> bool;

    #[cfg_attr(verus_only, verus_spec(requires n <= net(*old(self)), ensures
        net(*final(self)) == net(*old(self)) - n,
        charges(*final(self)) == charges(*old(self)), refunds(*final(self)) == refunds(*old(self)).push(n),
    ))]
    fn release(&mut self, n: usize);
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Amount {
    pub(super) n: usize,
    pub(super) output: bool,
}

/// Memory can stay exhausted. Queued output drains as the peer reads.
#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Full {
    Memory,
    Output,
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires 0 <= net(*old(server)), 0 <= net(*old(used)), 0 <= net(*old(queued)),
    ensures r.is_ok() ==> r == Ok::<Amount, Full>(Amount { n, output }),
    // Output: both memory claims succeeded, so only the queue refused.
    match r {
        Err(Full::Output) => output && charges(*final(server)) == charges(*old(server)).push((limit, n))
            && charges(*final(used)) == charges(*old(used)).push((16777216, n)),
        Err(Full::Memory) => charges(*final(used)) == charges(*old(used)) && charges(*final(queued)) == charges(*old(queued)),
        Ok(_) => true,
    },
    transaction(*old(server), *final(server), limit, n, r.is_ok()),
    transaction(*old(used), *final(used), 16777216, n, r.is_ok()),
    transaction(*old(queued), *final(queued), 1048576, n, r.is_ok() && output),
    net(*final(server)) == net(*old(server)) + if r.is_ok() { n as int } else { 0 },
    net(*final(used)) == net(*old(used)) + if r.is_ok() { n as int } else { 0 },
    net(*final(queued)) == net(*old(queued)) + if r.is_ok() && output { n as int } else { 0 },
))]
pub(super) fn reserve<C: Counter>(
    server: &mut C,
    used: &mut C,
    queued: &mut C,
    limit: usize,
    n: usize,
    output: bool,
) -> Result<Amount, Full> {
    if !server.claim(n, limit) {
        return Err(Full::Memory);
    }
    if !used.claim(n, 16 * MIB) {
        server.release(n);
        return Err(Full::Memory);
    }
    let mut amount = Amount { n, output: false };
    if output && !queued.claim(n, MIB) {
        shrink(server, used, queued, &mut amount, 0);
        return Err(Full::Output);
    }
    amount.output = output;
    Ok(amount)
}

#[cfg_attr(verus_only, verus_spec(
    requires n <= old(amount).n,
        old(amount).n <= net(*old(server)), old(amount).n <= net(*old(used)),
        old(amount).output ==> old(amount).n <= net(*old(queued)),
    ensures final(amount).n == n, final(amount).output == old(amount).output,
        charges(*final(server)) == charges(*old(server)), charges(*final(used)) == charges(*old(used)),
        charges(*final(queued)) == charges(*old(queued)),
        refunds(*final(server)) == refunds(*old(server)).push((old(amount).n - n) as usize),
        refunds(*final(used)) == refunds(*old(used)).push((old(amount).n - n) as usize),
        refunds(*final(queued)) == if old(amount).output {
            refunds(*old(queued)).push((old(amount).n - n) as usize)
        } else { refunds(*old(queued)) },
        net(*final(server)) + old(amount).n == net(*old(server)) + n,
        net(*final(used)) + old(amount).n == net(*old(used)) + n,
        net(*final(queued)) == net(*old(queued)) - if old(amount).output { old(amount).n - n } else { 0 },
))]
pub(super) fn shrink<C: Counter>(
    server: &mut C,
    used: &mut C,
    queued: &mut C,
    amount: &mut Amount,
    n: usize,
) {
    let delta = amount.n - n;
    amount.n = n;
    used.release(delta);
    server.release(delta);
    if amount.output {
        queued.release(delta);
    }
}

#[cfg_attr(verus_only, verus_spec(n =>
    requires remaining < *old(end) <= input.len(), *old(end) - remaining <= old(header).len(),
    ensures *final(end) == remaining, n + remaining == *old(end), n <= final(header).len(),
        final(header)@.take(n as int) == input@.subrange(remaining as int, *old(end) as int),
))]
pub(super) fn split_header(
    input: &[u8],
    end: &mut usize,
    remaining: usize,
    header: &mut [u8],
) -> usize {
    let n = *end - remaining;
    header[..n].copy_from_slice(&input[remaining..*end]);
    *end = remaining;
    n
}

// Hand the charge back to the reader, not to the recipient of the Vec.
#[cfg_attr(verus_only, verus_spec(r =>
    requires old(pages)@.len() > 0 ==> *old(offset) <= old(pages)@[0].0.len()
        && *old(through) + old(pages)@[0].0.len() - *old(offset) <= u32::MAX,
    ensures r.is_some() == (old(pages)@.len() > 0),
        r.is_some() ==> ({
            let (page,charge,start,wait) = r.unwrap();
            &&& wait == (!eof && old(pages)@.len() == 1)
            &&& (page,charge) == old(pages)@[0] && start == *old(offset)
            &&& final(pages)@ == old(pages)@.skip(1) && *final(offset) == 0
            &&& *final(through) == *old(through) + page.len() - start
        }),
        r.is_none() ==> final(pages)@ == old(pages)@ && *final(offset) == *old(offset) && *final(through) == *old(through),
))]
pub(super) fn take<T>(
    pages: &mut VecDeque<(Vec<u8>, T)>,
    offset: &mut usize,
    through: &mut u32,
    eof: bool,
) -> Option<(Vec<u8>, T, usize, bool)> {
    let wait = !eof && pages.len() == 1;
    let (page, charge) = pages.pop_front()?;
    let start = *offset;
    *offset = 0;
    *through += (page.len() - start) as u32;
    Some((page, charge, start, wait))
}

#[cfg_attr(verus_only, verus_spec(
    requires len <= old(buf).len(),
    ensures final(buf)@ == replacement@,
        final(pages)@.len() == old(pages)@.len() + 1,
        final(pages)@.drop_last() == old(pages)@,
        final(pages)@.last().0@ == old(buf)@.take(len as int),
        final(pages)@.last().1 == charge,
))]
pub(super) fn install<T>(
    pages: &mut VecDeque<(Vec<u8>, T)>,
    buf: &mut Vec<u8>,
    mut replacement: Vec<u8>,
    len: usize,
    charge: T,
) {
    std::mem::swap(buf, &mut replacement);
    replacement.truncate(len);
    pages.push_back((replacement, charge));
}
