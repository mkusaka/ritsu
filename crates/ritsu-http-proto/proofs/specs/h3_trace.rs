use super::*;
use h3::streams::{peer, request, Peer, Request, Stage};

verus! {
type Event = (u64,Seq<u8>,Option<u64>);
struct Trace { end: State, events: Seq<Event>, rest: Seq<u8> }

spec fn prepend(e: Event, x: Trace) -> Trace {
    Trace { end:x.end, events:seq![e] + x.events, rest:x.rest }
}
spec fn metadata(m: Seq<Option<u64>>, pos: nat) -> Option<u64> {
    if pos < m.len() { m[pos as int] } else { None }
}
// Metadata is indexed by complete frame, not by number of retries.
spec fn drain(q: State, s: Seq<u8>, m: Seq<Option<u64>>, pos: nat) -> Trace
    decreases s.len(),
{
    let (next,result) = read(q,s,metadata(m,pos));
    match result {
        Ok(Some((t,b,p,left))) if left.len() < s.len() =>
            prepend((t,b,p),drain(next,left,m,pos+1)),
        _ => Trace { end:next, events:Seq::empty(), rest:s },
    }
}

proof fn progress(q: State, s: Seq<u8>, length: Option<u64>)
    ensures match read(q,s,length).1 {
        Ok(Some((_,_,_,left))) => left.len() < s.len() && left == s.skip(s.len()-left.len()),
        Ok(None) => read(q,s,length).0 == q && s.len() < 1048592,
        Err(e) => read(q,s,length).0 == State::Failed(e),
    },
{
    if ready(s) && ready(tail(s)) {
        nonnegative(tail(s).take(span(tail(s))));
        let n = value(tail(s));
        if n <= tail(tail(s)).len() {
            let left = tail(tail(s)).skip(n);
            assert(left =~= s.skip(s.len()-left.len()));
        }
    }
}

// Execute the actual receivers to exhaustion. Only this proof client collects
// a ghost trace; neither production machine allocates an event log.
enum Reader { Control(Peer), Request(Request) }
spec fn view(r: Reader) -> State {
    match r { Reader::Control(c) => peer(c), Reader::Request(q) => request(q) }
}
fn walk<'a>(r: &mut Reader, s: &'a [u8], m: &[Option<u64>], pos: usize)
    -> (out: (&'a [u8],Ghost<Seq<Event>>))
    requires pos + s.len() <= usize::MAX, *old(r) is Control ==> m.len() == 0,
    ensures drain(view(*old(r)),s@,m@,pos as nat) ==
        (Trace { end:view(*final(r)), events:out.1@, rest:out.0@ }),
    decreases s.len(),
{
    let ghost q = view(*r);
    let length = if pos < m.len() { m[pos] } else { None };
    proof { progress(q,s@,length); }
    let step = match r {
        Reader::Control(c) => c.control(s),
        Reader::Request(req) => req.receive(s,length),
    };
    if let Ok(Some((f,left))) = step {
        let (rest,events) = walk(r,left,m,pos+1);
        (rest,Ghost(seq![(f.kind,f.payload@,f.parameter)] + events@))
    } else {
        (s,Ghost(Seq::empty()))
    }
}

// Arbitrary split, including errors: the offending frame stays unconsumed
// and a failed machine remains failed. Iterate this equality for any cuts.
proof fn split(q: State, a: Seq<u8>, b: Seq<u8>, m: Seq<Option<u64>>, pos: nat)
    ensures ({
        let x = drain(q,a,m,pos);
        let y = drain(x.end,x.rest+b,m,pos+x.events.len());
        drain(q,a+b,m,pos) == (Trace { end:y.end, events:x.events+y.events, rest:y.rest })
    }),
    decreases a.len(),
{
    let len = metadata(m,pos);
    progress(q,a,len);
    packet_extension(a,b);
    let (next,result) = read(q,a,len);
    if let Ok(Some((t,data,p,left))) = result {
        assert(read(q,a+b,len) == (next,Ok(Some((t,data,p,left+b)))));
        split(next,left,b,m,pos+1);
        let x = drain(next,left,m,pos+1);
        let y = drain(x.end,x.rest+b,m,pos+1+x.events.len());
        let e = seq![(t,data,p)];
        assert(e + (x.events + y.events) =~= (e + x.events) + y.events);
    } else if let Err(e) = result {
        assert(read(q,a+b,len) == (State::Failed(e),Err(e)));
    }
}

// Relate an arbitrary accepted prefix to the request grammar independently
// of the receiver's update code. Count exactly the DATA bytes, not headers.
spec fn data_bytes(events: Seq<Event>) -> int decreases events.len() {
    if events.len() == 0 { 0 } else {
        (if events[0].0 == 0 { events[0].1.len() as int } else { 0 }) + data_bytes(events.drop_first())
    }
}
spec fn grammar(stage: Stage, events: Seq<Event>, end: Stage) -> bool decreases events.len() {
    if events.len() == 0 { stage == end }
    else {
        let t = events[0].0;
        let rest = events.drop_first();
        if extension(t) { grammar(stage,rest,end) }
        else if stage == Stage::Initial && t == 1 { grammar(Stage::Body,rest,end) }
        else if stage == Stage::Body && t == 1 { grammar(Stage::Trailers,rest,end) }
        else if stage == Stage::Body && t == 0 { grammar(Stage::Body,rest,end) }
        else { false }
    }
}
proof fn request_history(stage: Stage, expected: Option<u64>, total: u64,
    s: Seq<u8>, m: Seq<Option<u64>>, pos: nat)
    requires stage != Stage::Delivered, total <= 1048576, stage == Stage::Initial ==> total == 0,
    ensures ({
        let x = drain(State::Request(stage,expected,total),s,m,pos);
        match x.end {
            State::Request(last,len,count) => {
                &&& grammar(stage,x.events,last)
                &&& count == total + data_bytes(x.events) && count <= 1048576
                &&& last != Stage::Delivered
                &&& stage != Stage::Initial ==> len == expected
            },
            State::Failed(_) => true,
            _ => false,
        }
    }),
    decreases s.len(),
{
    let q = State::Request(stage,expected,total);
    let h = metadata(m,pos);
    progress(q,s,h);
    let (next,r) = read(q,s,h);
    if let Ok(Some((t,b,p,left))) = r {
        if let State::Request(mid,len,count) = next {
            request_history(mid,len,count,left,m,pos+1);
            let x = drain(q,s,m,pos);
            assert(x.events.drop_first() =~= drain(next,left,m,pos+1).events);
            assert(x.events[0] == (t,b,p));
        }
    }
}

// Registrations cannot disappear; once SETTINGS has committed it cannot
// be replayed. A subsequent GOAWAY can only decrease the accepted bound.
proof fn control_from(q: State, s: Seq<u8>, pos: nat)
    requires q is Control,
    ensures match (q,drain(q,s,Seq::empty(),pos).end) {
        (State::Control(c,e,d,seen,g,m),State::Control(c2,e2,d2,seen2,g2,m2)) => {
            &&& c == c2 && e == e2 && d == d2
            &&& seen ==> seen2
            &&& g.is_some() ==> g2.is_some() && g2.unwrap() <= g.unwrap()
            &&& m.is_some() ==> m2.is_some() && m2.unwrap() >= m.unwrap()
        },
        (_,State::Failed(_)) => true, _ => false,
    },
    decreases s.len(),
{
    progress(q,s,None);
    let (next,r) = read(q,s,None);
    if let Ok(Some((_,_,_,left))) = r { control_from(next,left,pos+1); }
}

spec fn sealed(q: State) -> bool {
    q is Failed || matches!(q,State::Request(Stage::Delivered,_,_))
}
// Inductive over any interleaving of receive and finish calls, including
// failed calls, retries after FIN and an additional stream of bytes.
proof fn delivery(q: State, s: Seq<u8>, length: Option<u64>, partial: bool)
    ensures
        sealed(q) ==> sealed(read(q,s,length).0),
        sealed(q) ==> sealed(finish(q,partial).0) && finish(q,partial).1 != Ok(true),
        finish(q,partial).1 == Ok(true) ==> !sealed(q) && sealed(finish(q,partial).0) && !partial
            && match q {
                State::Request(stage,expected,total) => (stage == Stage::Body || stage == Stage::Trailers)
                    && (expected.is_none() || expected == Some(total)),
                _ => false,
            },
{}

proof fn opening_split(q: State, a: Seq<u8>, b: Seq<u8>)
    ensures match register(q,a).1 {
        Ok(None) => register(q,a).0 == q && a.len() < 8,
        Err(e) => register(q,a+b) == (State::Failed(e),Err(e)) || q is Request,
        Ok(Some((role,rest))) => register(q,a+b) == (register(q,a).0,Ok(Some((role,rest+b)))),
    },
{
    if ready(a) { integer_extension(a,b); }
}
}
