//! One driver key, from admission through the last owner of its mailbox.
use crate::{credit, locked, routes::{self, Row, Shutdown}, routing::{self, Change, Removal},
    streams::{self, Action, Error}, Key, Slot, Streams};
use std::collections::VecDeque;
use vstd::prelude::*;

verus! {
enum Outcome {
    ReplyFlushed(u64, u64), // command end, covering frontier
    ResetSent, // outbound reset decision; stale cancel need not queue a frame
    ResetReceived,
    ConnectionLost,
}

// Count actual terminal selections and claims. In particular, don't make the
// proof true by suppressing a second append to a nonempty log.
struct Log {
    ends: Seq<u64>,
    results: Seq<Outcome>,
}

spec fn live<M: Shutdown<H>,R,H,C>(row: Row<M,R,H,C>, slot: Slot<C>, queue:[Option<C>;2], log: Log) -> bool {
    &&& locked::packed(queue)
    &&& row.request.is_some() ==> row.command.is_none() && log.ends.len() == 0 && log.results.len() == 0
        && queue[0].is_none() && (slot == Slot::Empty || slot == Slot::Closed)
    &&& log.ends.len() == (row.receipt.is_some() as int) + (row.finished as int) <= 1
    &&& row.receipt.is_some() ==> row.receipt == Some(log.ends[0])
    &&& log.ends.len() > 0 ==> row.command.is_none()
    &&& slot == Slot::Flushed ==> row.finished
    // A failed spawn closes the mailbox and can queue REFUSED_STREAM before collect.
    &&& log.results.len() <= 1
    &&& !row.finished && log.results.len() != 0 ==> log.results[0] is ResetSent
        && slot == Slot::Closed && row.request.is_none() && row.command.is_none() && log.ends.len() == 0
    &&& row.finished ==> log.results.len() == 1 && match log.results[0] {
        Outcome::ReplyFlushed(end,frontier) => end == log.ends[0] && end <= frontier,
        _ => false,
    }
}

enum Visit<H,C> {
    Launch(Result<Option<H>,()>), Join, Close, Submit(C), Collect(u64,bool,bool,C),
    Complete(u64,bool), Receipt(u64,bool,bool), Observe,
}

// Other streams and partial grants need not stand still. Complete is the
// last-fragment block of credit::select, not an arbitrary receipt assignment.
fn visit<M: Shutdown<H>,R,H,C: credit::Command>(row:&mut Row<M,R,H,C>, slot:&mut Slot<C>,
    queue:&mut [Option<C>;2], mut s:Streams, controls:&mut VecDeque<Action<'static>>,
    event:Visit<H,C>, Ghost(before):Ghost<Log>) -> (out:(Option<Removal>,Ghost<Log>))
    requires live(*old(row),*old(slot),*old(queue),before), streams::valid(s),
    ensures live(*final(row),*final(slot),*final(queue),out.1@), final(row).key == old(row).key,
        final(row).mail == old(row).mail, before.ends.is_prefix_of(out.1@.ends),
        before.results.is_prefix_of(out.1@.results),
        *old(slot) == Slot::Closed ==> *final(slot) == Slot::Closed,
{
    let ghost mut log = before;
    let mut retire = None;
    match event {
        Visit::Launch(child) => {
            if row.request.take().is_some() {
                match child {
                    Ok(handle) => row.child = handle,
                    Err(()) => {
                        let _ = locked::close(queue,slot);
                        if routes::cancel(&mut s,controls,row.key,true).is_ok() {
                            proof { log.results = log.results.push(Outcome::ResetSent); }
                        } else { retire = Some(Removal::Exit); }
                    },
                }
            }
        },
        Visit::Join => routes::joined(row),
        Visit::Close => { let _ = locked::close(queue,slot); },
        Visit::Submit(cmd) => {
            let end = cmd.end();
            if row.request.is_none() && matches!(slot,Slot::Empty) && (end || queue[1].is_none()) {
                let _ = locked::enqueue(&row.mail,queue,slot,cmd,end);
            }
        },
        Visit::Collect(now,returned,started,fallback) => {
            let plan = routes::collect(row,slot,now,returned && row.request.is_none(),started);
            if plan.fallback { let _ = slot.publish(fallback); }
            if plan.load { row.command = locked::dequeue(queue,slot); }
            if plan.close {
                retire = Some(if routes::cancel(&mut s,controls,row.key,false).is_ok() {
                    Removal::Local
                } else { Removal::Exit });
            }
        },
        Visit::Complete(selected,refill) => {
            if let Some(cmd) = &row.command {
                let end = cmd.end();
                credit::complete(&mut row.command,&mut row.offset,&mut row.receipt,end,selected);
                if end { proof { log.ends = log.ends.push(selected); } }
                else if refill { row.command = locked::dequeue(queue,slot); }
            }
        },
        Visit::Receipt(flushed,returned,race) => {
            let ghost end = row.receipt;
            if let Some(mail) = routes::claim(row,flushed) {
                assert(*mail == old(row).mail);
                proof { log.results = log.results.push(Outcome::ReplyFlushed(end.unwrap(),flushed)); }
                if race { let _ = locked::close(queue,slot); }
                slot.flush();
                let ghost q = controls@;
                let ghost protocol = s;
                if routes::cancel(&mut s,controls,row.key,false).is_err() {
                    retire = Some(Removal::Exit);
                } else if routes::done(row,returned) {
                    retire = Some(Removal::Local);
                }
                assert(streams::local_end(protocol,row.key) ==> controls@ == q ||
                    controls@ == q.push(Action::Reset(streams::key_id(row.key),Error::NoError)));
            }
        },
        Visit::Observe => {
            if let Ok(None) = locked::finish(&row.mail,slot) {
                assert(log.results.len() == 1 && log.results[0] is ReplyFlushed);
            }
        },
    }
    (retire,Ghost(log))
}

// The reset for an unread upload is cleanup, even if no handler remains.
// Cancel once more as collect can do after join. A stale key emits nothing.
fn cleanup(s:&mut Streams,q:&mut VecDeque<Action<'static>>,key:Key)
    requires streams::valid(*old(s)), streams::local_end(*old(s),key),
    ensures final(q)@ == old(q)@ || final(q)@ == old(q)@.push(Action::Reset(streams::key_id(key),Error::NoError)),
{
    if routes::cancel(s,q,key,false).is_ok() {
        let ghost once = q@;
        let _ = routes::cancel(s,q,key,false);
        assert(q@ == once);
    }
}

// The exit event accounts for a still outstanding row, not a second result
// for a reply retained while waiting for its child or a handed-off endpoint.
fn retire<M:Shutdown<H>,R,H,C>(Ghost(row):Ghost<Row<M,R,H,C>>,slot:&mut Slot<C>,queue:&mut [Option<C>;2],cause:Removal,
    Ghost(log):Ghost<Log>) -> (out:Ghost<Seq<Outcome>>)
    requires live(row,*old(slot),*old(queue),log),
    ensures *final(slot) == Slot::Closed, log.results.is_prefix_of(out@), out@.len() == 1,
        log.results.len() > 0 ==> out@ == log.results,
        log.results.len() == 0 ==> out@[0] == match cause {
            Removal::Local => Outcome::ResetSent, Removal::Peer => Outcome::ResetReceived,
            Removal::Exit => Outcome::ConnectionLost,
        },
{
    let _ = locked::close(queue,slot);
    assert(locked::waiting(*queue,*slot).len() == 0);
    let ghost refused = log.results.len() == 1 && log.results[0] is ResetSent;
    let ghost result = if row.finished || refused { log.results } else {
        log.results.push(match cause {
            Removal::Local => Outcome::ResetSent, Removal::Peer => Outcome::ResetReceived,
            Removal::Exit => Outcome::ConnectionLost,
        })
    };
    Ghost(result)
}

// False conclusions about the same post-flush row. Each must fail at the
// assertion, not while establishing the preconditions of retire.
#[cfg(h2_count_cleanup)]
fn count_cleanup<M:Shutdown<H>,R,H,C>(row:Row<M,R,H,C>, mut slot:Slot<C>, mut q:[Option<C>;2], Ghost(log):Ghost<Log>)
    requires live(row,slot,q,log), row.finished,
{
    let result = retire::<M,R,H,C>(Ghost(row),&mut slot,&mut q,Removal::Local,Ghost(log));
    assert(result@.len() == 2);
}

#[cfg(h2_replace_reply)]
fn replace_reply<M:Shutdown<H>,R,H,C>(row:Row<M,R,H,C>, mut slot:Slot<C>, mut q:[Option<C>;2], Ghost(log):Ghost<Log>)
    requires live(row,slot,q,log), row.finished,
{
    let result = retire::<M,R,H,C>(Ghost(row),&mut slot,&mut q,Removal::Exit,Ghost(log));
    assert(result@[0] is ConnectionLost);
}

type Moves<M,R,H,C> = VecDeque<Change<M,R,H,C>>;

// Between any two visits run an arbitrary structural history, including
// removal and reuse of the index. End the finite trace with driver teardown.
fn lifetime<M:Shutdown<H>,R,H,C:credit::Command>(mut rows:VecDeque<Row<M,R,H,C>>, key:Key,
    mail:M, request:Option<R>, command:Option<C>, expires:u64,
    mut steps:VecDeque<(Moves<M,R,H,C>,Visit<H,C>,Streams)>) -> (result:Ghost<Seq<Outcome>>)
    requires routing::indexed(rows@,streams::key_id(key)), request.is_none() || command.is_none(),
        forall|i:int| 0 <= i < steps@.len() ==> streams::valid(steps@[i].2),
        forall|i:int| 0 <= i < rows@.len() ==> streams::key_id(rows@[i].key) < streams::key_id(key),
    ensures result@.len() == 1,
        match result@[0] { Outcome::ReplyFlushed(end,f) => end <= f, _ => true },
{
    let mut high = key.id();
    let row = routes::open(key,mail,request,command,expires);
    routes::admit(&mut rows,row);
    let ghost mut current = row;
    let mut queue = [None,None];
    let mut slot = Slot::Empty;
    let mut controls = VecDeque::new();
    let ghost mut log = Log { ends: Seq::empty(), results: Seq::empty() };
    assert(rows@[rows@.len()-1] == row);
    while steps.len() > 0
        invariant routing::tracks(rows@,high,current,false), current.key == key, current.mail == mail,
            live(current,slot,queue,log),
            forall|i:int| 0 <= i < steps@.len() ==> streams::valid(steps@[i].2),
        decreases steps@.len(),
    {
        let (moves,event,s) = steps.pop_front().unwrap();
        let (lost,next,cause) = routing::follow(&mut rows,high,key,Ghost(current),moves);
        high = next;
        let hit = routes::keyed(&rows,key);
        if let Some(removed) = lost {
            assert(hit.is_none());
            return retire::<M,R,H,C>(Ghost(removed),&mut slot,&mut queue,cause.unwrap(),Ghost(log));
        }
        let i = hit.unwrap();
        let ghost before = rows@;
        let (remove,Ghost(after)) = visit(&mut rows[i],&mut slot,&mut queue,s,&mut controls,event,Ghost(log));
        proof {
            assert(log.results.len() == 1 ==> after.results == log.results);
            log = after;
            current = rows@[i as int];
            assert(rows@ == before.update(i as int,current));
            assert(routing::tracks(rows@,high,current,false));
        }
        if let Some(cause) = remove {
            if matches!(cause,Removal::Exit) { break; }
            let removed = routes::retire_row(&mut rows,i);
            return retire::<M,R,H,C>(Ghost(removed),&mut slot,&mut queue,cause,Ghost(log));
        }
    }
    assert(rows@.contains(current));
    routes::teardown(&mut rows);
    retire::<M,R,H,C>(Ghost(current),&mut slot,&mut queue,Removal::Exit,Ghost(log))
}
}
