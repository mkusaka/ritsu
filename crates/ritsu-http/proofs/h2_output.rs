#![feature(proc_macro_hygiene, allocator_ext)]
#[path = "../../ritsu-http-proto/proofs/h2_streams.rs"]
mod streams;
use streams::{h2, Key, Streams};
include!("../../ritsu-http-proto/proofs/support/h2_frame.rs");
use frame::Codec;
use vstd::resource::map::{GhostMapAuth, GhostPersistentPointsTo};
use vstd::prelude::*;
#[path = "../src/h2/credit.rs"]
mod credit;
#[path = "../src/h2/request_pages.rs"]
mod request_pages;
#[path = "support/h2_consumer.rs"]
mod consumption;
#[path = "../src/h2/output.rs"]
mod output;
#[path = "../src/h2/slot.rs"]
mod slot;
#[path = "../src/h2/locked.rs"]
mod locked;
#[path = "../src/h2/routes.rs"]
mod routes;
#[path = "support/h2_routes.rs"]
mod routing;
#[path = "../src/h2/ledger.rs"]
mod ledger;
#[path = "../src/h2/settlement.rs"]
mod settlement;
use ledger::{Amount, Counter, net, refunds};
use slot::Slot;
use output::*;
use routes::{Row, Shutdown};
use std::collections::VecDeque;
fn main() {}

verus! {
proof fn response_shape(ty: u8, flags: u8, id: u32, d: Seq<u8>)
    requires 0 < id <= 2147483647, d.len() <= 16384,
        ty == 0 && (flags == 0 || flags == 1) || ty == 1 && id % 2 == 1 && (flags == 4 || flags == 5),
    ensures shape(ty,flags,id,d),
{
    assert(flags & 8 == 0 && (ty == 0 ==> flags & !9u8 == 0)
        && (ty == 1 ==> flags & !45u8 == 0 && flags & 4 != 0 && flags & 32 == 0)) by(bit_vector)
        requires ty == 0 && (flags == 0 || flags == 1) || ty == 1 && (flags == 4 || flags == 5);
}

proof fn grant_shape(id: u32, n: u32)
    requires id <= 2147483647, 0 < n <= 2147483647,
    ensures shape(8,0,id,octets(n)),
{
    assert((((n >> 24) as u8 as u32 * 256 + (n >> 16) as u8 as u32) * 256
        + (n >> 8) as u8 as u32) * 256 + n as u8 as u32 == n) by(bit_vector);
    assert(be(octets(n)) == n);
    assert(0u8 & !0u8 == 0) by(bit_vector);
    let h = Header { ty: 8, flags: 0, stream: id, len: 4 };
    assert(h.outgoing(octets(n)));
    assert(h.decision(None).is_ok());
}

// Induction at an arbitrary poll cut. No assumption that either slice
// finished, or that the previous flush reached the previous write.
fn poll<P: output::Payload, W: Transport>(c: &mut Batch, p: &mut Chain<P>, io: &mut W,
    selected: u64, flushed: &mut u64, mut dirty: bool, try_flush: bool) -> bool
    requires valid(*old(c), *old(p)),
        selected == accepted(*old(io)).len() + remaining(*old(c), *old(p)).len(),
        *old(flushed) == covered(*old(io)) <= accepted(*old(io)).len(),
    ensures valid(*final(c), *final(p)), final(c).debt() == old(c).debt(),
        accepted(*old(io)).is_prefix_of(accepted(*final(io))),
        accepted(*final(io)) + remaining(*final(c), *final(p)) == accepted(*old(io)) + remaining(*old(c), *old(p)),
        selected == accepted(*final(io)).len() + remaining(*final(c), *final(p)).len(),
        *final(flushed) == covered(*final(io)),
        *old(flushed) <= *final(flushed) <= accepted(*final(io)).len(),
        *final(flushed) > *old(flushed) ==> try_flush && *final(flushed) == accepted(*final(io)).len(),
{
    if pending(c, p) != 0 {
        match attempt(c, p, io).0 {
            Err(()) | Ok(Some(0)) => return false,
            Ok(Some(_)) => dirty = true,
            Ok(None) => (),
        }
    }
    !try_flush || !dirty || flush(io, selected, pending(c, p), flushed, &mut dirty).is_ok()
}

// Track either slot through one arbitrary poll. The other owner's contribution
// stays in the starting balance. A split grant moves the ticket back to the
// stream, so a later selection can continue with that same charge.
spec fn owns<P>(p: Option<Part<P>>, charge: Option<Amount>) -> bool {
    charge.is_some() == p.is_some() && (p.is_some() ==> charge.unwrap().output &&
        charge.unwrap().n == bytes(p.unwrap().cmd).len())
}

fn refund_cut<P: output::Payload, W: Transport, A: Counter>(c: &mut Batch, p: &mut Chain<P>, io: &mut W,
    second: bool, charge: &mut Option<Amount>, server: &mut A, used: &mut A, queued: &mut A) -> (resume: Option<P>)
    requires valid(*old(c),*old(p)),
        owns(if second { old(p).second } else { old(p).first }, *old(charge)),
        ({ let n = if old(charge).is_some() { old(charge).unwrap().n as int } else { 0 };
           n <= net(*old(server)) && n <= net(*old(used)) && n <= net(*old(queued)) }),
    ensures valid(*final(c),*final(p)),
        ({
            let a = if second { old(p).second } else { old(p).first };
            let b = if second { final(p).second } else { final(p).first };
            let end = accepted(*old(io)).len() + prefix(*old(c)).len() + tail(old(p).first).len()
                + if second { tail(old(p).second).len() as int } else { 0 };
            let crossed = a.is_some() && end <= accepted(*final(io)).len();
            let pay = crossed && a.unwrap().end == bytes(a.unwrap().cmd).len();
            let n = old(charge).unwrap().n;
            &&& b.is_some() == (a.is_some() && !crossed)
            &&& resume == if crossed && !pay { Some(a.unwrap().cmd) } else { None }
            &&& *final(charge) == if pay { None } else { *old(charge) }
            &&& resume.is_none() ==> owns(b,*final(charge))
            &&& refunds(*final(server)) == if pay { refunds(*old(server)).push(n) } else { refunds(*old(server)) }
            &&& refunds(*final(used)) == if pay { refunds(*old(used)).push(n) } else { refunds(*old(used)) }
            &&& refunds(*final(queued)) == if pay { refunds(*old(queued)).push(n) } else { refunds(*old(queued)) }
        }),
{
    let (_, done) = attempt(c,p,io);
    let slot = if second { done.second } else { done.first };
    let Some((_,_,rest)) = output::finish(slot) else { return None; };
    if rest.is_none() {
        let mut amount = charge.take().unwrap();
        settlement::refund(server, used, queued, &mut amount);
    }
    rest
}

// At a driver cut, fuel counts remaining selection opportunities, not writes.
// A turn spends at most 32, plus one final GOAWAY on failure.
spec fn positions<P,W>(c: Batch,p: Chain<P>,io: W,selected: u64,flushed: u64,
    collecting: bool, fuel: int) -> bool {
    &&& valid(c,p) && (collecting ==> c.entry())
    &&& selected == accepted(io).len() + remaining(c,p).len()
    &&& flushed == covered(io) <= accepted(io).len()
    &&& 0 <= fuel && selected + 16393 * fuel <= u64::MAX
}

fn preface_positions<P,W: Transport>(io: &W, turns: u64)
    requires accepted(*io).len() == 0, covered(*io) == 0,
        21 + 16393 * (32 * turns + 1) <= u64::MAX,
{
    let c = Codec::new();
    let selected = c.pending().len() as u64;
    assert(positions::<P,W>(c,Chain {first: None, second: None},*io,selected,0,false,32*turns+1));
    assert(c.debt() == 0);
}

// A read can interrupt a partial write. A successfully decoded SETTINGS
// adds precisely one ACK obligation, even with an outgoing suffix.
fn input_cut<P,W>(c: &mut Batch,p: &Chain<P>,io: &W,input: &[u8],selected: u64,
    flushed: u64,collecting: bool, fuel: u64) -> (r: Result<bool,()> )
    requires positions(*old(c),*p,*io,selected,flushed,collecting,fuel as int),
    ensures positions(*final(c),*p,*io,selected,flushed,collecting,fuel as int),
        r.is_ok() ==> final(c).debt() == old(c).debt() + if r == Ok(true) { 1int } else { 0 },
{
    match c.receive(input).1 {
        Ok(Some(f)) => Ok(matches!(f.payload, Payload::Settings(_))),
        Ok(None) => Ok(false),
        Err(_) => Err(()),
    }
}

enum Choice<P> {
    Reply(Key,P,usize), Grant(Option<Key>,bool), Ack, Pong([u8;8]), Reset(u32,[u8;4]), GoAway([u8;8]),
}

// Induction step for a window-split piece: strip only this frame's header.
proof fn fragment<P>(item: P,k: Key,pos: usize,n: usize,prior: Seq<u8>,frame: Seq<u8>)
    requires pos + n <= bytes(item).len(), prior == bytes(item).take(pos as int),
        frame == credit::frame(item,pos,k,n),
    ensures frame.len() == 9 + n,
        prior + frame.skip(9) == bytes(item).take(pos + n),
        pos + n == bytes(item).len() ==> prior + frame.skip(9) == bytes(item),
{
    reveal(wire_header);
    assert(frame.skip(9) =~= bytes(item).subrange(pos as int,pos + n));
    assert(prior + frame.skip(9) =~= bytes(item).take(pos + n));
    assert(bytes(item).take(bytes(item).len() as int) =~= bytes(item));
}

// This induction step includes the production gates, not just the append.
// A transport attempt ends collection; only an empty suffix reopens it.
fn batch_cut<P: credit::Command,W: Transport>(c: &mut Batch,p: &mut Chain<P>,io: &mut W,
    s: &mut Streams,selected: &mut u64,flushed: &mut u64,collecting: bool,fuel: u64,
    event: Option<Choice<P>>) -> (more: bool)
    requires positions(*old(c),*old(p),*old(io),*old(selected),*old(flushed),collecting,fuel as int),
        streams::valid(*old(s)), event.is_some() ==> fuel > 0,
        match event {
            Some(Choice::Reply(k,a,pos)) => pos <= bytes(a).len() <= 16384 && (credit::headers(a) ==> pos == 0)
                && streams::suffix(*old(s),k,credit::left(a,pos)),
            Some(Choice::Ack) => old(c).debt() > 0,
            Some(Choice::Reset(id,_)) => 0 < id <= 2147483647,
            Some(Choice::GoAway(b)) => be(b@) <= 2147483647,
            _ => true,
        },
    ensures positions(*final(c),*final(p),*final(io),*final(selected),*final(flushed),more,
            fuel - if event.is_some() { 1int } else { 0 }),
        streams::valid(*final(s)), *old(selected) <= *final(selected), *old(flushed) <= *final(flushed),
        final(c).debt() == old(c).debt() - if more && event == Some(Choice::Ack) { 1int } else { 0 },
{
    let Some(action) = event else {
        let _ = poll(c,p,io,*selected,flushed,true,true);
        return false;
    };
    if collecting {
        if !gather(c,p,16384 - 8192) {
            if p.first.is_none() || !matches!(action, Choice::Reply(..)) { return false; }
        }
    } else if !begin(c,p) { return false; }
    assert(c.entry());
    assert(*selected + 16393 <= u64::MAX);
    assert(1u8 & !1u8 == 0 && 0u8 & !0u8 == 0 && 1u8 & 1u8 == 1) by(bit_vector);
    match action {
        Choice::Reply(k,a,mut pos) => {
            let mut cmd = Some(a);
            let ghost start = pos;
            let ghost before = *selected;
            let mut receipt = None;
            let choice = credit::select(c,p,selected,s,(k,false),&mut cmd,&mut pos,&mut receipt);
            proof {
                if choice.is_some() {
                    let n = (*selected - before - 9) as usize;
                    let prior = bytes(a).take(start as int);
                    let frame = credit::frame(a,start,k,n);
                    fragment(a,k,start,n,prior,frame);
                    assert(remaining(*c,*p) == remaining(*old(c),*old(p)) + frame);
                    assert(choice == Some(true) ==> receipt == Some(*selected) && *selected == before + frame.len());
                    assert(choice == Some(true) ==> prior + frame.skip(9) == bytes(a));
                    assert(cmd.is_some() ==> prior + frame.skip(9) == bytes(a).take(pos as int));
                }
            }
        },
        Choice::Grant(key,force) => { let _ = credit::grant(c,selected,s,key,force); },
        Choice::Ack => send(c,selected,4,1,0,&[]),
        Choice::Pong(b) => send(c,selected,6,1,0,&b),
        Choice::Reset(id,b) => send(c,selected,3,0,id,&b),
        Choice::GoAway(b) => send(c,selected,7,0,0,&b),
    }
    true
}

// The first terminal selection has already installed its end. Append a
// second one on a different live row, then try a short write and a flush.
fn paired_receipts<P: credit::Command,W: Transport>(mut c: Batch, mut p: Chain<P>, io: &mut W,
    first: u64, mut flushed: u64, streams: &mut Streams, key: Key, item: P) -> (r: (bool,bool))
    requires valid(c,p), c.entry(), p.first.is_some(), p.second.is_none(),
        p.first.unwrap().id != streams::key_id(key),
        first == accepted(*old(io)).len() + remaining(c,p).len(), first + 16393 <= u64::MAX,
        flushed == covered(*old(io)) <= accepted(*old(io)).len(),
        streams::valid(*old(streams)), streams::suffix(*old(streams),key,bytes(item).len() as int),
        256 <= bytes(item).len() <= 16384, !credit::headers(item), credit::terminal(item),
        streams::allowance(*old(streams),key) == bytes(item).len(),
    ensures r.0 == (first <= covered(*final(io))),
        r.1 == (first + 9 + bytes(item).len() <= covered(*final(io))),
        r.1 ==> r.0,
{
    let mut a = Some(first);
    let mut b = None;
    let mut pos = 0;
    let mut cmd = Some(item);
    let mut selected = first;
    let choice = credit::select(&mut c,&mut p,&mut selected,streams,(key,false),&mut cmd,&mut pos,&mut b);
    assert(choice == Some(true) && b == Some(selected));
    let _ = poll(&mut c,&mut p,io,selected,&mut flushed,true,true);
    (locked::take_covered(&mut a,flushed),locked::take_covered(&mut b,flushed))
}

// Each mailbox has its own authority. Keep the first resolution even if
// a later close changes a flushed slot to Closed before the sender polls.
enum Decision { Closed, Covered(u64,u64) }
type Fact = GhostPersistentPointsTo<Key, Decision>;
tracked struct History {
    tracked log: GhostMapAuth<Key,Decision>,
    tracked stamp: Option<Fact>,
}

spec fn resolved(d: Decision, end: u64) -> bool {
    match d { Decision::Closed => true, Decision::Covered(e,f) => e == end && e <= f }
}

spec fn protects_slot<T>(h: History,k: Key,end: u64,s: Slot<T>) -> bool {
    &&& h.log@.contains_key(k) == (s == Slot::Closed || s == Slot::Flushed)
    &&& h.stamp.is_some() == h.log@.contains_key(k)
    &&& h.stamp.is_some() ==> {
        let f = h.stamp.unwrap();
        &&& f.id() == h.log.id() && f.key() == k && f.value() == h.log@[k]
        &&& resolved(f.value(),end) && (s == Slot::Flushed ==> f.value() is Covered)
    }
}

proof fn history<T>(k: Key,end: u64,s: Slot<T>) -> (tracked h: History)
    requires s != Slot::Flushed,
    ensures protects_slot(h,k,end,s),
{
    let tracked (mut log,_) = GhostMapAuth::new(Map::<Key,Decision>::empty());
    let tracked stamp = if s == Slot::Closed { Some(log.insert(k,Decision::Closed).persist()) } else { None };
    History { log, stamp }
}

// The ticket binds the submitted bytes to this particular resolution log,
// even if a successor has identical data and reuses the driver's storage.
enum Mark { Send, End, Closed }
enum Entry { Command(Key,Seq<u8>,vstd::resource::Loc), Offset(u64), Shut }
type Ticket = GhostPersistentPointsTo<Mark,Entry>;
type Journal = GhostMapAuth<Mark,Entry>;
tracked struct Released<T> {
    tracked journal: Journal,
    tracked history: History,
    ghost slot: Slot<T>,
    ghost end: u64,
}

spec fn bound(j: Journal,h: History,k: Key,t: Ticket) -> bool {
    &&& t.id() == j.id() && t.key() == Mark::Send
    &&& t.value() == Entry::Command(k,t.value()->Command_1,h.log.id())
    &&& j@.contains_key(Mark::Send) && j@[Mark::Send] == t.value()
}

proof fn submit<T>(k: Key,item: T,s: Slot<T>) -> (tracked r: (Journal,History,Ticket))
    requires s == Slot::Ready(item),
    ensures bound(r.0,r.1,k,r.2), r.2.value()->Command_1 == bytes(item),
        !r.0@.contains_key(Mark::End), !r.0@.contains_key(Mark::Closed),
        !r.1.log@.contains_key(k), r.1.stamp.is_none(),
{
    let tracked h = history(k,0,s);
    let tracked (mut j,_) = GhostMapAuth::new(Map::<Mark,Entry>::empty());
    let tracked t = j.insert(Mark::Send,Entry::Command(k,bytes(item),h.log.id())).persist();
    (j,h,t)
}

spec fn sealed<T>(m: Released<T>,k: Key) -> bool {
    &&& protects_slot(m.history,k,m.end,m.slot)
    &&& m.journal@.contains_key(Mark::Closed) == (m.slot == Slot::Closed)
    &&& m.journal@.contains_key(Mark::End) ==> m.journal@[Mark::End] == Entry::Offset(m.end)
    &&& m.slot == Slot::Flushed ==> m.journal@.contains_key(Mark::End)
    &&& m.journal@.contains_key(Mark::Send)
    &&& m.journal@[Mark::Send] == Entry::Command(k,m.journal@[Mark::Send]->Command_1,m.history.log.id())
}

proof fn release<T>(tracked j: Journal,tracked h: History,k: Key,end: u64,s: Slot<T>,tracked t: &Ticket)
    -> (tracked pair: (Released<T>,Option<Ticket>))
    requires bound(j,h,k,*t), protects_slot(h,k,end,s),
        j@.contains_key(Mark::Closed) ==> s == Slot::Closed,
        j@.contains_key(Mark::End) ==> j@[Mark::End] == Entry::Offset(end),
        s == Slot::Flushed ==> j@.contains_key(Mark::End),
    ensures ({ let m = pair.0;
        &&& sealed(m,k) && m.slot == s && m.end == end && m.history == h
        &&& bound(m.journal,h,k,*t)
        &&& pair.1.is_some() == (s == Slot::Closed && !j@.contains_key(Mark::Closed))
        &&& pair.1.is_some() ==> pair.1.unwrap().id() == j.id() && pair.1.unwrap().key() == Mark::Closed
        &&& pair.1.is_none() ==> m.journal == j
    }),
{
    let tracked mut journal = j;
    let tracked shut = if s == Slot::Closed && !journal@.contains_key(Mark::Closed) {
        Some(journal.insert(Mark::Closed,Entry::Shut).persist())
    } else { None };
    (Released { journal, history: h, slot: s, end },shut)
}

proof fn acquire<T>(tracked m: Released<T>,k: Key,s: Slot<T>,tracked t: &Ticket)
    -> (tracked pair: (Journal,History))
    requires sealed(m,k), m.slot == s, t.id() == m.journal.id(), t.key() == Mark::Send,
    ensures pair == (m.journal,m.history), bound(pair.0,pair.1,k,*t),
        protects_slot(pair.1,k,m.end,s),
{
    t.agree(&m.journal);
    (m.journal,m.history)
}

// The covered claim happens outside the lock. Closing can win that race.
fn publish_cut<T,M: Shutdown<H>,R,H>(q: &mut [Option<T>;2],s: &mut Slot<T>,k: Key,end: u64,flushed: u64,
    row: &mut Row<M,R,H,T>,close: bool,Tracked(h): Tracked<&mut History>)
    requires protects_slot(*old(h),k,end,*old(s)), old(row).receipt == Some(end), old(row).key == k,
        *old(s) == Slot::Sending || *old(s) == Slot::Closed,
    ensures protects_slot(*final(h),k,end,*final(s)), final(h).log.id() == old(h).log.id(),
        close || *old(s) == Slot::Closed ==> *final(s) == Slot::Closed,
        !close && end > flushed ==> *final(s) == *old(s),
        !close && end <= flushed && *old(s) == Slot::Sending ==> *final(s) == Slot::Flushed,
        *final(s) == Slot::Flushed ==> final(h).log@[k] == Decision::Covered(end,flushed),
        final(row).receipt == if end <= flushed { None } else { Some(end) },
        final(row).key == k, final(row).mail == old(row).mail,
{
    let target = routes::claim(row,flushed);
    let claimed = target.is_some();
    assert(claimed ==> *target.unwrap() == old(row).mail);
    if close { let _ = locked::close(q,s); }
    if claimed { s.flush(); }
    proof {
        if !h.log@.contains_key(k) && (close || claimed) {
            let d = if close { Decision::Closed } else { Decision::Covered(end,flushed) };
            let tracked entry = h.log.insert(k,d);
            h.stamp = Some(entry.persist());
        }
    }
}

// Duplicate evidence, never the driver's one-shot right to claim the end.
proof fn remember<T>(tracked h: &History,k: Key,end: u64,s: Slot<T>) -> (tracked f: Fact)
    requires protects_slot(*h,k,end,s), s == Slot::Closed || s == Slot::Flushed,
    ensures f.id() == h.log.id(), f.key() == k, f.value() == h.log@[k], resolved(f.value(),end),
{ h.stamp.tracked_borrow().duplicate() }

fn recheck<T>(s: &Slot<T>,k: Key,end: u64,Tracked(h): Tracked<&History>,Tracked(f): Tracked<&Fact>)
    -> (r: Result<bool,()>)
    requires protects_slot(*h,k,end,*s), f.id() == h.log.id(), f.key() == k,
    ensures r != Ok(false), r.is_err() == (*s == Slot::Closed),
        r == Ok(true) ==> f.value() is Covered && resolved(f.value(),end),
        f.value() == Decision::Closed ==> r.is_err(),
{
    proof { f.agree(&h.log); }
    s.receipt()
}

// Mail::new binds a fresh Arc to the admitted key; Endpoint holds its clone.
uninterp spec fn issuer<M>(mail: M) -> Key;

// Await may span arbitrary driver steps. Only the mailbox identity survives.
fn after_wake<'a,T,M>(s: &Slot<T>,k: Key,mail: &'a M,Tracked(m): Tracked<Released<T>>,Tracked(t): Tracked<&Ticket>)
    -> (r: (Result<Option<&'a M>,()>,Tracked<Released<T>>))
    requires issuer(*mail) == k, sealed(m,k), m.slot == *s, t.id() == m.journal.id(), t.key() == Mark::Send,
    ensures sealed(r.1@,k), r.1@.slot == *s, r.1@.journal == m.journal,
        r.0 == Ok(Some(mail)) <==> *s != Slot::Closed && *s != Slot::Flushed,
        r.1@.history == m.history, r.1@.end == m.end, bound(r.1@.journal,r.1@.history,k,*t),
        r.0.is_err() == m.journal@.contains_key(Mark::Closed),
        r.0 == Ok(None) <==> *s == Slot::Flushed,
        r.0 == Ok(None) ==> m.journal@[Mark::End] == Entry::Offset(m.end)
            && m.history.log@[k] is Covered && resolved(m.history.log@[k],m.end),
{
    let ghost end = m.end;
    let tracked (j,h) = acquire(m,k,*s,t);
    let r = locked::finish(mail,s);
    let tracked (restored,_) = release(j,h,k,end,*s,t);
    (r,Tracked(restored))
}

// No assumption about the current slot or the number of intervening polls.
fn first_relock_after_close<T,M>(s: &Slot<T>,k: Key,mail: &M,Tracked(m): Tracked<Released<T>>,
    Tracked(t): Tracked<&Ticket>,Tracked(shut): Tracked<&Ticket>) -> (r: Result<bool,()>)
    requires issuer(*mail) == k, sealed(m,k), m.slot == *s, t.id() == m.journal.id(), t.key() == Mark::Send,
        shut.id() == t.id(), shut.key() == Mark::Closed,
    ensures r.is_err(),
{
    proof { shut.agree(&m.journal); }
    let (result,_) = after_wake(s,k,mail,Tracked(m),Tracked(t));
    assert(result.is_err());
    s.receipt()
}

// A cancellation after publication cannot revoke the historical fact or
// turn a subsequent read of the closed slot into success.
fn late_close<T>(q: &mut [Option<T>;2],s: &mut Slot<T>,k: Key,end: u64,Tracked(h): Tracked<&History>)
    requires protects_slot(*h,k,end,*old(s)), *old(s) == Slot::Closed || *old(s) == Slot::Flushed,
    ensures protects_slot(*h,k,end,*final(s)), *final(s) == Slot::Closed,
{
    let tracked fact = remember(h,k,end,*s);
    let _ = locked::close(q,s);
    let r = recheck(s,k,end,Tracked(h),Tracked(&fact));
    assert(r.is_err());
}

// Arbitrary polls after selection. A close can precede publication under
// the lock, even after the driver claimed the byte offset. At the final
// cut force teardown rather than assume a stalled transport makes progress.
fn settle<T, M: Shutdown<H>, R, H, P: output::Payload, W: Transport>(initial_c: Batch, initial_p: Chain<P>, io: &mut W,
    selected: u64, mut flushed: u64, end: u64, key: Key, sender:&M, row: &mut Row<M,R,H,T>, initial: Slot<T>, turns: usize,
    close_at: usize, race: bool,Tracked(journal): Tracked<Journal>,Tracked(guard): Tracked<History>,
    Tracked(ticket): Tracked<&Ticket>) -> (success: bool)
    requires issuer(*sender) == key, old(row).key == key, old(row).mail == *sender, old(row).receipt == Some(end),
        bound(journal,guard,key,*ticket), !journal@.contains_key(Mark::End),
        !journal@.contains_key(Mark::Closed), protects_slot(guard,key,end,initial),
        valid(initial_c, initial_p), selected == accepted(*old(io)).len() + remaining(initial_c, initial_p).len(),
        flushed == covered(*old(io)) <= accepted(*old(io)).len(),
        flushed < end <= selected, initial == Slot::Sending || initial == Slot::Closed,
    ensures success ==> end <= covered(*final(io)) <= accepted(*final(io)).len(),
        accepted(*final(io)).is_prefix_of(accepted(*old(io)) + remaining(initial_c, initial_p)),
        success && end == selected ==> accepted(*final(io)) == accepted(*old(io)) + remaining(initial_c, initial_p),
        initial == Slot::Closed ==> !success,
{
    let mut c = initial_c;
    let mut p = initial_p;
    let mut slot = initial;
    let mut queue = [None,None];
    let tracked mut h = guard;
    let tracked mut j = journal;
    proof { let tracked _end = j.insert(Mark::End,Entry::Offset(end)).persist(); }
    let ghost wire = accepted(*io) + remaining(c, p);
    let mut i = 0;
    while i < turns
        invariant i <= turns, valid(c, p), row.receipt == Some(end), row.key == key, row.mail == *sender, issuer(*sender) == key,
            selected == wire.len(), wire == accepted(*io) + remaining(c, p),
            wire == accepted(*old(io)) + remaining(initial_c, initial_p),
            flushed == covered(*io) <= accepted(*io).len(),
            slot == initial, slot == Slot::Sending || slot == Slot::Closed, protects_slot(h,key,end,slot),
            bound(j,h,key,*ticket), !j@.contains_key(Mark::Closed),
            j@.contains_key(Mark::End), j@[Mark::End] == Entry::Offset(end),
        decreases turns - i,
    {
        if i == close_at && !race { break; }
        if !poll(&mut c, &mut p, io, selected, &mut flushed, true, true) { break; }
        publish_cut(&mut queue,&mut slot,key,end,flushed,row,i == close_at && end <= flushed,Tracked(&mut h));
        if row.receipt.is_none() {
            let again = routes::claim(row, u64::MAX);
            assert(again.is_none());
            let tracked fact = remember(&h,key,end,slot);
            let tracked (m,_) = release(j,h,key,end,slot,ticket);
            let (r,Tracked(restored)) = after_wake(&slot,key,sender,Tracked(m),Tracked(ticket));
            proof { fact.agree(&restored.history.log); }
            assert(r.is_ok() ==> r == Ok(None));
            assert(initial == Slot::Closed ==> r.is_err());
            assert(accepted(*io).is_prefix_of(wire));
            if end == selected { assert(accepted(*io) =~= wire); }
            return r.is_ok();
        }
        if i == close_at { break; }
        if matches!(slot,Slot::Sending) {
            let tracked (m,_) = release(j,h,key,end,slot,ticket);
            let (r,Tracked(waiting)) = after_wake(&slot,key,sender,Tracked(m),Tracked(ticket));
            let Ok(Some(mail)) = r else { unreachable!() };
            assert(*mail == row.mail);
            proof {
                let tracked (same_j,same_h) = acquire(waiting,key,slot,ticket);
                j = same_j;
                h = same_h;
            }
        }
        i += 1;
    }
    assert(accepted(*io).is_prefix_of(wire));
    publish_cut(&mut queue,&mut slot,key,end,flushed,row,true,Tracked(&mut h));
    slot.flush();
    let tracked (m,shut) = release(j,h,key,end,slot,ticket);
    let r = first_relock_after_close(&slot,key,sender,Tracked(m),Tracked(ticket),Tracked(shut.tracked_borrow()));
    assert(r.is_err());
    false
}

// The same close step handles removal on either side of selection.
fn retired<T,M>(q:&mut [Option<T>;2], slot:&mut Slot<T>, key:Key, mail:&M, end:u64,
    Tracked(j):Tracked<Journal>, Tracked(guard):Tracked<History>, Tracked(ticket):Tracked<&Ticket>)
    requires issuer(*mail) == key, bound(j,guard,key,*ticket), !j@.contains_key(Mark::Closed),
        !j@.contains_key(Mark::End), !guard.log@.contains_key(key),
    ensures *final(slot) == Slot::Closed,
{
    let _ = locked::close(q,slot);
    let tracked mut h = guard;
    proof { h.stamp = Some(h.log.insert(key,Decision::Closed).persist()); }
    let tracked (m,shut) = release(j,h,key,end,*slot,ticket);
    let r = first_relock_after_close(slot,key,mail,Tracked(m),Tracked(ticket),Tracked(shut.tracked_borrow()));
    assert(r.is_err());
}

// The final grant can follow earlier fragments and other streams' frames.
fn terminal_grant<P: credit::Command,W:Transport,M:Shutdown<H>,R,H>(
    mut c:Batch, mut payload:Chain<P>, mut selected:u64, flushed:u64, streams:&mut Streams, io:&mut W,
    mut live:VecDeque<Row<M,R,H,P>>, index:usize, high:u32, mail:&M, key:Key, mut slot:Slot<P>,
    steps:VecDeque<routing::Change<M,R,H,P>>, turns:usize, close_at:usize, race:bool,
    Tracked(journal):Tracked<Journal>, Tracked(guard):Tracked<History>, Tracked(ticket):Tracked<&Ticket>)
    -> (success:bool)
    requires index < live@.len(), routing::indexed(live@,high), issuer(*mail) == key,
        bound(journal,guard,key,*ticket), !journal@.contains_key(Mark::End), !journal@.contains_key(Mark::Closed),
        slot == Slot::Sending, protects_slot(guard,key,0,slot),
        c.entry(), valid(c,payload), selected == accepted(*old(io)).len() + remaining(c,payload).len(),
        flushed == covered(*old(io)) <= accepted(*old(io)).len(), streams::valid(*old(streams)),
        ({
            let row = live@[index as int]; let a = row.command.unwrap();
            let n = (bytes(a).len() - row.offset) as usize;
            &&& row.key == key && row.mail == *mail && row.receipt.is_none() && row.command.is_some()
            &&& bytes(a) == ticket.value()->Command_1 && credit::terminal(a)
            &&& row.offset <= bytes(a).len() <= 16384 && selected + 9 + n <= u64::MAX
            &&& credit::fits(a,n,prefix(c).len(),payload)
            &&& streams::suffix(*old(streams),key,credit::left(a,row.offset))
            &&& if credit::headers(a) { row.offset == 0 } else { streams::allowance(*old(streams),key) == n }
        }),
    ensures ({
        let row = live@[index as int]; let a = row.command.unwrap();
        let n = (bytes(a).len() - row.offset) as usize;
        let wire = accepted(*old(io)) + remaining(c,payload) + credit::frame(a,row.offset,key,n);
        &&& streams::committed(*old(streams),*final(streams),key,if credit::headers(a) { 0 } else { n as u32 },true)
        &&& accepted(*final(io)).is_prefix_of(wire)
        &&& success ==> accepted(*final(io)) == wire && covered(*final(io)) == wire.len()
    }),
{
    let row = &mut live[index];
    let ghost item = row.command.unwrap();
    let ghost pos = row.offset;
    let choice = credit::select(&mut c,&mut payload,&mut selected,streams,(row.key,false),
        &mut row.command,&mut row.offset,&mut row.receipt);
    assert(choice == Some(true) && row.command.is_none());
    proof {
        let n = (bytes(item).len() - pos) as usize;
        let frame = credit::frame(item,pos,key,n);
        fragment(item,key,pos,n,bytes(item).take(pos as int),frame);
        assert(bytes(item).take(pos as int) + frame.skip(9) == ticket.value()->Command_1);
    }
    let ghost original = *row;
    assert(live@[index as int] == original);
    assert(routing::tracks(live@,high,original,false));
    let (lost,_) = routing::follow(&mut live,high,key,Ghost(original),steps);
    let hit = routes::find(&live,key.id());
    if let Some(old_row) = lost {
        assert(hit.is_none() && old_row.mail == *mail);
        let mut q = [None,None];
        retired(&mut q,&mut slot,key,mail,selected,Tracked(journal),Tracked(guard),Tracked(ticket));
        false
    } else {
        let i = hit.unwrap();
        assert(live@[i as int].mail == *mail && live@[i as int].receipt == Some(selected));
        settle(c,payload,io,selected,flushed,selected,key,mail,&mut live[i],slot,turns,close_at,race,
            Tracked(journal),Tracked(guard),Tracked(ticket))
    }
}

// A terminal command through the actual queue, both wire layouts, any
// number of short polls, and resolution. No credit operation during retry.
fn terminal_command<P: credit::Command, W: Transport, A: Counter, M: Shutdown<H>, R, H>(
    mut c: Batch, item: P, key: Key, streams: &mut Streams, io: &mut W,
    mut live: VecDeque<Row<M,R,H,P>>, mailbox: M, sender: &M,
    queued_steps: VecDeque<routing::Change<M,R,H,P>>, steps: VecDeque<routing::Change<M,R,H,P>>,
    server: &mut A, used: &mut A, queued: &mut A, limit: usize,
    mut selected: u64, flushed: u64, turns: usize, close_at: usize, race: bool,
    stale_signal: bool) -> (success: bool)
    requires *sender == mailbox, issuer(mailbox) == key, routing::indexed(live@,streams::key_id(key)),
        forall|i:int| 0 <= i < live@.len() ==> streams::key_id(live@[i].key) < streams::key_id(key),
        c.entry(), prefix(c).len() == 0, selected == accepted(*old(io)).len(),
        flushed == covered(*old(io)) <= selected, selected + 9 + bytes(item).len() <= u64::MAX,
        credit::terminal(item), bytes(item).len() <= 16384,
        streams::valid(*old(streams)), streams::suffix(*old(streams),key,credit::left(item,0)),
        !credit::headers(item) ==> streams::allowance(*old(streams),key) == bytes(item).len(),
        net(*old(server)) >= 0, net(*old(used)) >= 0, net(*old(queued)) >= 0,
    ensures net(*final(server)) == net(*old(server)), net(*final(used)) == net(*old(used)),
        net(*final(queued)) == net(*old(queued)),
        ({
            let n = bytes(item).len() as usize;
            let wire = accepted(*old(io)) + credit::frame(item, 0, key, n);
            let debit: u32 = if credit::headers(item) { 0 } else { n as u32 };
            &&& streams::committed(*old(streams),*final(streams),key,debit,true) || (!success && *final(streams) == *old(streams))
            &&& accepted(*final(io)).is_prefix_of(wire)
            &&& success ==> accepted(*final(io)) == wire && covered(*final(io)) == wire.len()
        }),
{
    let n = item.data().len();
    let Ok(mut charge) = ledger::reserve(server, used, queued, limit, n, true) else { return false; };
    let mut q = [None, None];
    let mut slot = Slot::Empty;
    let new = Row { key, mail: mailbox, command: None, offset: 0, receipt: None,
        request: None, child: None, finished: false, draining: false, expires: 0 };
    routes::admit(&mut live,new);
    assert(live@[live@.len()-1] == new);
    assert(routing::tracks(live@,streams::key_id(key),new,false));
    let r = locked::enqueue(sender, &mut q, &mut slot, item, true);
    let Ok(Some(mail)) = r else { unreachable!() };
    let tracked (j,h,ticket) = submit(key,item,slot);
    let tracked (mut waiting,_) = release(j,h,key,0,slot,&ticket);
    // The driver can acquire directly, or the waiter can consume a stored signal first.
    if stale_signal {
        let (pending,Tracked(restored)) = after_wake(&slot,key,mail,Tracked(waiting),Tracked(&ticket));
        assert(pending == Ok(Some(mail)));
        proof { waiting = restored; }
    }
    let tracked (journal,guard) = acquire(waiting,key,slot,&ticket);
    let (early,high) = routing::follow(&mut live,key.id(),key,Ghost(new),queued_steps);
    let found = routes::keyed(&live,key);
    if let Some(old_row) = early {
        assert(found.is_none() && old_row.mail == *mail);
        retired(&mut q,&mut slot,key,mail,0,Tracked(journal),Tracked(guard),Tracked(&ticket));
        ledger::shrink(server, used, queued, &mut charge, 0);
        return false;
    }
    let index = found.unwrap();
    let row = &mut live[index];
    assert(row.mail == *mail);
    row.command = locked::dequeue(&mut q, &mut slot);
    assert(row.command == Some(item));
    let payload = Chain { first: None, second: None };
    assert(remaining(c,payload) =~= Seq::empty());
    let ok = terminal_grant(c,payload,selected,flushed,streams,io,live,index,high,mail,key,slot,
        steps,turns,close_at,race,Tracked(journal),Tracked(guard),Tracked(&ticket));
    ledger::shrink(server, used, queued, &mut charge, 0);
    ok
}

spec fn sum(q: Seq<Amount>, output: bool) -> int
    decreases q.len(),
{
    if q.len() == 0 { 0 } else {
        sum(q.drop_last(), output) + if !output || q.last().output { q.last().n as int } else { 0 }
    }
}

proof fn nonnegative(q: Seq<Amount>, output: bool)
    ensures sum(q, output) >= 0,
    decreases q.len(),
{
    if q.len() > 0 { nonnegative(q.drop_last(), output); }
}

// Execute any number of reservations with optional immediate shrink, then
// discharge each surviving owner. Failed attempts can occur at any counter.
fn account<C: Counter>(server: &mut C, used: &mut C, queued: &mut C, limit: usize,
    requests: &[(usize, bool, usize)])
    requires net(*old(server)) >= 0, net(*old(used)) >= 0, net(*old(queued)) == 0,
    ensures net(*final(server)) == net(*old(server)), net(*final(used)) == net(*old(used)), net(*final(queued)) == 0,
{
    let mut live: Vec<Amount> = Vec::new();
    let mut i = 0;
    while i < requests.len()
        invariant i <= requests.len(), net(*old(server)) >= 0, net(*old(used)) >= 0,
            net(*server) == net(*old(server)) + sum(live@, false),
            net(*used) == net(*old(used)) + sum(live@, false),
            net(*queued) == sum(live@, true),
        decreases requests.len() - i,
    {
        proof { nonnegative(live@, false); nonnegative(live@, true); }
        let (n, output, keep) = requests[i];
        if let Ok(mut a) = ledger::reserve(server, used, queued, limit, n, output) {
            if keep < n { ledger::shrink(server, used, queued, &mut a, keep); }
            let ghost prior = live@;
            live.push(a);
            assert(live@.drop_last() =~= prior);
        }
        i += 1;
    }
    while live.len() > 0
        invariant net(*old(server)) >= 0, net(*old(used)) >= 0,
            net(*server) == net(*old(server)) + sum(live@, false),
            net(*used) == net(*old(used)) + sum(live@, false),
            net(*queued) == sum(live@, true),
        decreases live.len(),
    {
        let ghost prior = live@;
        let mut a = live.pop().unwrap();
        assert(live@ =~= prior.drop_last());
        proof { nonnegative(live@, false); nonnegative(live@, true); }
        ledger::shrink(server, used, queued, &mut a, 0);
    }
}

fn handover<C: Counter>(server: &mut C, used: &mut C, queued: &mut C, limit: usize,
    buf: &mut Vec<u8>, replacement: Vec<u8>, len: usize, start: usize)
    requires net(*old(server)) >= 0, net(*old(used)) >= 0, net(*old(queued)) >= 0,
        start <= len <= old(buf).len() == 16384, replacement.len() == 16384,
    ensures net(*final(server)) == net(*old(server)), net(*final(used)) == net(*old(used)),
        net(*final(queued)) == net(*old(queued)),
{
    let mut pages = std::collections::VecDeque::new();
    if let Ok(a) = ledger::reserve(server, used, queued, limit, 16384, false) {
        ledger::install(&mut pages, buf, replacement, len, a);
        let mut offset = start;
        let mut through = start as u32;
        let (page, mut held, skip, wait) = ledger::take(&mut pages,&mut offset,&mut through,false).unwrap();
        assert(wait);
        assert(page@ == old(buf)@.take(len as int) && held == a && held.n == 16384);
        assert(skip == start && through == len && offset == 0);
        let ghost prior = ledger::refunds(*used);
        ledger::shrink(server, used, queued, &mut held, 0);
        let again = ledger::take(&mut pages,&mut offset,&mut through,false);
        assert(again.is_none() && ledger::refunds(*used) == prior.push(16384));
    }
}

fn teardown<C: Counter>(server: &mut C, used: &mut C, queued: &mut C, base: usize, limit: usize,
    requests: &[(usize, bool, usize)])
    requires net(*old(server)) == base, net(*old(used)) == base, net(*old(queued)) == 0,
    ensures net(*final(server)) == 0, net(*final(used)) == base, net(*final(queued)) == 0,
{
    account(server, used, queued, limit, requests);
    settlement::release_base(server, base);
}

fn abandon<T,M>(mut q: [Option<T>; 2], mut slot: Slot<T>, item: T,key: Key,sender:&M)
    requires issuer(*sender) == key, locked::packed(q), slot == Slot::Empty,
{
    let r = locked::enqueue(sender, &mut q, &mut slot, item, true);
    let Ok(Some(mail)) = r else { unreachable!() };
    let tracked (j,mut h,ticket) = submit(key,item,slot);
    let (discarded, _) = locked::close(&mut q, &mut slot);
    assert(discarded == Slot::Ready(item));
    let (again, _) = locked::close(&mut q, &mut slot);
    assert(again == Slot::Closed);
    let next = locked::dequeue(&mut q, &mut slot);
    assert(next.is_none());
    proof { h.stamp = Some(h.log.insert(key,Decision::Closed).persist()); }
    let tracked (m,shut) = release(j,h,key,0,slot,&ticket);
    let r = first_relock_after_close(&slot,key,mail,Tracked(m),Tracked(&ticket),Tracked(shut.tracked_borrow()));
    assert(r.is_err());
}
}
