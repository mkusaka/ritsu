use super::{Duration, Instant, ProtocolError};
use super::shutdown::{Outcome, Phase, Shutdown, Stop};
use super::waits::*;
use super::outgoing::Frames;
use super::frame::{Event, Role};
use super::chunk::Chunk;
use super::poll::{self, Outcome as Answer, Reason, Sample, Use};
use vstd::prelude::*;

verus! {
// One write or flush. Re-entry may be arbitrarily late. Interruptions and
// cancellation have no completion; progress or a final error ends this wait.
enum Poll { Cancel, Interrupted, Elapsed, Complete }
fn write_wait(start: Instant, limit: Duration, chance: Duration, mut polls: Vec<(Instant,Poll)>)
    requires start + limit <= u128::MAX,
{
    let mut slot = None;
    let mut late = false;
    arm(&mut slot,limit,move || -> (t: Instant) ensures t == start { start });
    let ghost mut retry_at = None;
    while polls.len() != 0
        invariant start + limit <= u128::MAX,
            late == retry_at.is_some(), slot.is_some(),
            slot == if late { retry_at } else { Some((start + limit) as u128) },
        decreases polls.len(),
    {
        let (now,step) = polls.pop().unwrap();
        let ghost before = slot;
        let end = arm(&mut slot,limit,move || -> (t: Instant) ensures t == now { now });
        assert(end == before);
        match step {
            Poll::Cancel | Poll::Interrupted => (),
            Poll::Complete => {
                let again = retry_write(&mut slot,&mut late,true,chance,|| now);
                assert(!again && !late && slot.is_none());
                return;
            },
            Poll::Elapsed => {
                if now.checked_add(chance).is_none() { return; }
                if !retry_write(&mut slot,&mut late,false,chance,move || -> (t: Instant) ensures t == now { now }) {
                    assert(retry_at.is_some() && slot == before);
                    return;
                }
                assert(retry_at.is_none());
                proof { retry_at = Some((now + chance) as u128); }
            },
        }
    }
}

// An open undivided sender polls the flush once before the timed wait. If it is done,
// the commit is exactly that of a successful timed (or untimed) flush. If not, the timed
// wait starts from the same state, so it arms its full limit or keeps an earlier one.
fn first_flush(mut chunk: Chunk<Instant>, mut delivered: u64, mut closed: bool, timed: bool, done: bool)
    requires chunk.sent == chunk.bytes.len(), chunk.unflushed,
{
    let ghost before = chunk;
    let ghost were_closed = closed;
    let ghost were_delivered = delivered;
    let mut deadline = chunk.deadline;
    let mut late = chunk.late;
    if timed && done {
        let again = retry_write(&mut deadline,&mut late,true,0,|| 0);
        assert(!again);
    }
    let pending = chunk.flush_pending();
    assert(pending);
    let committed = chunk.first_flush(done,timed,&mut delivered,&mut closed);
    assert(committed == done);
    assert(chunk.deadline == deadline && chunk.late == late);
    if !done {
        assert(chunk == before && delivered == were_delivered && closed == were_closed);
        return;
    }
    assert(chunk.done() && chunk.bytes@ == before.bytes@);
    assert(delivered == before.messages && closed == (were_closed || before.closes));
}

// Polls after a limit. The environment may interrupt any number of them in a
// row. Only a poll that really waits, or the end of all repeats, is silence.
fn silence(mut polls: Vec<(std::task::Poll<usize>,bool)>, repeats: u32) {
    let mut left = repeats;
    let ghost mut interrupted: nat = 0;
    let ghost mut quiet = false;
    while polls.len() != 0
        invariant left + interrupted == repeats,
        decreases polls.len(),
    {
        let (poll,woken) = polls.pop().unwrap();
        let seen = look(poll,woken);
        proof {
            let sample = match poll {
                std::task::Poll::Ready(_) => Sample::Input,
                std::task::Poll::Pending => if woken { Sample::Pending(Reason::Interrupted,Some(())) }
                    else { Sample::ConfirmedEmpty },
            };
            let report = match seen { Look::Done(_) => Answer::Input, Look::Quiet => Answer::Empty, Look::Unknown => Answer::Unknown };
            assert(poll::checked((),sample,report));
            poll::safety((),sample,report,Use::End);
            quiet = poll::permits(report,Use::End);
        }
        match super::waits::settle(seen,&mut left) {
            std::task::Poll::Ready(Some(n)) => { assert(poll == std::task::Poll::Ready(n)); return; },
            std::task::Poll::Ready(None) => {
                assert(poll == std::task::Poll::<usize>::Pending);
                assert(quiet || interrupted == repeats);
                return;
            },
            std::task::Poll::Pending => {
                assert(poll == std::task::Poll::<usize>::Pending && woken);
                proof { interrupted = interrupted + 1; }
            },
        }
    }
}

// Continuously waiting for one unfinished message. A ping or a cancelled
// poll is not a received byte. Whatever the turns did, and however long they
// took, the message's limit stays at its start plus the span.
fn quiet(mut now: Instant, ka: KeepAlive, span: Duration, mut turns: Vec<(Duration,Option<Instant>)>)
    requires ka.received <= now, now + span <= u128::MAX,
        ka.interval.is_some() ==> ka.interval.unwrap() > 0,
{
    let start = now;
    let ghost idle = after(ka.received,ka.idle);
    let mut last = None;
    let mut ping = false;
    while turns.len() != 0
        invariant ka.received <= now, start + span <= u128::MAX, start <= now,
            ka.interval.is_some() ==> ka.interval.unwrap() > 0,
            last.is_some() ==> last.unwrap() <= now,
            idle == after(ka.received,ka.idle),
        decreases turns.len(),
    {
        let (elapsed,retry_at) = turns.pop().unwrap();
        let waited = now - start;
        let rest = message(now,true,Some(span),waited);
        assert(rest.is_some());
        assert(waited < span ==> rest.unwrap() == start + span);
        assert(waited >= span ==> rest == Some(now));
        let expired = ahead_expired(false,true,Some(span),waited);
        assert(expired == due(rest,now));
        let ghost alarm = ka.alarm(last);
        let w = ka.plan(now,rest,None,&mut last,&mut ping);
        assert(w.expired == (due(idle,now) || waited >= span));
        assert(due(alarm,now) ==> ping && last == Some(now));
        assert(!w.expired && w.wake.is_some() ==> w.wake.unwrap() > now);
        let end = earlier(w.wake,retry_at);
        assert(end.is_some() && end.unwrap() <= rest.unwrap());
        assert(idle.is_some() ==> end.unwrap() <= idle.unwrap());
        if let Some(next) = now.checked_add(elapsed) {
            now = next;
        }
    }
}

// Shutdown may race a stopped writer, cancellation, another close or a drop.
// Neither a new close nor a write error can replace an earlier decision.
enum Cut { Local, Peer, Protocol(ProtocolError), Output(Stop), Input(Outcome),
           DropReceiver, DropSender, Cancel, Service(bool) }
fn orders(mut cuts: Vec<(Instant,Cut)>, ka: KeepAlive, limit: Duration) {
    let mut s = Shutdown::new();
    let mut f = Frames::new(Role::Server);
    let mut peer = None;
    let mut close = None;
    let mut last = None;
    let mut ping = false;
    let ghost mut first = None;
    let ghost mut latched = None;
    let ghost mut reason = None;
    while cuts.len() > 0
        invariant s.wf(), f.wf() || (s.stop.is_some() && f.closing),
            close == first, f.closing == close.is_some(),
            s.failure.is_some() || s.peer_closed ==> f.closing,
            s.stop == reason, s.ending == latched,
        decreases cuts.len(),
    {
        let (now,cut) = cuts.pop().unwrap();
        if now.checked_add(limit).is_none() { return; }
        let ghost previous = s;
        let mut started = false;
        match cut {
            Cut::Local => { started = f.start(None,s.stop.is_some()); },
            Cut::Peer => if matches!(s.phase(),Phase::Open) {
                let (_,new) = f.apply(Event::Close(None),s.stop.is_some(),&mut s.peer_closed,&mut peer);
                started = new;
            },
            Cut::Protocol(e) => if matches!(s.phase(),Phase::Open) {
                started = f.reject(&mut s,e);
                assert(s.stage() == Phase::Failed(e));
            },
            Cut::DropSender | Cut::Cancel => (),
            Cut::DropReceiver => {
                s.halt(Stop::Ended);
                assert(s.stop.is_some());
                return;
            },
            Cut::Output(e) => { if s.halt(e) { f.discard_frames(); } },
            Cut::Input(o) => if matches!(s.phase(),Phase::Open) {
                if s.halt(Stop::Ended) { f.discard_frames(); }
                s.decide(o,Some(now),close);
            },
            Cut::Service(sent) => match s.phase() {
                Phase::Open => (),
                Phase::PeerClosed => {
                    let o = s.peer_result(sent);
                    if s.halt(Stop::Ended) { f.discard_frames(); }
                    s.decide(o,Some(now),close);
                },
                Phase::Failed(e) => {
                    if s.halt(Stop::Ended) { f.discard_frames(); }
                    s.decide(Outcome::Protocol(e),Some(now),close);
                },
                Phase::Ending(o, end) => { assert(end == s.end_deadline); s.finished(o); },
                Phase::Over(o) => assert(latched == Some(o)),
            },
        }
        if started {
            assert(first.is_none());
            arm(&mut close,limit,move || -> (t: Instant) ensures t == now { now });
            proof { first = Some((now+limit) as u128); }
        }
        if let Some(t) = close {
            let ghost was = last;
            let w = ka.plan(now,None,Some(close),&mut last,&mut ping);
            assert(w.wake == first && w.expired == (t <= now) && last == was);
        }
        assert(reason.is_some() ==> s.stop == reason);
        assert(latched.is_some() ==> s.ending == latched && s.end_deadline == previous.end_deadline);
        assert(previous.outcome.is_some() ==> s.outcome == previous.outcome);
        proof { reason = s.stop; latched = s.ending; }
    }
}

// Once buffered input is exhausted and the fixed close limit has passed,
// each serviced cut (including a final probe) strictly reduces this rank.
spec fn rank(s: Shutdown, probed: bool) -> nat {
    match s.stage() {
        Phase::Open => if probed { 3 } else { 4 },
        Phase::Failed(_) | Phase::PeerClosed => 2,
        Phase::Ending(_, _) => 1,
        Phase::Over(_) => 0,
    }
}
fn settle(s: &mut Shutdown, ka: KeepAlive, now: Instant, end: Instant, sent: bool)
    requires old(s).wf(), end <= now,
    ensures final(s).wf(), final(s).stop.is_some(), final(s).outcome.is_some(),
        old(s).ending.is_some() ==> final(s).outcome == old(s).ending,
        old(s).stage() == Phase::Open ==> final(s).outcome == Some(Outcome::CloseTimeout),
{
    let mut probed = false;
    let mut last = None;
    let mut ping = false;
    loop
        invariant s.wf(), end <= now,
            old(s).ending.is_some() ==> s.ending == old(s).ending,
            old(s).stage() == Phase::Open ==> s.stage() == Phase::Open || s.ending == Some(Outcome::CloseTimeout),
        decreases rank(*s,probed),
    {
        let result = match s.phase() {
            Phase::Open => {
                let w = ka.plan(now,None,Some(Some(end)),&mut last,&mut ping);
                if !exhausted(&mut probed,w.expired) {
                    // A read or expiry, not an invalidated snapshot.
                    probed = w.expired;
                    continue;
                }
                w.expiry
            },
            Phase::Failed(e) => Outcome::Protocol(e),
            Phase::PeerClosed => s.peer_result(sent),
            Phase::Ending(o, _) => { s.finished(o); continue; },
            Phase::Over(_) => return,
        };
        s.halt(Stop::Ended);
        s.decide(result,Some(now),Some(end));
    }
}
}
