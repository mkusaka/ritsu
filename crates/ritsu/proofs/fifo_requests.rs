#![feature(allocator_ext, proc_macro_hygiene)]
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
include!("fifo_history.rs");
include!("shared/fifo_loans.rs");
#[path = "../../ritsu-core-proto/proofs/support/requests.rs"]
mod payload;
use payload::{requests, Log};
use std::task::Waker;
use payload_transfer::TrySendError;

#[verus_spec(ensures final(log@).calls==old(log@).calls.push(w))]
fn request_one(w:Waker,log:Tracked<&mut Log>) {
    proof_with! { log }
    requests::call(w);
}

verus! {
// A failed try never enters the journal. For immediate admission the
// ordinary send cut must return any observer unchanged, without registering it.
fn try_offer<T,W>(c:&mut Channel<T,W>,v:T,unused:W,Ghost(f):Ghost<nat>)
    ->(out:(Result<(),TrySendError<T>>,Option<(u128,W)>,W))
    requires old(c).inv(),!old(c).log@.private.contains_key(f),assigned(old(c).log@.wl,f,None),
    ensures final(c).inv(),final(c).limit==old(c).limit,final(c).closed==old(c).closed,
        out.2==unused,final(c).writers@==old(c).writers@,final(c).wn==old(c).wn,
        final(c).wd@==old(c).wd@,final(c).rd@==old(c).rd@,
        final(c).log@.wl==old(c).log@.wl,final(c).log@.rl==old(c).log@.rl,
        final(c).log@.private==old(c).log@.private,
        out.0.is_ok()==(!old(c).closed && old(c).fifo@.len()+old(c).wd@.len()<old(c).limit),
        if out.0.is_ok() {
            final(c).fifo@==old(c).fifo@.push(v) && final(c).log@.accepted==old(c).log@.accepted.push(v)
            && final(c).fifo@.len()+final(c).wd@.len()<=old(c).limit
            && removal(old(c).readers@,final(c).readers@,out.1)
        } else {
            *final(c)==*old(c) && out.1.is_none() && out.0==Err::<(),_>(if old(c).closed {
                TrySendError::Closed(v)} else {TrySendError::Full(v)})
        },
{
    let free=reservation::unreserved(c.limit-c.fifo.len(),c.wd.len());
    let value=match payload_transfer::admit_input(c.closed,free,v) {
        Err(e)=>return (Err(e),None,unused),Ok(value)=>value,
    };
    assert(c.fifo@.len()+c.wd@.len()<c.limit);
    let mut offer=c.begin_offer(value,Ghost(f));
    let (result,returned,reader,_)=c.send_turn(&mut offer,unused,false,Ghost(f));
    assert(result.is_some() && result.unwrap().is_ok());
    (Ok(()),reader,returned.unwrap())
}

// Reach the one-free-slot counterexample from construction. The first
// overtaker commits, the second cannot, and the original offer survives.
fn one_slot() {
    let mut c=Channel::<u8,()>::empty(1);
    let a=try_offer(&mut c,1,(),Ghost(0nat));
    assert(a.0.is_ok());
    let mut s=c.begin_offer(2,Ghost(1nat));
    let b=c.send_turn(&mut s,(),true,Ghost(1nat));
    assert(b.0.is_none());
    let key=s.role.ticket.unwrap();
    let mut r=suspend::<_,false>(());
    let first=c.receive_turn(&mut r,(),Ghost(2nat));
    assert(first.0==Some(Some(1)) && first.2==Some((key,())));
    let pass=try_offer(&mut c,3,(),Ghost(3nat));
    assert(pass.0.is_ok());
    let lost=c.send_turn(&mut s,(),true,Ghost(1nat));
    assert(lost.0.is_none() && s.role.ticket==Some(key) && c.wd@.contains(key));
    let mut r=suspend::<_,false>(());
    let second=c.receive_turn(&mut r,(),Ghost(4nat));
    assert(second.0==Some(Some(3)) && second.2==Some((key,())));
    assert(c.fifo@.len()==0 && c.wd@.len()==1);
    assert(c.wd@ =~= Set::empty().insert(key));
    assert(rank::ahead(c.wd@,key) =~= Set::empty());
    let deny=try_offer(&mut c,4,(),Ghost(5nat));
    assert(deny.0==Err::<(),_>(TrySendError::Full(4)));
    assert(!c.closed && !c.writers@.contains_key(key));
    assert(c.ready(true,s.role.ticket));
    let win=c.send_turn(&mut s,(),true,Ghost(1nat));
    assert(win.0.is_some() && win.0.unwrap().is_ok());
    assert(c.wd@ =~= Set::empty());
    assert(c.log@.accepted==seq![1u8,3u8,2u8]);
}

// A forgotten offer is not the input of its replacement. Only the
// registration moves, and it refreshes even with the counter exhausted.
fn replace_writer<T,W>(c:&mut Channel<T,W>,value:T,wake:W,Ghost(f):Ghost<nat>,
    Tracked(a):Tracked<&mut GhostMapAuth<nat,T>>)
    ->(out:(Borrowed<T,true>,W))
    requires old(c).inv(),!old(c).writers@.is_empty(),!old(c).log@.private.contains_key(f),
        old(a)@==old(c).log@.private,
    ensures final(c).inv(),final(c).owns(f,out.0.pending),out.0.pending.payload==Some(value),
        out.0.live(final(a),final(c).log@.wl),out.0.loan@.key()==f,
        final(a).id()==old(a).id(),final(a)@==final(c).log@.private,
        final(c).wd@==old(c).wd@,final(c).wn==old(c).wn,final(c).fifo@==old(c).fifo@,
        final(c).log@.private==old(c).log@.private.insert(f,value),
        final(c).log@.accepted==old(c).log@.accepted,
        ({
            let id=out.0.pending.role.ticket.unwrap();
            &&& out.0.pending.role.ticket.is_some() && old(c).writers@.contains_key(id)
            &&& out.1==old(c).writers@[id] && final(c).writers@==old(c).writers@.insert(id,wake)
            &&& forall|k:u128| #[trigger] old(c).writers@.contains_key(k) ==> id<=k
        }),
{
    assert(assigned(c.log@.wl,f,None));
    let mut s=lend(c.begin_offer(value,Ghost(f)),Tracked(a),Ghost(f));
    reborrow(c,&mut s,Tracked(a));
    proof {s.loan.borrow().agree(a);}
    assert(c.owns(f,s.pending));
    let (result,retired,_,_)=c.send_turn(&mut s.pending,wake,true,Ghost(f));
    assert(result.is_none());
    (s,retired.unwrap())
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
