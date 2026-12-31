// Included by token.rs. Project one allocation. The payload, output and
// observer types are immaterial; the allocation and its PCell are not.
use task_state::{Phase, Right, Task, Retired};
use closing::{Roll, Kind, Toll};
use vstd::multiset::Multiset;

verus! {
broadcast use vstd::multiset::group_multiset_axioms;

type Member<'a> = &'a Task<(),(),()>;
struct Ticket<'a> {
    task: Member<'a>,
    slot: u32,
    right: Tracked<Right<(),()>>,
}
impl<'a> Ticket<'a> {
    spec fn owns(&self, p:Phase) -> bool {
        self.task.wf() && self.right@.wf(self.task.k(),p)
    }
}

// The slot is in the admission roll, never the thief's roll. A rejection
// returns the right to the submitting thread for destruction, not to a queue.
fn admit<'a>(r:&mut Roll<Member<'a>>, task:Member<'a>, right:Tracked<Right<(),()>>, kind:Kind)
    -> (out:Result<Ticket<'a>,Tracked<Right<(),()>>>)
    requires task.wf(), right@.wf(task.k(),Phase::Queued), old(r).valid(),
        old(r).size() < u32::MAX, old(r).live.capacity_left(),
    ensures final(r).valid(), out.is_err() == (old(r).ending || old(r).refusing && kind == Kind::Task),
        match out {
            Ok(t) => t.owns(Phase::Queued) && t.task == task && final(r).live.at(t.slot) == Some(task)
                && final(r).size() == old(r).size()+1,
            Err(back) => back == right && *final(r) == *old(r),
        },
{
    match r.admit(task,kind) {
        Ok(slot) => Ok(Ticket { task, slot, right }),
        Err(_) => Err(right),
    }
}

// Only the Idle RMW creates a publisher. The other live cases set QUEUED
// on the existing holder (including a poll); DONE never grants a right.
fn issue<'a>(task:Member<'a>, slot:u32, abort:bool) -> (out:(Option<Ticket<'a>>,Ghost<Phase>))
    requires task.wf(),
    ensures out.0.is_some() == (out.1@ is Idle),
        out.0 is Some ==> out.0->0.owns(Phase::Queued) && out.0->0.task == task && out.0->0.slot == slot,
{
    let (send,Tracked(mut right),before) = task.wake(abort);
    if send {
        let tracked r = right.tracked_take();
        (Some(Ticket { task, slot, right:Tracked(r) }),before)
    } else { (None,before) }
}

// A give at the queue-lock cut during a sleep window. The frame includes
// all other queues, transfer batches, local pins and hands. The Queued
// credit protects the sleeper, not the right: a thief can pop before tell.
fn deposit<'a>(q:&mut Queue<Ticket<'a>,()>, w:usize, t:Ticket<'a>, pinned:bool,
    f:&mut Flight, Ghost(frame):Ghost<Multiset<Ticket<'a>>>) -> (back:Option<Ticket<'a>>)
    requires w < 64, old(f).valid(w), t.owns(Phase::Queued),
        old(q).bag().add(frame).count(t) == 0,
    ensures final(f).valid(w), final(f).waiting == old(f).waiting,
        back.is_some() == old(q).closed, back is Some ==> back == Some(t) && *final(f) == *old(f),
        final(q).bag().add(frame).add(queue::one(back)).count(t) == 1,
        back is None ==> final(f).issued@ == old(f).issued@ + 1
            && final(f).hands@.len() == old(f).hands@.len()+1 && final(f).hands@.last().target() == w,
{
    match q.give(w,t,pinned) {
        Err(x) => Some(x),
        Ok(mark) => {
            f.hands.push(mark.after_unlock(()));
            f.issued = Ghost(f.issued@+1);
            assert forall|i:int| 0 <= i < f.hands@.len() implies #[trigger] f.hands@[i].target() == w by {
                if i < old(f).hands@.len() { assert(old(f).hands@[i].target() == w); }
            }
            assert(q.bag().count(t) == old(q).bag().count(t)+1);
            None
        },
    }
}

// At an arbitrary publication cut the item is either still in hand or
// uniquely stored. Even if the tell races park, a waiting owner has a
// concrete credit, call or endpoint until take. `advance` preserves this
// disjunction across other publications and dispatch steps.
fn publish_right<'a>(q:&mut Queue<Ticket<'a>,()>, w:usize, t:Ticket<'a>, pinned:bool,
    f:&mut Flight, Ghost(frame):Ghost<Multiset<Ticket<'a>>>) -> (back:Option<Ticket<'a>>)
    requires w < 64, old(f).valid(w), t.owns(Phase::Queued),
        old(q).bag().add(frame).count(t) == 0,
    ensures final(f).valid(w), final(f).waiting == old(f).waiting,
        back.is_some() == old(q).closed, back is Some ==> back == Some(t),
        final(q).bag().add(frame).add(queue::one(back)).count(t) == 1,
        back is None && final(f).waiting ==> final(f).hands@.len() > 0 || final(f).call is Some
            || final(f).ring is Some || (final(f).endpoint is Some && final(f).endpoint->0.worker == w
                && final(f).endpoint->0.in_queue == final(f).destination),
{
    let back = deposit(q,w,t,pinned,f,Ghost(frame));
    if back.is_none() {
        let ghost n = f.issued@;
        let ghost left = f.hands@.len();
        let ghost called = f.call is Some;
        let ghost pending = f.word.value == 2;
        let mark = f.hands.pop().unwrap();
        if let Ok(call) = settle(&mut f.bits,mark,w,Ghost(n),Ghost(left),Ghost(called),Ghost(pending)) {
            f.call = Some(call);
        }
        assert(f.valid(w));
        proof {
            if f.waiting {
                sleeping_after_push(f.bits,w,n,f.hands@.len(),f.call is Some,pending,f.word.value,f.requested());
            }
        }
    }
    back
}

// No assumption that the next candidate is ours. Retiring and polling
// compete for the very same ticket. None at retirement need not mean done.
fn receive<'a>(q:&mut Queue<Ticket<'a>,()>, local:Option<Ticket<'a>>, live:usize, ending:bool,
    Ghost(frame):Ghost<Multiset<Ticket<'a>>>, Ghost(t):Ghost<Ticket<'a>>)
    -> (out:(Option<Ticket<'a>>,bool))
    requires !old(q).closed, !ending ==> local is None, t.owns(Phase::Queued),
        old(q).bag().add(frame).add(queue::one(local)).count(t) == 1,
    ensures final(q).bag().add(frame).add(queue::one(out.0)).count(t) == 1,
        out.0 == Some(t) ==> final(q).bag().add(frame).count(t) == 0 && out.0->0.owns(Phase::Queued),
        final(q).closed == out.1,
        out.1 == (ending && local is None && old(q).size() == 0 && live == 0),
        out.1 ==> out.0 is None && frame.count(t) == 1,
{
    let out = if ending { q.retire_one(local,live) } else { (q.pop(),false) };
    assert(q.bag().add(queue::one(out.0)).count(t) == old(q).bag().add(queue::one(local)).count(t));
    if out.1 {
        proof {
            assert(old(q).free() =~= Seq::empty());
            assert(old(q).fixed() =~= Seq::empty());
            Seq::<Ticket>::empty().to_multiset_ensures();
            assert(old(q).bag().count(t) == 0);
        }
    }
    out
}

// Run and Runnable::drop both cross Begin. A cancellation turn cannot
// return Pending. Otherwise pause returns the very same stage or gives it
// to Idle (task_state proves the latter implies no intervening wake).
struct Receipt<'a> { task:Member<'a>, slot:u32, retired:Tracked<Retired<(),()>> }
fn turn<'a>(mut t:Ticket<'a>, dropping:bool, pending:bool)
    -> (out:(Option<Ticket<'a>>,Option<Receipt<'a>>,bool))
    requires t.owns(Phase::Queued),
    ensures out.0 is Some ==> out.0->0.owns(Phase::Queued) && out.0->0.task == t.task && out.0->0.slot == t.slot,
        out.1 is Some ==> out.1->0.retired@.wf(t.task.k()) && out.1->0.task == t.task
            && out.1->0.slot == t.slot && out.0 is None,
        dropping ==> !out.2, out.1.is_some() == (!out.2 || !pending),
{
    let word = t.task.begin(Tracked(t.right.borrow_mut()));
    let poll = !dropping && !task_state::state::must_cancel(word);
    if poll && pending {
        let (again,Tracked(mut kept)) = t.task.pause(t.right);
        let next = if again {
            let tracked right = kept.tracked_take();
            Some(Ticket { task:t.task, slot:t.slot, right:Tracked(right) })
        } else { None };
        assert(next.is_some() == again);
        (next,None,true)
    } else {
        let retired = t.task.destroy((),t.right);
        (None,Some(Receipt { task:t.task, slot:t.slot, retired }),poll)
    }
}

// F2 can be delayed. Its authority is destruction, not a dequeue, abort,
// stop bit or worker exit. The roll read and the removal are under its lock.
fn unlist<'a>(r:&mut Roll<Member<'a>>, receipt:Receipt<'a>) -> (toll:Toll)
    requires old(r).valid(), old(r).live.at(receipt.slot) == Some(receipt.task),
        receipt.task.wf(), receipt.retired@.wf(receipt.task.k()),
    ensures final(r).valid(), final(r).live.at(receipt.slot).is_none(),
        final(r).size()+1 == old(r).size(), toll.0 == final(r).complete(),
        forall|i:u32| i != receipt.slot ==> final(r).live.at(i) == old(r).live.at(i),
{
    let (member,toll) = r.leave(receipt.slot);
    assert(member == Some(receipt.task));
    receipt.task.publish(receipt.retired);
    toll
}

// After end no slot can be refilled. A still-live target behind the
// cursor is in this portion or strictly beyond the new cursor. A deletion
// in between calls requires its own retirement receipt.
fn sweep<'a>(r:&Roll<Member<'a>>, last:Option<u32>, most:usize, slot:u32)
    -> (out:Vec<(u32,Member<'a>)>)
    requires r.valid(), r.ending, most > 0, r.live.at(slot).is_some(),
        last is Some ==> last->0 < slot,
    ensures out@.contains((slot,r.live.at(slot)->0)) || (out@.len() == most && out@.last().0 < slot
        && (last is None || last->0 < out@.last().0)),
{
    proof { if slot >= r.live.size() { r.live.outside(slot); } }
    r.scan(last,most,|v:&Member<'a>| -> (copy:Member<'a>) ensures copy == *v { *v })
}

// One owner per worker. When is_last holds there is no other owner left
// to enter during the unlocked callback. The record follows its return.
fn exit(exited:&mut Vec<usize>, workers:usize, me:usize, close:impl FnOnce()) -> (last:bool)
    requires old(exited)@.no_duplicates(), old(exited)@.len() < workers,
        !old(exited)@.contains(me), close.requires(()),
    ensures final(exited)@ == old(exited)@.push(me), final(exited)@.no_duplicates(),
        last == (final(exited)@.len() == workers), last ==> close.ensures((),()),
{
    let last = closing::is_last(exited,workers);
    if last { close(); }
    exited.push(me);
    last
}

// In particular a foreign hand cannot disappear merely by all workers
// leaving. E4 reads one refusing roll at a time, not a global snapshot.
fn outstanding<'a,D:closing::Rolls>(r:&Roll<Member<'a>>, rolls:&D, home:usize, t:&Ticket<'a>)
    -> (out:Result<(),usize>)
    requires r.valid(), r.refusing, r.live.at(t.slot) == Some(t.task),
        home < rolls.sizes()@.len(), rolls.sizes()@[home as int] == r.size(),
    ensures out is Err && out->Err_0 > 0,
{
    proof { r.listed(t.slot); }
    closing::account(rolls,&[])
}
}
