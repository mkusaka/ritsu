#[path = "../../src/h2/frame.rs"]
mod frame;
#[path = "../../src/h2/settings.rs"]
mod settings;
#[path = "../../src/h2/frame_bytes.rs"]
mod frame_bytes;

verus! {
use frame::{Error, Header, Input, Payload};
use settings::Peer;

spec fn pair(b: Seq<u8>) -> (u16, u32) {
    ((b[0] * 256 + b[1]) as u16,
     (((b[2] * 256 + b[3]) * 256 + b[4]) * 256 + b[5]) as u32)
}

spec fn ordered(p: Peer, fixed: bool, raw: Seq<u8>) -> Result<Peer, Error>
    decreases raw.len(),
{
    if raw.len() < 6 { Ok(p) } else {
        let (id, v) = pair(raw);
        if id == 4 && v >= 2147483648 { Err(Error::FlowControl) }
        else if ((id == 2 || id == 9) && v >= 2)
            || (id == 5 && !(16384 <= v <= 16777215))
            || (id == 9 && fixed && (v == 1) != p.no_rfc7540_priorities) {
            Err(Error::Protocol)
        } else {
            let q = Peer {
                header_table_size: if id == 1 { v } else { p.header_table_size },
                enable_push: if id == 2 { v == 1 } else { p.enable_push },
                max_concurrent_streams: if id == 3 { Some(v) } else { p.max_concurrent_streams },
                initial_window_size: if id == 4 { v } else { p.initial_window_size },
                max_frame_size: if id == 5 { v as usize } else { p.max_frame_size },
                max_header_list_size: if id == 6 { Some(v) } else { p.max_header_list_size },
                no_rfc7540_priorities: if id == 9 { v == 1 } else { p.no_rfc7540_priorities },
            };
            ordered(q, fixed || id == 9, raw.skip(6))
        }
    }
}

spec fn be(b: Seq<u8>) -> u32 {
    (((b[0] * 256 + b[1]) * 256 + b[2]) * 256 + b[3]) as u32
}

spec fn parsed(b: Seq<u8>, limit: usize) -> Result<Header, Error> {
    let n = b[0] * 65536 + b[1] * 256 + b[2];
    if n > limit { Err(Error::FrameSize) } else {
        Ok(Header { len: n as usize, ty: b[3], flags: b[4], stream: be(b.skip(5)) & 0x7fff_ffff })
    }
}

impl Input {
    spec fn ready(&self, limit: usize) -> bool {
        &&& self.magic <= 24
        &&& self.magic < 24 ==> self.buf.len() == 0 && self.current.is_none()
        &&& match self.current {
            None => self.buf.len() < 9 && self.skipped == 0,
            Some(h) => self.collecting(h) && h.len <= limit && (!self.first || (h.ty == 4 && h.flags & 1 == 0)),
        }
    }

    spec fn collecting(&self, h: Header) -> bool {
        &&& self.magic == 24
        &&& self.current == Some(h)
        &&& h.len <= 16777215
        &&& h.decision(self.block).is_ok()
        &&& if h.skips() {
            self.buf.len() == 9 && self.skipped <= h.len
        } else {
            self.skipped == 0 && 9 <= self.buf.len() <= 9 + h.len
        }
    }

    spec fn remaining(&self, h: Header) -> int {
        if h.skips() { h.len - self.skipped } else { 9 + h.len - self.buf.len() }
    }
}


enum Event {
    Data(Seq<u8>), Headers(Seq<u8>), Priority, Reset(u32), Settings(Peer, Seq<u8>), Ack,
    Ping(Seq<u8>), GoAway(u32, u32, Seq<u8>), Window(u32), More(Seq<u8>),
    PriorityUpdate(u32, Seq<u8>), Skipped(u8), StreamError(Error),
}

spec fn observed(p: Payload) -> Event {
    match p {
        Payload::Data(d) => Event::Data(d@),
        Payload::Headers(d) => Event::Headers(d@),
        Payload::Priority => Event::Priority,
        Payload::Reset(w) => Event::Reset(w),
        Payload::Settings(c) => Event::Settings(c.before, c.raw@),
        Payload::SettingsAck => Event::Ack,
        Payload::Ping(b) => Event::Ping(b@),
        Payload::GoAway(id, code, debug) => Event::GoAway(id, code, debug@),
        Payload::WindowUpdate(w) => Event::Window(w),
        Payload::Continuation(d) => Event::More(d@),
        Payload::PriorityUpdate(id, d) => Event::PriorityUpdate(id, d@),
        Payload::Skipped(t) => Event::Skipped(t),
        Payload::StreamError(e) => Event::StreamError(e),
    }
}

spec fn decoded(h: Header, d: Seq<u8>, first: bool, p: Peer, owed: u32, waiting: bool)
    -> Result<Event, Error>
{
    match h.ty {
        0 | 1 => {
            let end = d.len() - (if h.padded_spec() { d[0] as int } else { 0 });
            let body = d.subrange(h.minimum(), end);
            if end < h.minimum() { Err(Error::Protocol) }
            else if h.ty == 0 { Ok(Event::Data(body)) } else { Ok(Event::Headers(body)) }
        },
        2 => if h.len == 5 { Ok(Event::Priority) } else { Ok(Event::StreamError(Error::FrameSize)) },
        3 => Ok(Event::Reset(be(d))),
        4 => if h.flags & 1 != 0 {
            if waiting { Ok(Event::Ack) } else { Err(Error::Protocol) }
        } else {
            match ordered(p, !first, d) {
                Err(e) => Err(e),
                Ok(_) => if owed == u32::MAX { Err(Error::EnhanceYourCalm) } else { Ok(Event::Settings(p, d)) },
            }
        },
        6 => Ok(Event::Ping(d)),
        7 => Ok(Event::GoAway(be(d) & 0x7fff_ffff, be(d.skip(4)), d.skip(8))),
        8 => {
            let n = be(d) & 0x7fff_ffff;
            if n != 0 { Ok(Event::Window(n)) } else if h.stream == 0 { Err(Error::Protocol) }
            else { Ok(Event::StreamError(Error::Protocol)) }
        },
        9 => Ok(Event::More(d)),
        16 => {
            let id = be(d) & 0x7fff_ffff;
            if id & 1 == 0 { Err(Error::Protocol) } else { Ok(Event::PriorityUpdate(id, d.skip(4))) }
        },
        _ => Ok(Event::Skipped(h.ty)),
    }
}

spec fn peer_after(h: Header, d: Seq<u8>, first: bool, p: Peer) -> Peer {
    if h.ty == 4 && h.flags & 1 == 0 && ordered(p, !first, d).is_ok() { ordered(p, !first, d).unwrap() }
    else { p }
}

spec fn octets(w: u32) -> Seq<u8> {
    seq![(w >> 24) as u8, (w >> 16) as u8, (w >> 8) as u8, w as u8]
}

pub closed spec fn wire_header(ty: u8, flags: u8, stream: u32, len: int) -> Seq<u8> {
    octets(len as u32).skip(1) + seq![ty, flags] + octets(stream)
}

pub closed spec fn shape(ty: u8, flags: u8, stream: u32, d: Seq<u8>) -> bool {
    let h = Header { ty, flags, stream, len: d.len() as usize };
    &&& stream <= 2147483647 && h.decision(None).is_ok() && h.outgoing(d)
    &&& h.successor().is_none() && (ty == 4 ==> flags == 1)
}

impl Header {
    spec fn wire(self, data: Seq<u8>) -> Seq<u8> {
        octets(self.len as u32).skip(1) + seq![self.ty, self.flags] + octets(self.stream) + data
    }

    spec fn outgoing(self, d: Seq<u8>) -> bool {
        let allowed: u8 = match self.ty {
            0 => 9, 1 => 45, 4 | 6 => 1, 9 => 4, _ => 0,
        };
        &&& self.ty <= 9 && self.ty != 5
        &&& self.flags & !allowed == 0
        &&& self.ty == 2 ==> self.len == 5
        &&& self.ty == 7 ==> be(d) <= 2147483647
        &&& self.ty == 8 ==> 1 <= be(d) <= 2147483647
        &&& self.padded_spec() ==> self.minimum() + d[0] <= d.len() &&
            forall|i: int| d.len() - d[0] <= i < d.len() ==> #[trigger] d[i] == 0
    }

    spec fn skips(self) -> bool {
        (self.ty > 9 && self.ty != 16) || (self.ty == 2 && self.len != 5)
    }

    spec fn successor(self) -> Option<u32> {
        if (self.ty == 1 || self.ty == 9) && self.flags & 4 == 0 { Some(self.stream) } else { None }
    }

    spec fn padded_spec(self) -> bool {
        (self.ty == 0 || self.ty == 1 || self.ty == 5) && self.flags & 8 != 0
    }

    spec fn minimum(self) -> int {
        (if self.padded_spec() { 1int } else { 0 }) +
        (if self.ty == 5 { 4int } else if self.ty == 1 && self.flags & 32 != 0 { 5 } else { 0 })
    }

    spec fn decision(self, block: Option<u32>) -> Result<(), Error> {
        let t = self.ty;
        let n = self.len;
        let s = self.stream;
        let interleaved = match block {
            Some(id) => t != 9 || s != id,
            None => t == 9,
        };
        let wrong_id = if t == 1 { s % 2 != 1 }
            else if t <= 3 || t == 5 || t == 9 { s == 0 }
            else { (t == 4 || t == 6 || t == 7 || t == 16) && s != 0 };
        let bad_length = match t {
            0 | 1 | 5 => n < self.minimum(),
            3 | 8 => n != 4,
            4 => if self.flags & 1 != 0 { n != 0 } else { n % 6 != 0 },
            6 => n != 8,
            7 => n < 8,
            16 => n < 4,
            _ => false,
        };
        if interleaved || wrong_id { Err(Error::Protocol) }
        else if bad_length { Err(Error::FrameSize) }
        else if t == 4 && n > 192 { Err(Error::EnhanceYourCalm) }
        else if t == 5 { Err(Error::Protocol) }
        else { Ok(()) }
    }
}

// A cursor retains only the information that affects a later receive.
// Discarding a body retains a count instead of its bytes.
enum Cursor {
    Magic(Seq<u8>), Head(Seq<u8>), Body(Header, Seq<u8>, int),
}

struct Policy { first: bool, block: Option<u32>, limit: usize }

enum Scan {
    Wait(Cursor), Fault(Error, Seq<u8>), Complete(Header, Seq<u8>, Seq<u8>),
}

impl Input {
    spec fn cursor(&self) -> Cursor {
        if self.magic < 24 { Cursor::Magic(frame::PREFACE@.skip(self.magic as int)) }
        else if self.current.is_some() {
            Cursor::Body(self.current.unwrap(), self.buf@.skip(9), self.skipped as int)
        } else { Cursor::Head(self.buf@) }
    }

    spec fn policy(&self, limit: usize) -> Policy {
        Policy { first: self.first, block: self.block, limit }
    }

    spec fn scanned(&self, result: Result<Option<Header>, Error>, tail: Seq<u8>) -> Scan {
        match result {
            Ok(None) => Scan::Wait(self.cursor()),
            Ok(Some(h)) => Scan::Complete(h, self.buf@.skip(9), tail),
            Err(e) => Scan::Fault(e, tail),
        }
    }
}

#[verifier::opaque]
spec fn body(h: Header, buf: Seq<u8>, skipped: int, x: Seq<u8>) -> Scan {
    let room = if h.skips() { h.len - skipped } else { h.len - buf.len() };
    if x.len() < room {
        Scan::Wait(if h.skips() { Cursor::Body(h, buf, skipped + x.len()) }
            else { Cursor::Body(h, buf + x, skipped) })
    } else {
        Scan::Complete(h, if h.skips() { buf } else { buf + x.take(room) }, x.skip(room))
    }
}

#[verifier::opaque]
spec fn admit_header(b: Seq<u8>, p: Policy) -> Result<Header, Error> {
    match parsed(b, p.limit) {
        Err(e) => Err(e),
        Ok(h) => if p.first && (h.ty != 4 || h.flags & 1 != 0) { Err(Error::Protocol) }
            else if h.decision(p.block).is_err() { Err(h.decision(p.block).unwrap_err()) }
            else { Ok(h) },
    }
}

spec fn head(p: Policy, b: Seq<u8>, x: Seq<u8>) -> Scan {
    let all = b + x;
    if all.len() < 9 { Scan::Wait(Cursor::Head(all)) } else {
        match admit_header(all.take(9), p) {
            Err(e) => Scan::Fault(e, all.skip(9)),
            Ok(h) => body(h, Seq::empty(), 0, all.skip(9)),
        }
    }
}

#[verifier::opaque]
spec fn handshake(p: Policy, m: Seq<u8>, x: Seq<u8>) -> Scan
    decreases m.len(),
{
    if m.len() == 0 { head(p, Seq::empty(), x) }
    else if x.len() == 0 { Scan::Wait(Cursor::Magic(m)) }
    else if m[0] != x[0] { Scan::Fault(Error::Preface, x.skip(1)) }
    else { handshake(p, m.skip(1), x.skip(1)) }
}

spec fn scan(c: Cursor, p: Policy, x: Seq<u8>) -> Scan {
    match c {
        Cursor::Magic(m) => handshake(p, m, x),
        Cursor::Head(b) => head(p, b, x),
        Cursor::Body(h, b, k) => body(h, b, k, x),
    }
}

proof fn matched(p: Policy, m: Seq<u8>, x: Seq<u8>, n: int, ok: bool)
    requires 0 <= n <= x.len(), n <= m.len(),
        ok ==> n == x.len() || n == m.len(),
        !ok ==> n > 0 && x[n-1] != m[n-1],
        forall|i: int| 0 <= i < n && (ok || i + 1 < n) ==> #[trigger] x[i] == m[i],
    ensures handshake(p, m, x) == if !ok { Scan::Fault(Error::Preface, x.skip(n)) }
        else if n < m.len() { Scan::Wait(Cursor::Magic(m.skip(n))) }
        else { head(p, Seq::empty(), x.skip(n)) },
    decreases n,
{
    reveal(handshake);
    if n == 0 { assert(x.skip(0) =~= x); assert(m.skip(0) =~= m); }
    else if n > 1 || ok {
        assert(x[0] == m[0]);
        assert forall|i: int| 0 <= i < n-1 && (ok || i + 1 < n-1) implies #[trigger] x.skip(1)[i] == m.skip(1)[i] by {
            assert(x[i+1] == m[i+1]);
        }
        matched(p, m.skip(1), x.skip(1), n-1, ok);
        assert(x.skip(1).skip(n-1) =~= x.skip(n));
        assert(m.skip(1).skip(n-1) =~= m.skip(n));
    }
}

spec fn resume(s: Scan, p: Policy, y: Seq<u8>) -> Scan {
    match s {
        Scan::Wait(c) => scan(c, p, y),
        Scan::Fault(e, tail) => Scan::Fault(e, tail + y),
        Scan::Complete(h, d, tail) => Scan::Complete(h, d, tail + y),
    }
}

proof fn body_cut(p: Policy, h: Header, b: Seq<u8>, k: int, x: Seq<u8>, y: Seq<u8>)
    requires 0 <= k <= h.len, b.len() <= h.len,
    ensures body(h,b,k,x+y) == resume(body(h,b,k,x),p,y),
{
    reveal(body);
    let n = if h.skips() { h.len - k } else { h.len - b.len() };
    if x.len() >= n {
        assert((x+y).take(n) =~= x.take(n));
        assert((x+y).skip(n) =~= x.skip(n) + y);
    } else if x.len() + y.len() >= n {
        assert(b + (x+y).take(n) =~= (b+x) + y.take(n-x.len()));
        assert((x+y).skip(n) =~= y.skip(n-x.len()));
    } else { assert(b + (x+y) =~= (b+x)+y); }
}

proof fn head_cut(p: Policy, b: Seq<u8>, x: Seq<u8>, y: Seq<u8>)
    ensures head(p,b,x+y) == resume(head(p,b,x),p,y),
{
    let a = b+x;
    assert(b+(x+y) =~= a+y);
    if a.len() >= 9 {
        assert((a+y).take(9) =~= a.take(9));
        assert((a+y).skip(9) =~= a.skip(9)+y);
        if let Ok(h) = admit_header(a.take(9),p) {
            body_cut(p,h,Seq::empty(),0,a.skip(9),y);
        }
    }
}

proof fn magic_cut(p: Policy, m: Seq<u8>, x: Seq<u8>, y: Seq<u8>)
    ensures handshake(p,m,x+y) == resume(handshake(p,m,x),p,y),
    decreases m.len(),
{
    reveal(handshake);
    if m.len() == 0 { head_cut(p,Seq::empty(),x,y); }
    else if x.len() == 0 { assert(x+y =~= y); }
    else {
        assert((x+y).skip(1) =~= x.skip(1)+y);
        magic_cut(p,m.skip(1),x.skip(1),y);
    }
}

proof fn scan_cut(c: Cursor, p: Policy, x: Seq<u8>, y: Seq<u8>)
    requires match c { Cursor::Body(h,b,k) => 0 <= k <= h.len && b.len() <= h.len, _ => true },
    ensures scan(c,p,x+y) == resume(scan(c,p,x),p,y),
{
    match c {
        Cursor::Magic(m) => magic_cut(p,m,x,y),
        Cursor::Head(b) => head_cut(p,b,x,y),
        Cursor::Body(h,b,k) => body_cut(p,h,b,k,x,y),
    }
}

struct Rx {
    cursor: Cursor,
    policy: Policy,
    peer: Peer,
    owed: u32,
    awaiting: Option<usize>,
    failed: Option<Error>,
}

type Report = Result<Option<(u32, u8, usize, Event)>, Error>;
struct Turn { state: Rx, result: Report, tail: Seq<u8> }

spec fn report(r: Result<Option<frame::Frame>, Error>) -> Report {
    match r {
        Err(e) => Err(e),
        Ok(None) => Ok(None),
        Ok(Some(f)) => Ok(Some((f.stream, f.flags, f.len, observed(f.payload)))),
    }
}

spec fn dispatch(s: Rx, a: Scan) -> Turn {
    match a {
        Scan::Wait(c) => Turn { state: Rx { cursor: c, ..s }, result: Ok(None), tail: Seq::empty() },
        Scan::Fault(e, t) => Turn {
            state: Rx { failed: Some(e), cursor: Cursor::Head(Seq::empty()), ..s },
            result: Err(e), tail: t,
        },
        Scan::Complete(h, d, t) => {
            let r = decoded(h, d, s.policy.first, s.peer, s.owed, s.awaiting.is_some());
            let ack = r == Ok(Event::Ack);
            let settings = r.is_ok() && r.unwrap() is Settings;
            Turn {
                state: Rx {
                    cursor: Cursor::Head(Seq::empty()),
                    policy: Policy { first: false, block: h.successor(),
                        limit: if ack { s.awaiting.unwrap() } else { s.policy.limit } },
                    peer: peer_after(h, d, s.policy.first, s.peer),
                    owed: if settings { (s.owed + 1) as u32 } else { s.owed },
                    awaiting: if ack { None } else { s.awaiting },
                    failed: match r { Err(e) => Some(e), Ok(_) => None },
                },
                result: match r {
                    Err(e) => Err(e), Ok(v) => Ok(Some((h.stream, h.flags, h.len, v))),
                },
                tail: t,
            }
        },
    }
}

spec fn turn(s: Rx, x: Seq<u8>) -> Turn {
    if s.failed.is_some() { Turn { state: s, result: Err(s.failed.unwrap()), tail: x } }
    else { dispatch(s, scan(s.cursor, s.policy, x)) }
}

spec fn feed(a: Turn, y: Seq<u8>) -> Turn {
    if a.result == Ok(None) { turn(a.state, y) }
    else { Turn { tail: a.tail + y, ..a } }
}

spec fn bounded(c: Cursor) -> bool {
    match c { Cursor::Body(h,b,k) => 0 <= k <= h.len && b.len() <= h.len, _ => true }
}

// Either stop at the first event (including a connection error) or resume
// from the exact partial state. Bytes beyond that event belong to the caller.
proof fn receive_cut(s: Rx, x: Seq<u8>, y: Seq<u8>)
    requires bounded(s.cursor),
    ensures turn(s, x+y) == feed(turn(s,x), y),
{
    if s.failed.is_none() {
        scan_cut(s.cursor,s.policy,x,y);
        match scan(s.cursor,s.policy,x) {
            Scan::Wait(_) => {}, Scan::Fault(_,_) => {}, Scan::Complete(_,_,_) => {},
        }
    }
}

// At each event the caller may partition the untouched suffix afresh.
// Fold left over the input pieces, preserving the first event and its tail.
spec fn joined(pieces: Seq<Seq<u8>>) -> Seq<u8>
    decreases pieces.len(),
{
    if pieces.len() == 0 { Seq::empty() } else { joined(pieces.drop_last()) + pieces.last() }
}

spec fn partitioned(s: Rx, pieces: Seq<Seq<u8>>) -> Turn
    decreases pieces.len(),
{
    if pieces.len() <= 1 { turn(s, joined(pieces)) }
    else { feed(partitioned(s, pieces.drop_last()), pieces.last()) }
}

proof fn partitions(s: Rx, pieces: Seq<Seq<u8>>)
    requires bounded(s.cursor),
    ensures partitioned(s, pieces) == turn(s, joined(pieces)),
    decreases pieces.len(),
{
    if pieces.len() > 1 {
        partitions(s, pieces.drop_last());
        receive_cut(s, joined(pieces.drop_last()), pieces.last());
    }
}

// A trace is a sequence of calls through successive events. On an error or
// need-more-input result the caller stops. No intervening output actions.
spec fn trace(s: Rx, x: Seq<u8>, results: Seq<Turn>) -> bool
    decreases results.len(),
{
    results.len() == 0 || (results[0] == turn(s,x) &&
        (results.len() == 1 || (results[0].result.is_ok() && results[0].result.unwrap().is_some()
        && trace(results[0].state,results[0].tail,results.skip(1)))))
}

proof fn same_trace(s: Rx, x: Seq<u8>, schedule: Seq<Seq<Seq<u8>>>, results: Seq<Turn>)
    requires bounded(s.cursor), schedule.len() == results.len(),
        forall|i: int| 0 <= i < schedule.len() ==> (
            joined(#[trigger] schedule[i]) == (if i == 0 { x } else { results[i-1].tail }) &&
            results[i] == partitioned(if i == 0 { s } else { results[i-1].state }, schedule[i]) &&
            (i+1 < results.len() ==> results[i].result.is_ok() && results[i].result.unwrap().is_some())),
    ensures trace(s,x,results),
    decreases results.len(),
{
    if results.len() > 0 {
        partitions(s,schedule[0]);
        if results.len() > 1 {
            assert(bounded(results[0].state.cursor));
            assert forall|i: int| 0 <= i < schedule.skip(1).len() implies (
                joined(#[trigger] schedule.skip(1)[i]) == (if i == 0 { results[0].tail } else { results.skip(1)[i-1].tail }) &&
                results.skip(1)[i] == partitioned(if i == 0 { results[0].state } else { results.skip(1)[i-1].state }, schedule.skip(1)[i]) &&
                (i+1 < results.skip(1).len() ==> results.skip(1)[i].result.is_ok() && results.skip(1)[i].result.unwrap().is_some())) by {
                assert(schedule.skip(1)[i] == schedule[i+1]);
            }
            same_trace(results[0].state,results[0].tail,schedule.skip(1),results.skip(1));
        }
    }
}

// Stop after one event even if the first piece already completes it.
fn payload_cut(mut whole: Input, mut parts: Input, h: Header, bytes: &[u8], cut: usize)
    requires whole.collecting(h), parts.collecting(h), cut <= bytes.len(),
        whole.buf@ == parts.buf@, whole.skipped == parts.skipped,
        whole.block == parts.block, whole.magic == parts.magic, whole.first == parts.first,
{
    let mut used = 0;
    let mut split_used = 0;
    let event = whole.payload(h, bytes, &mut used);
    let first = parts.payload(h, &bytes[..cut], &mut split_used);
    let split_event = if first.is_some() { first } else {
        parts.payload(h, &bytes[cut..], &mut split_used)
    };
    assert(event == split_event);
    assert(used == split_used);
    assert(bytes@.skip(used as int) == bytes@.skip(split_used as int));
    assert(whole.buf@ =~= parts.buf@);
    assert(whole.block == parts.block && whole.current == parts.current);
    assert(whole.skipped == parts.skipped);
    assert(whole.magic == parts.magic && whole.first == parts.first);
}

// Applies to both the nine byte header and the complete frame, even
// with a buffered prefix or a second frame in the offered bytes.
fn split(mut whole: Vec<u8>, mut parts: Vec<u8>, input: &[u8], cut: usize, end: usize)
    requires whole@ == parts@, whole.len() <= end, cut <= input.len(),
{
    let (used, tail) = frame_bytes::gather(&mut whole, input, end);
    let (a, left) = frame_bytes::gather(&mut parts, &input[..cut], end);
    let (b, right) = frame_bytes::gather(&mut parts, &input[cut..], end);
    assert(used == a + b);
    assert(whole@ =~= parts@);
    assert(tail@ =~= left@ + right@);
}

// Compose both production gathers at a checked length. If the first slice
// already has the header, finish the payload from both parts of the split.
fn frame(input: &[u8], cut: usize, limit: usize)
    requires cut <= input.len(), input.len() >= 9,
{
    let mut whole = Vec::new();
    let mut parts = Vec::new();
    let (_, payload) = frame_bytes::gather(&mut whole, input, 9);
    let (a, left) = frame_bytes::gather(&mut parts, &input[..cut], 9);
    let (b, right) = frame_bytes::gather(&mut parts, &input[cut..], 9);
    assert(a + b == 9);
    assert(whole@ =~= parts@);
    let size = frame_bytes::size(&whole, limit);
    let split_size = frame_bytes::size(&parts, limit);
    assert(size == split_size);
    if let Some(n) = size {
        assert(payload@ =~= left@ + right@);
        frame_tail(whole, parts, input, payload, left, right, n, limit);
    }
}

fn frame_tail(mut whole: Vec<u8>, mut parts: Vec<u8>, input: &[u8], payload: &[u8],
    left: &[u8], right: &[u8], n: usize, limit: usize)
    requires input.len() >= 9, whole@ == input@.take(9), parts@ == whole@,
        payload@ == input@.skip(9), payload@ == left@ + right@,
        n <= limit, n <= 16777215,
{
    let end = 9 + n;
    let (used, tail) = frame_bytes::gather(&mut whole, payload, end);
    let (x, first) = frame_bytes::gather(&mut parts, left, end);
    let (y, second) = frame_bytes::gather(&mut parts, right, end);
    assert(used == x + y);
    assert(whole@ =~= parts@);
    assert(tail@ =~= first@ + second@);
    assert(whole@ =~= input@.take(9 + used));
    assert(tail@ =~= input@.skip(9 + used));
    assert(whole.len() <= 9 + limit);
}

fn preface(input: &[u8], cut: usize, expected: &[u8])
    requires cut <= input.len(),
{
    let (used, ok, tail) = frame_bytes::magic(input, expected);
    let prefix = &input[..cut];
    let (a, valid, left) = frame_bytes::magic(prefix, expected);
    if !valid {
        assert(input@[a-1] != expected@[a-1]);
        if !ok && used < a { assert(prefix@[used-1] == expected@[used-1]); }
        assert(!ok && used == a);
        assert(tail@ =~= left@ + input@.skip(cut as int));
    } else {
        let suffix = &input[cut..];
        let (b, good, right) = frame_bytes::magic(suffix, &expected[a..]);
        if !ok && used <= a { assert(prefix@[used-1] == expected@[used-1]); }
        if !ok && used > a && (used < a+b || (good && used == a+b)) {
            assert(suffix@[used-1-a] == expected@.skip(a as int)[used-1-a]);
        }
        if !good { assert(input@[a+b-1] != expected@[a+b-1]); }
        assert(ok == good && used == a+b);
        assert(tail@ =~= left@ + right@);
    }
}

fn skipped(input: &[u8], cut: usize, room: usize)
    requires cut <= input.len(),
{
    let (used, tail) = frame_bytes::take(input, room);
    let (a, left) = frame_bytes::take(&input[..cut], room);
    let (b, right) = frame_bytes::take(&input[cut..], room - a);
    assert(used == a + b);
    assert(tail@ =~= left@ + right@);
}

fn write(data: &[u8], mut pos: usize, n: usize)
    requires pos <= data.len(),
{
    let before = frame_bytes::pending(data, pos);
    let ok = frame_bytes::advance(&mut pos, n, data.len());
    let after = frame_bytes::pending(data, pos);
    assert(ok ==> after@ =~= before@.skip(n as int));
    assert(!ok ==> after@ == before@);
}

#[cfg(h2_overread)]
fn overread(input: &[u8]) requires input.len() == 10 {
    let mut buf = Vec::new();
    let (n, _) = frame_bytes::gather(&mut buf, input, 9);
    assert(n == 10);
}

#[cfg(h2_oversize)]
fn oversize(header: &[u8]) requires header.len() == 9, header@[0] == 1 {
    let r = frame_bytes::size(header, 16384);
    assert(r.is_some());
}

#[cfg(h2_padding)]
fn padding(data: &[u8]) requires data.len() == 5 {
    let body = frame_bytes::fragment(data, 1, 2);
    assert(body.unwrap().len() == 4);
}

#[cfg(h2_replay)]
fn replay(data: &[u8]) requires data.len() == 9 {
    let mut pos = 0;
    frame_bytes::advance(&mut pos, 1, data.len());
    let rest = frame_bytes::pending(data, pos);
    assert(rest@ == data@);
}
}
