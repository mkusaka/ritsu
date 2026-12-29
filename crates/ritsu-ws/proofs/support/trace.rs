use crate::frame::*;
use crate::stream::*;
use vstd::prelude::*;
#[path = "ws_fragments.rs"]
mod fragments;

verus! {
spec fn items(v: Seq<Event>) -> Seq<Item> {
    Seq::new(v.len(), |i:int| item(v[i]))
}

spec fn log(d: &Decoder, v: Seq<Event>) -> Trace {
    Trace { state: match d.failed() { Some(e) => Err(e), None => Ok(d.state()) }, out: items(v) }
}

proof fn compose(t: Trace, a: Seq<u8>, b: Seq<u8>)
    ensures resume(t,a+b) == resume(resume(t,a),b),
{
    if let Ok(s) = t.state {
        join(s,a,b);
        let u = run(s,a);
        let v = run(u.state.unwrap(),b);
        assert(t.out+(u.out+v.out) =~= (t.out+u.out)+v.out);
    }
}

proof fn identity(t: Trace)
    ensures resume(t,seq![]) == t,
{
    reveal(run);
    assert(t.out+seq![] =~= t.out);
}

// Sum only counts the API actually returned. In particular Err has no count.
fn drain(d: &mut Decoder, input: &mut [u8], events: &mut Vec<Event>) -> (r: (usize, Option<ProtocolError>))
    requires old(d).wf(), old(d).failed().is_none(),
    ensures
        log(final(d),final(events)@) == resume(log(old(d),old(events)@),old(input)@),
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
    let ghost w = input@;
    let ghost initial = log(d,events@);
    proof { identity(initial); assert(w.take(0) =~= seq![]); }
    let mut offset = 0usize;
    while offset < input.len()
        invariant
            d.wf(), d.failed().is_none(), d.bounds() == old(d).bounds(),
            offset <= input.len() == old(input).len(),
            w == old(input)@, initial == log(old(d),old(events)@),
            input@.skip(offset as int) == w.skip(offset as int),
            log(d,events@) == resume(initial,w.take(offset as int)),
            old(events).len() <= events.len() <= old(events).len() + offset,
            events@.take(old(events).len() as int) == old(events)@,
            old(d).stopped() ==> d.stopped() && events@ == old(events)@,
            forall|i: int| old(events).len() <= i < events.len() ==>
                (#[trigger] events@[i]).bounded(old(d).bounds().max_message) &&
                (events@[i] is Close ==> i + 1 == events.len() && d.stopped()),
        decreases input.len() - offset,
    {
        let ghost i = offset as int;
        let ghost prior = events@;
        let ghost before = log(d,prior);
        proof {
            compose(initial,w.take(i),w.skip(i));
            assert(w.take(i)+w.skip(i) =~= w);
            assert(items(prior)+seq![] =~= items(prior));
        }
        let rest = &mut input[offset..];
        let result = d.decode(rest);
        let ghost after = rest@;
        match result {
            Err(e) => return (offset, Some(e)),
            Ok((n, event)) => {
                offset += n;
                if let Some(e) = event {
                    events.push(e);
                    assert(events@.take(old(events).len() as int) =~= old(events)@);
                    assert(items(events@) =~= items(prior)+seq![item(e)]);
                }
                proof {
                    let b = w.skip(i).take(n as int);
                    compose(initial,w.take(i),b);
                    assert(w.take(i)+b =~= w.take(offset as int));
                    assert(log(d,events@) == resume(before,b));
                    assert(after.skip(n as int) == w.skip(i).skip(n as int));
                    assert(w.skip(i).skip(n as int) =~= w.skip(offset as int));
                    assert(input@.skip(offset as int) =~= after.skip(n as int));
                }
            }
        }
    }
    assert(w.take(offset as int) =~= w);
    (offset, None)
}

fn split_total(role: Role, limits: Limits, a: &mut [u8], b: &mut [u8], cut: usize)
    requires old(a)@ == old(b)@, cut <= old(a).len(),
{
    let mut whole = Decoder::new(role, limits);
    let mut parts = Decoder::new(role, limits);
    let mut x = Vec::new();
    let mut y = Vec::new();
    assert(log(&whole,x@) == log(&parts,y@));
    proof {
        compose(log(&whole,x@),a@.take(cut as int),a@.skip(cut as int));
        assert(a@.take(cut as int)+a@.skip(cut as int) =~= a@);
    }
    let (n, error) = drain(&mut whole, a, &mut x);
    let (l, first) = drain(&mut parts, &mut b[..cut], &mut y);
    if let Some(e) = first {
        assert(error == Some(e) && items(x@) == items(y@));
        let repeated = parts.decode(&mut b[cut..]);
        assert(repeated == Err::<(usize, Option<Event>), ProtocolError>(e));
    } else {
        let (r, second) = drain(&mut parts, &mut b[cut..], &mut y);
        assert(error == second && items(x@) == items(y@));
        assert(log(&whole,x@) == log(&parts,y@));
        assert(error.is_none() && second.is_none() ==> l + r == n);
        assert(l + r <= old(a).len() && y.len() <= l + r);
    }
}

// No bound on the number of pieces, or on the sum of their lengths.
#[verifier::opaque]
spec fn wire_bytes(v: Seq<Vec<u8>>) -> Seq<u8>
    decreases v.len(),
{
    if v.len() == 0 { seq![] } else { wire_bytes(v.drop_last()) + v.last()@ }
}

fn pieces(d: &mut Decoder, v: &mut [Vec<u8>], events: &mut Vec<Event>) -> (error: Option<ProtocolError>)
    requires old(d).wf(), old(d).failed().is_none(),
    ensures final(d).failed() == error,
        log(final(d),final(events)@) == resume(log(old(d),old(events)@),wire_bytes(old(v)@)),
{
    let ghost initial = log(d,events@);
    proof { reveal(wire_bytes); identity(initial); }
    let mut error: Option<ProtocolError> = None;
    let mut i = 0usize;
    while i < v.len()
        invariant i <= v.len() == old(v).len(), d.failed() == error, d.failed().is_none() ==> d.wf(),
            forall|j:int| i <= j < v.len() ==> #[trigger] v@[j] == old(v)@[j],
            log(d,events@) == resume(initial,wire_bytes(old(v)@.take(i as int))),
        decreases v.len()-i,
    {
        proof {
            reveal(wire_bytes);
            let p = old(v)@.take(i+1);
            assert(p.drop_last() =~= old(v)@.take(i as int));
            assert(p.last() == v@[i as int]);
            compose(initial,wire_bytes(p.drop_last()),p.last()@);
        }
        if error.is_none() {
            let (_,e) = drain(d,v[i].as_mut_slice(),events);
            error = e;
        }
        i += 1;
    }
    assert(old(v)@.take(i as int) =~= old(v)@);
    error
}

fn any_split(role: Role, limits: Limits, a: &mut [Vec<u8>], b: &mut [Vec<u8>])
    requires wire_bytes(old(a)@) == wire_bytes(old(b)@),
{
    let mut whole = Decoder::new(role,limits);
    let mut parts = Decoder::new(role,limits);
    let mut x = Vec::new();
    let mut y = Vec::new();
    assert(log(&whole,x@) == log(&parts,y@));
    let e = pieces(&mut whole,a,&mut x);
    let f = pieces(&mut parts,b,&mut y);
    assert(e == f);
    assert(items(x@) == items(y@));
    assert(e.is_none() ==> whole.state() == parts.state());
}
}
