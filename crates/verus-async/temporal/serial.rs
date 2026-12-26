// File::serial has one permit. Two live cursor users are represented by
// the selected ticket and its waiting successor. The map is the actual
// waiter structure used by Acquire.
include!("../../ritsu/proofs/lease.rs");
verus! {
pub struct Cursor {
    queue:BTreeMap<u128,u8>,
    free:usize,
    next:u128,
    later:Option<()>,
    successor:Option<u128>,
}
impl Cursor {
    pub closed spec fn busy(&self)->bool {
        &&& btree_map_wf(&self.queue)
        &&& self.queue@.dom()==set![1u128]
        &&& self.later.is_some() && self.successor==Some(1u128)
        &&& self.next< u128::MAX
        &&& balanced(self.queue@,set![1u128],self.next,self.free,1,1)
    }
}
pub fn selected<P>(permit:P)->(out:(Cursor,P))
    ensures out.0.busy(),out.1==permit,
{
    let mut q=BTreeMap::<u128,u8>::new();
    let mut next=0u128;
    let mut free=1usize;
    let mut prior=None;
    let mut ticket=None;
    let mut successor=None;
    let mut source=Some(permit);
    let mut first=Some(());
    let mut later=Some(());
    let ghost empty=Set::<u128>::empty();
    assert(q@ =~= Map::<u128,u8>::empty());
    proof { initial(q@,1); }
    let (held,_)=acquire_lease(&mut q,&mut next,&mut prior,&mut free,8u8,
        &mut first,Ghost(empty),Ghost(0nat),1);
    assert(held.is_some() && free==0);
    let (blocked,_)=acquire_lease(&mut q,&mut next,&mut ticket,&mut free,0u8,
        &mut source,Ghost(empty),Ghost(1nat),1);
    assert(blocked.is_none() && ticket==Some(0u128));
    let ghost ahead=set![0u128];
    let (behind,_)=acquire_lease(&mut q,&mut next,&mut successor,&mut free,1u8,
        &mut later,Ghost(ahead),Ghost(1nat),1);
    assert(behind.is_none() && successor==Some(1u128));
    let ghost live=set![0u128,1u128];
    assert(q@.dom() =~= live);
    let ghost before=q@;
    assert(before.contains_key(0u128));
    let (_,wake)=release_lease(&mut q,&mut free,next,1,held.unwrap(),Ghost(live),Ghost(1nat));
    assert(wake.is_some());
    assert(forall|k:u128| #[trigger] before.contains_key(k) ==> wake.unwrap().0<=k);
    assert(wake.is_some() && wake.unwrap().0==0);
    assert(q@.dom() =~= set![1u128]);
    let (p,_)=acquire_lease(&mut q,&mut next,&mut ticket,&mut free,0u8,
        &mut source,Ghost(live),Ghost(0nat),1);
    assert(advance(live,Some(0u128),ticket) =~= set![1u128]);
    (Cursor{queue:q,free,next,later,successor},p.unwrap())
}

// The successor cannot enter until the first worker releases, even
// when the first observer has abandoned its result.
pub fn finish<P>(cursor:Cursor,permit:P)->(out:P)
    requires cursor.busy(),
    ensures out==permit,
{
    let Cursor{mut queue,mut free,mut next,later,successor}=cursor;
    let ghost live=set![1u128];
    let mut ticket=successor;
    let mut source=later;
    let (blocked,_)=acquire_lease(&mut queue,&mut next,&mut ticket,&mut free,2u8,
        &mut source,Ghost(live),Ghost(1nat),1);
    assert(blocked.is_none());
    assert(advance(live,Some(1u128),ticket) =~= live);
    let (retired,wake)=release_lease(&mut queue,&mut free,next,1,permit,Ghost(live),Ghost(1nat));
    assert(wake.is_some() && wake.unwrap().0==1);
    let (second,_)=acquire_lease(&mut queue,&mut next,&mut ticket,&mut free,3u8,
        &mut source,Ghost(live),Ghost(0nat),1);
    assert(second.is_some());
    assert(advance(live,Some(1u128),ticket) =~= Set::<u128>::empty());
    let _=release_lease(&mut queue,&mut free,next,1,second.unwrap(),Ghost(Set::empty()),Ghost(1nat));
    assert(free==1 && queue@.is_empty());
    retired
}
}

verus! {
// An unobserved grant still needs one repoll. Pending keys have one
// additional step per predecessor, including their own selection.
pub open spec fn rank(keys:Set<u128>,id:u128,capacity:nat)->nat {
    capacity+3+if keys.contains(id){keys.filter(|k:u128|k<id).len()+1}else{0nat}
}

proof fn released<W>(q:Map<u128,W>,after:Map<u128,W>,free:usize,available:usize,
    out:Option<(u128,W)>,id:u128,cap:nat)
    requires given(q,free,after,available,out,false),
    ensures super::cursor_step()(rank(q.dom(),id,cap),rank(after.dom(),id,cap)),
        q.contains_key(id) ==> super::service()(rank(q.dom(),id,cap),rank(after.dom(),id,cap)),
{
    if let Some((k,w))=out {
        let ahead=q.dom().filter(|j:u128|j<id);
        assert(after.dom().filter(|j:u128|j<id) =~= ahead.remove(k));
        if k==id {assert(ahead =~= Set::<u128>::empty());}
        if q.contains_key(id) && k!=id { assert(k<id && ahead.contains(k)); }
    }
}

fn pass<W,P>(q:&mut BTreeMap<u128,W>,free:&mut usize,next:u128,permit:P,
    Ghost(live):Ghost<Set<u128>>,id:u128,Ghost(cap):Ghost<nat>)->(out:(P,Option<(u128,W)>))
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),1,1),old(q)@.contains_key(id),
    ensures super::service()(rank(old(q)@.dom(),id,cap),rank(final(q)@.dom(),id,cap)),
        out.0==permit,balanced(final(q)@,live,next,*final(free),0,1),
{
    let out=release_lease(q,free,next,1,permit,Ghost(live),Ghost(1nat));
    proof {released(old(q)@,q@,*old(free),*free,out.1,id,cap);}
    out
}

fn repoll_cursor<W,P>(q:&mut BTreeMap<u128,W>,free:&mut usize,next:&mut u128,ticket:&mut Option<u128>,
    source:&mut Option<P>,wake:W,Ghost(live):Ghost<Set<u128>>,id:u128,Ghost(cap):Ghost<nat>)
    ->(out:(Option<P>,Option<W>))
    requires btree_map_wf(old(q)),balanced(old(q)@,live,*old(next),*old(free),0,1),
        *old(next)<u128::MAX,*old(ticket)==Some(id),live.contains(id),old(source).is_some(),
    ensures out.0.is_some() ==> super::service()(rank(old(q)@.dom(),id,cap),cap+2)
            && out.0==*old(source) && final(source).is_none(),
        out.0.is_none() ==> rank(old(q)@.dom(),id,cap)==rank(final(q)@.dom(),id,cap)
            && *final(source)==*old(source),
{
    acquire_lease(q,next,ticket,free,wake,source,Ghost(live),Ghost(0nat),1)
}
}

verus! {
// A peer withdrawal removes a predecessor, stutters behind the target
// or forwards a previously selected credit. None can increase the rank.
fn cancel_peer<W>(q:&mut BTreeMap<u128,W>,free:&mut usize,next:u128,ticket:&mut Option<u128>,
    Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,id:u128,Ghost(cap):Ghost<nat>)
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,1),
        old(ticket).is_some(),live.contains(old(ticket).unwrap()),live.contains(id),
        old(ticket).unwrap()!=id,
    ensures super::cursor_step()(rank(old(q)@.dom(),id,cap),rank(final(q)@.dom(),id,cap)),
        old(q)@.contains_key(id) && !old(q)@.contains_key(old(ticket).unwrap()) ==>
            super::service()(rank(old(q)@.dom(),id,cap),rank(final(q)@.dom(),id,cap)),
{
    let key=ticket.unwrap();
    let (removed,wake)=drop_credit(q,ticket,free,next,1,Ghost(live),Ghost(held));
    proof {
        if removed.is_some() {
            let ahead=old(q)@.dom().filter(|k:u128|k<id);
            assert(q@.dom().filter(|k:u128|k<id) =~= ahead.remove(key));
        } else {
            released(old(q)@,q@,*old(free),*free,wake,id,cap);
        }
    }
}
}
