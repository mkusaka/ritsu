use crate::frame::*;
use vstd::prelude::*;

verus! {
// Sum only counts the API actually returned. In particular Err has no count.
fn drain(d: &mut Decoder, input: &mut [u8], events: &mut Vec<Event>) -> (r: (usize, Option<ProtocolError>))
    requires old(d).wf(), old(d).failed().is_none(),
    ensures
        r.0 <= old(input).len(), final(d).failed() == r.1,
        r.1.is_none() ==> r.0 == old(input).len() && final(d).wf(),
        final(d).bounds() == old(d).bounds(),
        old(events).len() <= final(events).len() <= old(events).len() + r.0,
        final(events)@.take(old(events).len() as int) == old(events)@,
        old(d).stopped() ==> final(events)@ == old(events)@ && final(d).stopped() && r.1.is_none(),
        forall|i: int| old(events).len() <= i < final(events).len() ==>
            (#[trigger] final(events)@[i]).bounded(old(d).bounds().max_message) &&
            (final(events)@[i] is Close ==> i + 1 == final(events).len() && final(d).stopped() && r.1.is_none()),
{
    let mut offset = 0usize;
    while offset < input.len()
        invariant
            d.wf(), d.failed().is_none(), d.bounds() == old(d).bounds(),
            offset <= input.len() == old(input).len(),
            old(events).len() <= events.len() <= old(events).len() + offset,
            events@.take(old(events).len() as int) == old(events)@,
            old(d).stopped() ==> d.stopped() && events@ == old(events)@,
            forall|i: int| old(events).len() <= i < events.len() ==>
                (#[trigger] events@[i]).bounded(old(d).bounds().max_message) &&
                (events@[i] is Close ==> i + 1 == events.len() && d.stopped()),
        decreases input.len() - offset,
    {
        match d.decode(&mut input[offset..]) {
            Err(e) => return (offset, Some(e)),
            Ok((n, event)) => {
                offset += n;
                if let Some(e) = event {
                    events.push(e);
                    assert(events@.take(old(events).len() as int) =~= old(events)@);
                }
            }
        }
    }
    (offset, None)
}

fn split_total(role: Role, limits: Limits, a: &mut [u8], b: &mut [u8], cut: usize)
    requires old(a)@ == old(b)@, cut <= old(a).len(),
{
    let mut whole = Decoder::new(role, limits);
    let mut parts = Decoder::new(role, limits);
    let mut x = Vec::new();
    let mut y = Vec::new();
    let (n, error) = drain(&mut whole, a, &mut x);
    let (l, first) = drain(&mut parts, &mut b[..cut], &mut y);
    if let Some(e) = first {
        let repeated = parts.decode(&mut b[cut..]);
        assert(repeated == Err::<(usize, Option<Event>), ProtocolError>(e));
    } else {
        let (r, second) = drain(&mut parts, &mut b[cut..], &mut y);
        assert(error.is_none() && second.is_none() ==> l + r == n);
        assert(l + r <= old(a).len() && y.len() <= l + r);
    }
}
}
