use crate::{routes::{self, Row, Shutdown}, streams::{self, key_id, Action}, Key, Streams};
use std::collections::VecDeque;
use vstd::prelude::*;

verus! {
// Track any queued reset by position, even if equal frames occur twice.
// Appending a suffix leaves the position and rank unchanged.
fn control_step<T>(last: &mut Option<u32>, alt: &mut bool, q: &mut VecDeque<T>, Ghost(i): Ghost<int>)
    -> (r: routes::First<T>)
    requires 0 <= i < old(q)@.len(),
    ensures match r {
        routes::First::Control(x) if i == 0 => x == old(q)@[i],
        _ => {
            let j = if r is Control { i - 1 } else { i };
            &&& 0 <= j < final(q)@.len() && final(q)@[j] == old(q)@[i]
            &&& 2*j + (*final(alt) as int) + (final(last).is_some() as int)
                < 2*i + (*old(alt) as int) + (old(last).is_some() as int)
        },
    },
{
    routes::first(last,alt,q)
}

// At each call the peer chooses what the stream machine holds and whether the reply to the
// PING has arrived. Neither moves a deadline: a turn at the age and another a round trip
// later make the final cut. The history of the stream machine keeps every later request above it.
fn age_cannot_be_postponed(
    age: &mut routes::Age, first: &mut Streams, later: &mut Streams, closed: &mut bool,
    last: &mut Option<u32>, due: u64, now: u64, then: u64, ack: bool, ack2: bool,
)
    requires streams::valid(*old(first)), streams::valid(*old(later)),
        !streams::stopped(*old(first)), !streams::stopped(*old(later)), !*old(closed),
        *old(age) == routes::Age::Young(due), due <= now, now + routes::ROUND_TRIP <= then,
    ensures *final(age) == routes::Age::Cut, *final(closed), streams::stopped(*final(later)),
        *final(last) == Some(streams::dispatched(*old(later))),
        *final(last) == Some(streams::cut(*final(later))),
{
    routes::retire(age, first, closed, last, now, ack);
    routes::retire(age, later, closed, last, then, ack2);
}

// One arbitrary stream. Keeping the entire row here also keeps the command,
// mail identity and selected end together across shifts of the deque.
pub(crate) open spec fn indexed<M: Shutdown<H>,R,H,C>(q: Seq<Row<M,R,H,C>>, high: u32) -> bool {
    &&& forall|i:int| 0 <= i < q.len() ==> key_id(q[i].key) <= high
    &&& forall|i:int,j:int| 0 <= i < j < q.len() ==> key_id(q[i].key) != key_id(q[j].key)
}

pub(crate) open spec fn tracks<M: Shutdown<H>,R,H,C>(q: Seq<Row<M,R,H,C>>, high: u32,
    row: Row<M,R,H,C>, gone: bool) -> bool {
    &&& indexed(q,high) && key_id(row.key) <= high
    &&& forall|i:int| 0 <= i < q.len() && key_id(q[i].key) == key_id(row.key) ==> !gone && q[i] == row
    &&& !gone ==> q.contains(row)
}

// Derive the fresh-ID premise of follow from the codec event, even when
// the driver retains more rows than Streams. Other actions admit nothing.
fn receive<M:Shutdown<H>,R,H,C>(s:&mut Streams, live:&mut VecDeque<Row<M,R,H,C>>,
    frame:crate::h2::frame::Frame, allow:bool, mail:M, request:Option<R>, command:Option<C>, expires:u64)
    -> (opened:Option<Key>)
    requires streams::valid(*old(s)), streams::codec(frame), indexed(old(live)@,streams::high(*old(s))),
    ensures indexed(final(live)@,streams::high(*final(s))), streams::valid(*final(s)),
        streams::stopped(*old(s)) ==> opened.is_none() && final(live)@ == old(live)@,
        opened.is_some() ==> streams::dispatched(*final(s)) == key_id(opened.unwrap()),
        opened.is_some() ==> streams::high(*old(s)) < key_id(opened.unwrap()) == streams::high(*final(s)),
        opened.is_some() ==> final(live)@.last().key == opened.unwrap() && final(live)@.last().mail == mail,
        opened.is_none() ==> final(live)@ == old(live)@,
{
    let result = s.receive(frame,allow);
    proof { streams::admission(*old(s),*s,frame,result); }
    match result {
        Ok((Action::Open(key,_),_)) | Ok((Action::NotImplemented(key),_)) => {
            routes::admit(live,routes::open(key,mail,request,command,expires));
            Some(key)
        },
        _ => None,
    }
}

proof fn removed<M: Shutdown<H>,R,H,C>(q: Seq<Row<M,R,H,C>>, high: u32, row: Row<M,R,H,C>, gone: bool, i:int)
    requires tracks(q,high,row,gone), 0 <= i < q.len(),
    ensures tracks(q.remove(i),high,row,gone || q[i] == row),
{
    let r = q.remove(i);
    assert forall|j:int,k:int| 0 <= j < k < r.len() implies key_id(r[j].key) != key_id(r[k].key) by {
        assert(r[j] == q[if j < i { j } else { j+1 }]);
        assert(r[k] == q[if k < i { k } else { k+1 }]);
    }
    if !gone && q[i] != row {
        let j = choose|j:int| 0 <= j < q.len() && q[j] == row;
        assert(r[if j < i { j } else { j-1 }] == row);
    }
}

// A right turn is a left turn by the complementary length.
pub assume_specification<T,A:std::alloc::Allocator>[VecDeque::<T,A>::rotate_left](q:&mut VecDeque<T,A>, n:usize)
    requires n <= old(q)@.len(),
    ensures final(q)@ == old(q)@.skip(n as int) + old(q)@.take(n as int);

proof fn rotated<M: Shutdown<H>,R,H,C>(q: Seq<Row<M,R,H,C>>, high:u32, row:Row<M,R,H,C>, gone:bool, n:int)
    requires tracks(q,high,row,gone), 0 <= n <= q.len(),
    ensures tracks(q.skip(n) + q.take(n),high,row,gone),
{
    let r = q.skip(n) + q.take(n);
    let at = |j:int| if j < q.len()-n { j+n } else { j+n-q.len() };
    assert forall|j:int| 0 <= j < r.len() implies r[j] == q[at(j)] by {};
    assert forall|j:int,k:int| 0 <= j < k < r.len() implies key_id(r[j].key) != key_id(r[k].key) by {
        assert(at(j) != at(k));
        assert(key_id(q[at(j)].key) != key_id(q[at(k)].key));
    }
    if !gone {
        let j = choose|j:int| 0 <= j < q.len() && q[j] == row;
        assert(r[if j < n { j+q.len()-n } else { j-n }] == row);
    }
}

pub(crate) enum Change<M: Shutdown<H>,R,H,C> {
    Open(Row<M,R,H,C>), Reset(u32,bool), Cancel(Key), Remove(usize), Turn(usize), Exit,
}

#[derive(Clone, Copy)]
pub(crate) enum Removal { Local, Peer, Exit }

// Run to the end even after removal: later admissions can reuse the index.
pub(crate) fn follow<M: Shutdown<H>,R,H,C>(live:&mut VecDeque<Row<M,R,H,C>>, mut high:u32,
    key:Key, Ghost(row):Ghost<Row<M,R,H,C>>, mut steps:VecDeque<Change<M,R,H,C>>)
    -> (out:(Option<Row<M,R,H,C>>,u32,Option<Removal>))
    requires tracks(old(live)@,high,row,false), key == row.key,
    ensures tracks(final(live)@,out.1,row,out.0.is_some()), out.1 >= high,
        out.0.is_some() == out.2.is_some(), out.0.is_some() ==> out.0 == Some(row),
{
    let mut lost = None;
    let mut cause = None;
    let ghost start = high;
    while steps.len() > 0
        invariant tracks(live@,high,row,lost.is_some()), key == row.key, start <= high,
            lost.is_some() == cause.is_some(), lost.is_some() ==> lost == Some(row),
        decreases steps@.len(),
    {
        let ghost before = live@;
        let gone = lost.is_some();
        let change = steps.pop_front().unwrap();
        let peer = matches!(change, Change::Reset(_,true) | Change::Cancel(_));
        let cut = match change {
            Change::Open(new) => {
                let id = new.key.id();
                if id > high {
                    high = id;
                    routes::admit(live,new);
                    proof {
                        if !gone { let i = choose|i:int| 0 <= i < before.len() && before[i] == row; assert(live@[i] == row); }
                    }
                }
                continue;
            },
            Change::Turn(n) => {
                if n <= live.len() {
                    live.rotate_left(n);
                    proof { rotated(before,high,row,gone,n as int); }
                }
                continue;
            },
            Change::Reset(id,pending) => routes::reset_row(live,id,pending),
            Change::Cancel(k) => match routes::keyed(live,k) {
                Some(i) => Some(routes::retire_row(live,i)), None => None,
            },
            Change::Remove(i) => if i < live.len() { Some(routes::retire_row(live,i)) } else { None },
            Change::Exit => {
                while live.len() > 0
                    invariant tracks(live@,high,row,lost.is_some()), key == row.key,
                        lost.is_some() == cause.is_some(), lost.is_some() ==> lost == Some(row),
                    decreases live@.len(),
                {
                    let ghost q = live@;
                    let r = routes::exit(live).unwrap();
                    proof { assert(live@ =~= q.remove(0)); removed(q,high,row,lost.is_some(),0); }
                    if r.key.id() == key.id() { lost = Some(r); cause = Some(Removal::Exit); }
                }
                assert(lost.is_some());
                break;
            },
        };
        if let Some(r) = cut {
            proof {
                let i = choose|i:int| 0 <= i < before.len() && r == before[i] && live@ == before.remove(i);
                removed(before,high,row,gone,i);
            }
            if r.key.id() == key.id() {
                assert(!gone);
                lost = Some(r);
                cause = Some(if peer { Removal::Peer } else { Removal::Local });
            }
        }
        let hit = routes::find(live,key.id());
        assert(hit.is_some() == lost.is_none());
        assert(hit.is_some() ==> live@[hit.unwrap() as int] == row);
    }
    (lost,high,cause)
}

// Either wire slot can finish after its issuer has gone away.
fn completed<M:Shutdown<H>,R,H,C:crate::output::Payload>(live:&mut VecDeque<Row<M,R,H,C>>, high:u32,
    key:Key, Ghost(row):Ghost<Row<M,R,H,C>>, steps:VecDeque<Change<M,R,H,C>>, part:crate::output::Part<C>)
    -> (hit:Option<usize>)
    requires tracks(old(live)@,high,row,false), key == row.key, part.id == key_id(key),
        part.pos == part.end <= crate::output::bytes(part.cmd).len() <= 16384,
    ensures hit.is_some() ==> ({
        let i = hit.unwrap() as int;
        &&& i < final(live)@.len() && final(live)@[i].key == key && final(live)@[i].mail == row.mail
        &&& final(live)@[i].receipt == row.receipt
        &&& part.end < crate::output::bytes(part.cmd).len() ==> final(live)@[i].command == Some(part.cmd)
    }),
    hit.is_none() ==> forall|i:int| 0 <= i < final(live)@.len() ==> key_id(final(live)@[i].key) != part.id,
{
    let (lost,_,_) = follow(live,high,key,Ghost(row),steps);
    let (id,_,cmd) = crate::output::finish(Some(part)).unwrap();
    let ghost before = live@;
    let hit = routes::written(live,id,cmd);
    assert(lost.is_some() == hit.is_none());
    assert(lost.is_some() ==> live@ == before);
    hit
}
}
