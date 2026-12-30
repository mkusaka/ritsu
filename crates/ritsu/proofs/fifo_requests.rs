#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
include!("fifo_history.rs");
#[path = "../../ritsu-core-proto/proofs/support/requests.rs"]
mod payload;
use payload::{requests, Log};
use std::task::Waker;
#[path = "../src/channel/fair/reservation.rs"]
mod reservation;
use payload_transfer::TrySendError;

#[verus_spec(ensures final(log@).calls==old(log@).calls.push(w))]
fn request_one(w:Waker,log:Tracked<&mut Log>) {
    proof_with! { log }
    requests::call(w);
}

verus! {
// A failed try never enters the journal. For immediate admission the
// ordinary send cut must return any observer unchanged, without registering it.
fn try_offer<T,W>(c:&mut Channel<T,W>,v:T,reserved:usize,unused:W,Ghost(f):Ghost<nat>)
    ->(out:(Result<(),TrySendError<T>>,Option<(u128,W)>,W))
    requires old(c).inv(),!old(c).log@.private.contains_key(f),assigned(old(c).log@.wl,f,None),
    ensures final(c).inv(),final(c).limit==old(c).limit,final(c).closed==old(c).closed,
        out.2==unused,final(c).writers@==old(c).writers@,
        out.0.is_ok()==(!old(c).closed && old(c).fifo@.len()+reserved<old(c).limit),
        if out.0.is_ok() {
            final(c).fifo@==old(c).fifo@.push(v) && final(c).log@.accepted==old(c).log@.accepted.push(v)
            && final(c).fifo@.len()+reserved<=old(c).limit
            && removal(old(c).readers@,final(c).readers@,out.1)
        } else {
            *final(c)==*old(c) && out.1.is_none() && out.0==Err::<(),_>(if old(c).closed {
                TrySendError::Closed(v)} else {TrySendError::Full(v)})
        },
{
    let free=reservation::unreserved(c.limit-c.fifo.len(),reserved);
    let value=match payload_transfer::admit_input(c.closed,free,v) {
        Err(e)=>return (Err(e),None,unused),Ok(value)=>value,
    };
    let mut offer=c.begin_offer(value,Ghost(f));
    let (result,returned,reader,_)=c.send_turn(&mut offer,unused,false,Ghost(f));
    assert(result.is_some() && result.unwrap().is_ok());
    (Ok(()),reader,returned.unwrap())
}

// Positions, not distinct Wakers: two tickets can name the same task.
spec fn requested(q:Map<u128,Waker>, left:Map<u128,Waker>, keys:Seq<u128>,
    start:Seq<Waker>, calls:Seq<Waker>)->bool {
    &&& keys.to_set()==q.dom().difference(left.dom())
    &&& calls.len()==start.len()+keys.len()
    &&& calls.take(start.len() as int)==start
    &&& forall|i:int| 0<=i<keys.len() ==> q.contains_key(#[trigger] keys[i]) && calls[start.len()+i]==q[keys[i]]
    &&& forall|i:int,j:int| 0<=i<j<keys.len() ==> keys[i]<keys[j]
    &&& forall|i:int,k:u128| 0<=i<keys.len() && #[trigger] left.contains_key(k) ==> #[trigger] keys[i]<k
}

// Project into_values by minimum removal. As in semaphore_history, dispatch
// checks the callback payload, not the surrounding unwind adapter.
fn notify_map(initial:BTreeMap<u128,Waker>,Tracked(log):Tracked<&mut Log>)->(out:Ghost<Seq<u128>>)
    requires btree_map_wf(&initial),
    ensures requested(initial@,Map::empty(),out@,old(log).calls,final(log).calls),
{
    let ghost start=log.calls;
    let ghost mut keys=Seq::empty();
    let mut q=initial;
    assert(keys.to_set() =~= initial@.dom().difference(q@.dom()));
    assert(start.take(start.len() as int) =~= start);
    loop
        invariant btree_map_wf(&q),start==old(log).calls,
            forall|k:u128| #[trigger] q@.contains_key(k) ==> initial@.contains_key(k) && initial@[k]==q@[k],
            requested(initial@,q@,keys,start,log.calls),
        decreases q@.dom().len(),
    {
        let ghost before=q@;
        let Some((id,w))=extract(&mut q) else {
            assert(before =~= Map::empty());
            return Ghost(keys);
        };
        let ghost prior=log.calls;
        request_one(w,Tracked(log));
        proof {
            assert(q@.dom() =~= before.dom().remove(id));
            assert(before[id]==w);
            keys.lemma_push_to_set_commute(id);
            assert(keys.push(id).to_set() =~= initial@.dom().difference(q@.dom()));
            assert(log.calls.take(start.len() as int) =~= prior.take(start.len() as int));
            assert(before.contains_key(id));
            assert(initial@[id]==w);
            assert forall|i:int,k:u128| 0<=i<keys.push(id).len() && #[trigger] q@.contains_key(k)
                implies #[trigger] keys.push(id)[i]<k by {
                assert(before.contains_key(k) && id<k);
                if i<keys.len() {assert(keys[i]<k);}
            }
            keys=keys.push(id);
        }
    }
}

fn close_requests<T>(c:&mut Channel<T,Waker>,discard:bool,Tracked(log):Tracked<&mut Log>)
    ->(out:(Option<VecDeque<T>>,Ghost<(Seq<u128>,Seq<u128>,Seq<Waker>)>))
    requires old(c).inv(),
    ensures final(c).inv(),final(c).closed,final(c).limit==old(c).limit,
        !discard ==> final(c).fifo@==old(c).fifo@ && out.0.is_none(),
        discard ==> final(c).fifo@.len()==0 && out.0.unwrap()@==old(c).fifo@ && out.0.is_some(),
        requested(old(c).readers@,Map::empty(),out.1@.0,old(log).calls,out.1@.2),
        requested(old(c).writers@,Map::empty(),out.1@.1,out.1@.2,final(log).calls),
{
    let (batch,values)=c.seal_turn(discard);
    if let Some((r,w))=batch {
        assert(r@==old(c).readers@ && w@==old(c).writers@);
        let a=notify_map(r,Tracked(log));
        let ghost mid=log.calls;
        let b=notify_map(w,Tracked(log));
        assert(requested(r@,Map::empty(),a@,old(log).calls,mid));
        (values,Ghost((a@,b@,mid)))
    } else {
        assert(old(c).readers@ =~= Map::empty());
        assert(old(c).writers@ =~= Map::empty());
        assert(log.calls.take(log.calls.len() as int) =~= log.calls);
        assert(Seq::<u128>::empty().to_set() =~= Set::empty());
        assert(Map::<u128,Waker>::empty().dom().difference(Map::<u128,Waker>::empty().dom()) =~= Set::empty());
        assert(requested(Map::empty(),Map::empty(),Seq::empty(),log.calls,log.calls));
        (values,Ghost((Seq::empty(),Seq::empty(),log.calls)))
    }
}
}
