// Keep the old permission alive across installation of its successor.
// A delayed withdrawal from the old worker must not publish a second
// ticket or reclaim the new allocation at the same physical seat.
include!("worker_disposal.rs");

verus! {
fn replace_stolen<F,G,H,T>(future:F,next:G,src:&LaneReceipt,dst:&LaneReceipt,handle:H,value:Option<T>,
        parent:Option<usize>,free:&mut Vec<usize>,live:&mut usize,count:&mut usize,capacity:usize,
        current:u64,put:Result<u64,u64>,head:u64,take:Result<u64,u64>,previous:u8,
        prior:u8,new:u8,w:u64,cas:Result<u64,u64>,upgrade:bool,worker_first:bool,copies:usize,
        Ghost(set):Ghost<Set<usize>>,Ghost(r):Ghost<Round>,Ghost(a):Ghost<Admission>,
        Ghost(stage):Ghost<Stage>,Ghost(x):Ghost<Theft>,Ghost(t):Ghost<Tail>,Ghost(c):Ghost<Rmw<u64>>)
        ->(out:(Ghost<counter::Disposal<F>>,Payload<G>,counter::Registry<G>,H,Option<T>,Option<usize>,bool))
    requires copies<usize::MAX,crossing(x,a,r),staged(stage,x),src.worker!=dst.worker,
        vstd::layout::size_of::<Option<F>>()>0,vstd::layout::size_of::<Option<G>>()>0,
        matches_lane(*src,x.origin),matches_lane(*dst,a.trace),
        admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
        reopens(r,t,c),prior==t.g[t.last].previous,new==t.new_gate.previous,
        w==c.previous,cas==Ok(w),
    ensures out.0@.closed(),out.6 ==> upgrade,
        out.1.live(),out.1.perm@.value()==Some(next),out.2.valid(out.1),
        out.0@.address.addr()!=out.1.body.addr(),
        out.3==handle,out.4==value,out.5==parent,
        final(free)@==old(free)@.drop_last(),*final(live)==*old(live)+1,*final(count)==*old(count)+1,
        roster(set.insert(old(free)@.last()),r.shard,capacity,final(free)@),
        between(r.retired,initial(r.retired.generation+1),Event::Reuse),
        rows(c.next)==rows(r.f.q[r.last].next).push(r.byte),rows(c.next).no_duplicates(),
        c.end.contains(r.finish.end),t.g[t.last].end.contains(r.finish.start),
        source(x.ready,ticket(x.origin.index),x.put,x.steal),
        x.origin.mask[x.reuse].end.contains(x.empty.end),a.trace.mask[a.next].end.contains(a.cleaned),
{
    let (cell,Tracked(mut token))=PCell::new(None::<Cargo<Payload<F>>>);
    let lease=Payload::new(future);
    let ghost initial=lease;
    let registry=counter::bind(&lease,true);
    let (mut empty,owner,run,seen,rejected,wake,removed,due,_,_)=payload_round(
        &cell,Tracked(&mut token),src,dst,lease,handle,value,parent,false,true,true,true,
        free,live,count,capacity,current,put,head,take,previous,Ghost(set),Ghost(r),Ghost(a),
        Ghost(stage),Ghost(x));
    assert(run && seen.is_none() && wake.is_none());
    let slot=cell.into_inner(Tracked(token));
    assert(slot.is_none());
    let (id,_,byte)=reserve_slot(free,live,count,capacity,Ghost(set),Ghost(r.shard)).unwrap();
    assert(id==old(free)@.last() && due==Some(byte));
    let replacement=Payload::new(next);
    let registration=counter::bind(&replacement,true);
    proof {
        empty.perm.borrow_mut().is_distinct(replacement.perm.borrow());
        assert(empty.body.addr()!=replacement.body.addr());
        counter::same_storage(registry,initial,empty);
    }
    let (late,sent)=post_again(prior,new,w,cas,current,due,Ghost(r),Ghost(t),Ghost(c));
    assert(late.is_none() && sent.is_ok());
    let (won,disposed)=counter::observer_lifetime(registry,empty,upgrade,worker_first,copies);
    (disposed,replacement,registration,owner,rejected,removed,won)
}
}
