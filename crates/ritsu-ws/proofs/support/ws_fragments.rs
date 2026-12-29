use super::{drain, items, log};
use crate::frame::{self, rules::{self, Frame}, wire, Decoder, Encoder, Event, Limits, Opcode, Role};
use crate::stream::*;
use crate::{text, wire_lemma as header};
use vstd::prelude::*;

verus! {
struct Part {
    fin: bool,
    op: Opcode,
    bytes: Vec<u8>,
    key: Option<[u8;4]>,
}

type Data = Option<(bool,Seq<u8>)>;

// The sender's expectation is defined on the original, unmasked fragments.
spec fn joined(d: Data, p: Part) -> (bool,Seq<u8>) {
    match d {
        Some((t,b)) => (t,b+p.bytes@),
        None => (p.op == Opcode::Text,p.bytes@),
    }
}

spec fn next(d: Data, p: Part) -> (Data,Seq<Item>) {
    let (t,b) = joined(d,p);
    match p.op {
        Opcode::Ping => (d,seq![Item::Ping(p.bytes@)]),
        Opcode::Pong => (d,seq![Item::Pong(p.bytes@)]),
        _ => if p.fin { (None,seq![Item::Data(t,b)]) } else { (Some((t,b)),seq![]) },
    }
}

#[verifier::opaque]
spec fn expected(ps: Seq<Part>) -> (Data,Seq<Item>)
    decreases ps.len(),
{
    if ps.len() == 0 { (None,seq![]) } else {
        let (d,out) = expected(ps.drop_last());
        let (after,events) = next(d,ps.last());
        (after,out+events)
    }
}

spec fn legal(d: Data, p: Part, peer: Role, l: Limits) -> bool {
    &&& p.key.is_some() == (peer == Role::Server)
    &&& p.bytes.len() <= usize::MAX-14 && p.bytes.len() < 9223372036854775808
    &&& if header::control(p.op) {
        p.op != Opcode::Close && p.fin && p.bytes.len() <= 125
    } else {
        let (t,b) = joined(d,p);
        &&& (p.op == Opcode::Continuation) == d.is_some()
        &&& p.bytes.len() <= l.max_frame && b.len() <= l.max_message
        &&& t ==> if p.fin { text::complete(b) } else { text::possible(b) }
    }
}

spec fn aligned(s: State, d: Data, peer: Role, l: Limits) -> bool {
    &&& s.role == peer && s.limits == l && !s.closed
    &&& s.frame.is_none() && s.h == seq![] && s.data == d
    &&& s.size <= l.max_message && (d.is_some() ==> s.size == d.unwrap().1.len())
}

spec fn frame(p: Part) -> Frame {
    Frame { fin:p.fin, opcode:p.op, key:p.key, length:p.bytes.len() as usize, received:0 }
}

spec fn encoded(p: Part) -> Seq<u8> { wire(p.fin,p.op,p.bytes@,p.key) }

proof fn decision(s: State, p: Part, n: int)
    requires aligned(s,s.data,s.role,s.limits), legal(s.data,p,s.role,s.limits),
        1 <= n <= rules::end(encoded(p),s.role),
    ensures ({
        let w = encoded(p);
        header::decide(w.take(n),s.role,s.data.is_some(),s.size,limits(s)) ==
            Ok(if n == rules::end(w,s.role) { Some(frame(p)) } else { None })
    }),
{
    reveal(header::decide);
    crate::recover(p.fin,p.op,p.bytes@,p.key,s.role,s.limits);
    let w = encoded(p);
    let h = w.take(n);
    assert(header::first_error(h[0],s.data.is_some()).is_none());
    if n >= 2 {
        assert(header::second_error(h[1],s.role,p.op).is_none());
        let i = rules::at(w);
        if n >= i {
            assert forall|j:int| 0 <= j < i implies #[trigger] h[j] == w[j] by {}
            header::same_network(h,w,i);
            assert(header::length_error(h[1] & 127u8,rules::length(h),p.op,s.size,limits(s)).is_none());
            if n == rules::end(w,s.role) {
                if let Some(k) = p.key {
                    assert(k@ == w.subrange(i,i+4));
                    assert([h[i],h[i+1],h[i+2],h[i+3]] == k);
                }
            }
        }
    }
}

proof fn admitted(s: State, p: Part)
    requires aligned(s,s.data,s.role,s.limits), legal(s.data,p,s.role,s.limits),
    ensures ({
        let w = encoded(p);
        let h = w.take(rules::end(w,s.role));
        run(s,h) == settle(prepared(s,h,Some(frame(p))))
    }),
{
    crate::recover(p.fin,p.op,p.bytes@,p.key,s.role,s.limits);
    let w = encoded(p);
    let h = w.take(rules::end(w,s.role));
    read(s,h);
    header::prefixes(s.h,h,s.role,s.data.is_some(),s.size,limits(s));
    let (n,d) = scan(s,h);
    assert(n > 0);
    assert(s.h+h.take(n) =~= w.take(n));
    decision(s,p,n);
    assert(n == h.len());
    assert(h.take(n) =~= h);
}

proof fn round_step(s: State, p: Part)
    requires aligned(s,s.data,s.role,s.limits), legal(s.data,p,s.role,s.limits),
    ensures ({
        let t = run(s,encoded(p));
        let (data,out) = next(s.data,p);
        &&& t.state.is_ok() && aligned(t.state.unwrap(),data,s.role,s.limits)
        &&& t.out == out
    }),
{
    crate::recover(p.fin,p.op,p.bytes@,p.key,s.role,s.limits);
    admitted(s,p);
    let w = encoded(p);
    let i = rules::end(w,s.role);
    let h = w.take(i);
    let raw = w.skip(i);
    let a = prepared(s,h,Some(frame(p)));
    reveal(prepared);
    assert(w.take(w.len() as int) =~= w);
    assert(raw =~= w.subrange(i,w.len() as int));
    link(s,w,i,w.len() as int,a);
    assert(key(frame(p))@ =~= rules::key_bytes(w,s.role));
    assert(plain(frame(p),raw) =~= frame::plain(w,s.role));
    reveal(window); reveal(settle); reveal(finish);
    let (t,b) = joined(s.data,p);
    text::classify(b);
    assert(seq![] + p.bytes@ =~= p.bytes@);
    if raw.len() == 0 {
        assert(p.bytes@ =~= seq![]);
        if let Some((_,prev)) = s.data { assert(prev+p.bytes@ =~= prev); }
    }
}

fn fragments(peer: Role, limits: Limits, ps: &[Part]) -> (events: Vec<Event>)
    requires forall|j:int| 0 <= j < ps.len() ==> legal(expected(ps@.take(j)).0,#[trigger] ps@[j],peer,limits),
    ensures items(events@) == expected(ps@).1,
{
    let sender = match peer { Role::Client => Role::Server, Role::Server => Role::Client };
    let mut enc = Encoder::new(sender);
    let mut dec = Decoder::new(peer,limits);
    let mut events = Vec::new();
    let mut i = 0usize;
    proof { reveal(expected); assert(items(events@) =~= seq![]); }
    while i < ps.len()
        invariant i <= ps.len(), enc.side() != peer, !enc.stopped(), dec.wf(), dec.failed().is_none(),
            aligned(dec.state(),expected(ps@.take(i as int)).0,peer,limits),
            enc.fragmented() == dec.state().data.is_some(), items(events@) == expected(ps@.take(i as int)).1,
            forall|j:int| 0 <= j < ps.len() ==> legal(expected(ps@.take(j)).0,#[trigger] ps@[j],peer,limits),
        decreases ps.len()-i,
    {
        let p = &ps[i];
        let mut buf = Vec::new();
        let sent = enc.encode(p.fin,p.op,p.bytes.as_slice(),p.key,&mut buf);
        assert(sent.is_ok());
        assert(buf@ =~= encoded(*p));
        let ghost before = dec.state();
        proof { round_step(before,*p); }
        let (_,error) = drain(&mut dec,buf.as_mut_slice(),&mut events);
        proof {
            reveal(expected);
            let prefix = ps@.take(i+1);
            assert(prefix.drop_last() =~= ps@.take(i as int));
            assert(prefix.last() == *p);
            assert(error.is_none());
            assert(log(&dec,events@).state == run(before,encoded(*p)).state);
        }
        i += 1;
    }
    assert(ps@.take(i as int) =~= ps@);
    events
}
}
