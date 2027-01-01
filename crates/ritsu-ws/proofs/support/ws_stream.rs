use crate::frame::{rules::Frame, Event, Limits, Opcode, ProtocolError as Error, Role};
use crate::{text, wire_lemma as header, Message};
use vstd::prelude::*;
use vstd::utf8::{encode_utf8, valid_utf8};

verus! {
// Text includes the pending bytes. Neither the division into complete characters
// and tail, nor the allocation or unused header bytes, enters the comparison.
pub struct State {
    pub role: Role,
    pub limits: Limits,
    pub h: Seq<u8>,
    pub frame: Option<Frame>,
    pub size: usize,
    pub data: Option<(bool, Seq<u8>)>,
    pub ctrl: Seq<u8>,
    pub closed: bool,
}

pub enum Item {
    Data(bool, Seq<u8>),
    Ping(Seq<u8>),
    Pong(Seq<u8>),
    Close(Option<(u16, Seq<u8>)>),
}

pub open spec fn item(e: Event) -> Item {
    match e {
        Event::Message(Message::Text(t)) => Item::Data(true, encode_utf8(t@)),
        Event::Message(Message::Binary(b)) => Item::Data(false, b@),
        Event::Ping(b) => Item::Ping(b@),
        Event::Pong(b) => Item::Pong(b@),
        Event::Close(None) => Item::Close(None),
        Event::Close(Some(c)) => Item::Close(Some((c.status().wire(), c.bytes()))),
    }
}

pub struct Trace {
    pub state: Result<State, Error>,
    pub out: Seq<Item>,
}

pub open spec fn quiet(s: State) -> Trace { Trace { state: Ok(s), out: seq![] } }
pub open spec fn bad(e: Error) -> Trace { Trace { state: Err(e), out: seq![] } }
pub open spec fn emit(s: State, e: Item) -> Trace { Trace { state: Ok(s), out: seq![e] } }
pub open spec fn observe(s: State, e: Option<Event>) -> Trace {
    match e { Some(x) => emit(s, item(x)), None => quiet(s) }
}

#[verifier::opaque]
pub(crate) open spec fn close(b: Seq<u8>) -> Result<Option<(u16, Seq<u8>)>, Error> {
    if b.len() == 0 { Ok(None) } else if b.len() == 1 { Err(Error::TruncatedCloseCode) } else {
        let n = b[0]*256 + b[1];
        if !(1000 <= n <= 1003 || 1007 <= n <= 1014 || 3000 <= n <= 4999) { Err(Error::InvalidCloseCode(n as u16)) }
        else if !valid_utf8(b.skip(2)) { Err(Error::InvalidUtf8) }
        else { Ok(Some((n as u16,b.skip(2)))) }
    }
}

#[verifier::opaque]
pub(crate) open spec fn finish(s: State, fin: bool, op: Opcode) -> Trace {
    match op {
        Opcode::Ping => emit(State { ctrl: seq![], ..s }, Item::Ping(s.ctrl)),
        Opcode::Pong => emit(State { ctrl: seq![], ..s }, Item::Pong(s.ctrl)),
        Opcode::Close => match close(s.ctrl) {
            Err(e) => bad(e),
            Ok(c) => emit(State { closed: true, data: None, ..s }, Item::Close(c)),
        },
        _ => if !fin || s.data.is_none() { quiet(s) } else {
            let (t,b) = s.data.unwrap();
            if t && !text::complete(b) { bad(Error::InvalidUtf8) }
            else { emit(State { data: None, ..s }, Item::Data(t,b)) }
        },
    }
}

// A completed frame is settled on its last wire byte, including a header
// announcing an empty body. It never needs another input byte to fire.
#[verifier::opaque]
pub(crate) open spec fn settle(s: State) -> Trace {
    match s.frame {
        Some(f) if f.received == f.length => finish(State { frame: None, h: seq![], ..s }, f.fin, f.opcode),
        _ => quiet(s),
    }
}

pub(crate) open spec fn key(f: Frame) -> [u8;4] {
    match f.key { Some(k) => k, None => [0u8,0,0,0] }
}

pub(crate) open spec fn plain(f: Frame, w: Seq<u8>) -> Seq<u8> {
    Seq::new(w.len(), |i: int| w[i] ^ key(f)@[(f.received+i)%4])
}

pub(crate) open spec fn appended(s: State, b: Seq<u8>) -> State {
    let f = s.frame.unwrap();
    let (t,old) = s.data.unwrap();
    let ctrl = header::control(f.opcode);
    State {
        frame: Some(Frame { received: (f.received+b.len()) as usize, ..f }),
        ctrl: if ctrl { s.ctrl+b } else { s.ctrl },
        data: if ctrl { s.data } else { Some((t,old+b)) },
        ..s
    }
}

pub(crate) open spec fn accepts(s: State, b: Seq<u8>) -> bool {
    let (t,old) = s.data.unwrap();
    header::control(s.frame.unwrap().opcode) || !t || text::possible(old+b)
}

#[verifier::opaque]
pub(crate) open spec fn window(s: State, w: Seq<u8>) -> Trace {
    let b = plain(s.frame.unwrap(),w);
    if w.len() == 0 { settle(s) }
    else if accepts(s,b) { settle(appended(s,b)) } else { bad(Error::InvalidUtf8) }
}

pub(crate) open spec fn limits(s: State) -> (usize,usize) { (s.limits.max_frame,s.limits.max_message) }

#[verifier::opaque]
pub(crate) open spec fn prepared(s: State, h: Seq<u8>, f: Option<Frame>) -> State {
    State {
        h, frame: f, size: header::charged(Ok(f),s.size),
        data: match f {
            Some(x) if x.opcode == Opcode::Text || x.opcode == Opcode::Binary => Some((x.opcode == Opcode::Text,seq![])),
            _ => s.data,
        },
        ctrl: if f.is_some() && header::control(f.unwrap().opcode) { seq![] } else { s.ctrl },
        ..s
    }
}

#[verifier::opaque]
pub(crate) open spec fn byte(s: State, x: u8) -> Trace {
    if s.closed { quiet(s) }
    else if s.frame.is_some() { window(s,seq![x]) }
    else {
        let h = s.h.push(x);
        match header::decide(h,s.role,s.data.is_some(),s.size,limits(s)) {
            Err(e) => bad(e),
            Ok(f) => settle(prepared(s,h,f)),
        }
    }
}

pub(crate) open spec fn prepend(out: Seq<Item>, t: Trace) -> Trace {
    Trace { out: out + t.out, ..t }
}

pub closed spec fn extend(t: Trace, x: u8) -> Trace {
    match t.state { Err(_) => t, Ok(s) => prepend(t.out,byte(s,x)) }
}

#[verifier::opaque]
pub open spec fn run(s: State, w: Seq<u8>) -> Trace
    decreases w.len(),
{
    if w.len() == 0 { quiet(s) } else { extend(run(s,w.drop_last()),w.last()) }
}

pub(crate) open spec fn resume(t: Trace, w: Seq<u8>) -> Trace {
    match t.state { Err(_) => t, Ok(s) => prepend(t.out,run(s,w)) }
}

pub(crate) proof fn join(s: State, a: Seq<u8>, b: Seq<u8>)
    ensures run(s,a+b) == resume(run(s,a),b),
    decreases b.len(),
{
    reveal(run);
    let t = run(s,a);
    if b.len() == 0 {
        assert(a+b =~= a);
        assert(t.out + Seq::empty() =~= t.out);
    } else {
        assert((a+b).drop_last() =~= a+b.drop_last());
        assert((a+b).last() == b.last());
        join(s,a,b.drop_last());
        let u = run(t.state.unwrap(),b.drop_last());
        let v = byte(u.state.unwrap(),b.last());
        assert((t.out+u.out)+v.out =~= t.out+(u.out+v.out));
    }
}

pub(crate) open spec fn scan(s: State, w: Seq<u8>) -> (int,header::Decision) {
    header::scan(s.h,w,s.role,s.data.is_some(),s.size,limits(s))
}

// The production reader stops on the first decisive byte. Each preceding
// byte changes only the live header prefix.
pub(crate) proof fn read(s: State, w: Seq<u8>)
    requires !s.closed, s.frame.is_none(),
    ensures ({
        let (n,d) = scan(s,w);
        &&& 0 <= n <= w.len()
        &&& run(s,w.take(n)) == match d {
            Err(e) => bad(e),
            Ok(f) => settle(prepared(s,s.h+w.take(n),f)),
        }
        &&& n > 0 ==> run(s,w.take(n-1)).out.len() == 0
        &&& d.is_err() ==> run(s,w) == bad(d.unwrap_err())
    }),
    decreases w.len(),
{
    reveal(header::scan); reveal(run); reveal(prepared); reveal(settle); reveal(byte);
    header::prefixes(s.h,w,s.role,s.data.is_some(),s.size,limits(s));
    let (n,d) = scan(s,w);
    assert(w.take(w.len() as int) =~= w);
    if w.len() == 0 {
        assert(s.h+w =~= s.h);
    } else {
        let a = w.drop_last();
        read(s,a);
        let (m,p) = scan(s,a);
        assert(w.take(m) =~= a.take(m));
        if m > 0 { assert(w.take(m-1) =~= a.take(m-1)); }
        if p == Ok(None::<Frame>) {
            header::prefixes(s.h,a,s.role,s.data.is_some(),s.size,limits(s));
            assert(a.take(m) =~= a);
            assert(w.take(n-1) =~= a);
            assert((s.h+a).push(w.last()) =~= s.h+w);
            let t = byte(State { h: s.h+a, ..s },w.last());
            assert(seq![] + t.out =~= t.out);
        }
    }
    if d.is_err() {
        assert(w.take(n)+w.skip(n) =~= w);
        join(s,w.take(n),w.skip(n));
    }
}

proof fn impossible(a: Seq<u8>, b: Seq<u8>)
    requires !text::possible(a),
    ensures !text::possible(a+b),
{
    text::classify(a); text::classify(a+b);
    if text::possible(a+b) {
        let t = choose|t: Seq<u8>| #[trigger] valid_utf8(a+b+t);
        assert(a+b+t =~= a+(b+t));
        assert(valid_utf8(a+(b+t)));
    }
}

// The last byte uses the accumulated offset. A shorter invalid prefix
// cannot turn into a successful append by offering more bytes at once.
pub(crate) proof fn payload(s: State, w: Seq<u8>)
    requires !s.closed, s.frame.is_some(), 0 < w.len(),
        s.frame.unwrap().received + w.len() <= s.frame.unwrap().length,
    ensures run(s,w) == window(s,w),
    decreases w.len(),
{
    reveal(run); reveal(byte); reveal(window); reveal(settle);
    let f = s.frame.unwrap();
    let a = w.drop_last();
    let b = seq![w.last()];
    if a.len() == 0 {
        assert(w =~= b);
        assert(seq![] + window(s,w).out =~= window(s,w).out);
    } else {
        payload(s,a);
        let x = plain(f,a);
        let mid = appended(s,x);
        let y = plain(mid.frame.unwrap(),b);
        assert(plain(f,w) =~= x+y);
        assert((s.ctrl+x)+y =~= s.ctrl+(x+y));
        let prev = s.data.unwrap().1;
        assert((prev+x)+y =~= prev+(x+y));
        assert(appended(mid,y) == appended(s,x+y));
        if !accepts(s,x) { impossible(prev+x,y); }
        assert(accepts(s,x+y) == (accepts(s,x) && accepts(mid,y)));
        assert(seq![] + window(mid,b).out =~= window(mid,b).out);
    }
}

pub(crate) proof fn follow(start: State, w: Seq<u8>, i: int, s: State, n: int)
    requires 0 <= i <= i+n <= w.len(), run(start,w.take(i)) == quiet(s),
    ensures run(start,w.take(i+n)) == run(s,w.skip(i).take(n)),
{
    let b = w.skip(i).take(n);
    assert(w.take(i+n) =~= w.take(i)+b);
    join(start,w.take(i),b);
    assert(seq![] + run(s,b).out =~= run(s,b).out);
}

pub(crate) proof fn failed(start: State, w: Seq<u8>, i: int)
    requires 0 <= i <= w.len(),
    ensures run(start,w.take(i)).state.is_err() ==> run(start,w) == run(start,w.take(i)),
{
    assert(w.take(i)+w.skip(i) =~= w);
    join(start,w.take(i),w.skip(i));
}

pub(crate) proof fn link(start: State, w: Seq<u8>, i: int, j: int, s: State)
    requires 0 <= i <= j <= w.len(), !s.closed, s.frame.is_some(), run(start,w.take(i)) == settle(s),
        s.frame.unwrap().received + j-i <= s.frame.unwrap().length,
    ensures run(start,w.take(j)) == window(s,w.subrange(i,j)),
        run(start,w.take(j)).state.is_err() ==> run(start,w) == run(start,w.take(j)),
        j > i ==> run(start,w.take(j-1)).out.len() == 0,
{
    reveal(settle); reveal(window);
    if j > i {
        follow(start,w,i,s,j-i);
        assert(w.skip(i).take(j-i) =~= w.subrange(i,j));
        payload(s,w.subrange(i,j));
        if j > i+1 {
            follow(start,w,i,s,j-i-1);
            payload(s,w.skip(i).take(j-i-1));
        }
    }
    failed(start,w,j);
}

pub(crate) proof fn final_data(s: State, w: Seq<u8>, b: Seq<u8>, text: bool)
    requires s.frame.is_some(), s.frame.unwrap().fin, !header::control(s.frame.unwrap().opcode),
        s.frame.unwrap().received == 0, s.frame.unwrap().length == w.len(),
        s.data == Some((text,Seq::<u8>::empty())), plain(s.frame.unwrap(),w) == b,
        text ==> text::complete(b),
    ensures window(s,w).out == seq![Item::Data(text,b)],
{
    reveal(window); reveal(settle); reveal(finish);
    text::classify(b);
    assert(seq![] + b =~= b);
    if w.len() == 0 { assert(b =~= seq![]); }
}

// An admitted short binary frame needs no resumable frame or message state if
// the current offer includes the entire body.
pub(crate) proof fn short_binary(s: State, w: Seq<u8>, len: usize, key: [u8;4], data: Seq<u8>)
    requires s.role == Role::Server, !s.closed,
        s.h == Seq::<u8>::empty(), s.frame.is_none(), s.data.is_none(), s.size <= s.limits.max_message,
        w.len() >= 6 + len, w[0] == 130, w[1] & 128u8 != 0,
        len == (w[1] & 127u8), len < 126,
        len <= s.limits.max_frame, len <= s.limits.max_message,
        key == [w[2], w[3], w[4], w[5]],
        data =~= plain(Frame { fin: true, opcode: Opcode::Binary, length: len, received: 0, key: Some(key) },w.subrange(6,6+len)),
    ensures run(s,w.take(6+len)) == emit(State { size: len, ..s },Item::Data(false,data)),
        run(s,w.take(5+len)).out.len() == 0,
{
    header::short_data(w,s.size,limits(s));
    let f = Frame { fin: true, opcode: Opcode::Binary, length: len, received: 0, key: Some(key) };
    assert(f.key.unwrap()@ =~= w.subrange(2,6));
    assert(scan(s,w) == (6int,Ok(Some(f))));
    read(s,w);
    reveal(prepared);
    let pstate = prepared(s,s.h+w.take(6),Some(f));
    assert(run(s,w.take(6)) == settle(pstate));
    link(s,w,6,6+len,pstate);
    reveal(window); reveal(settle); reveal(finish);
    let payload = w.subrange(6,6+len);
    assert(plain(f,payload) =~= data);
    assert(seq![] + data =~= data);
    if len == 0 { assert(data =~= seq![]); }
}

pub(crate) proof fn silent(s: State, w: Seq<u8>)
    requires s.closed,
    ensures run(s,w) == quiet(s),
    decreases w.len(),
{
    reveal(run); reveal(byte);
    if w.len() > 0 { silent(s,w.drop_last()); }
}
}
