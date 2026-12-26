// Admission credits are independent of physical worker slots. A stolen
// task must release its destination lease, even when its ticket id differs.
include!("worker_remote.rs");
include!("../proofs/support/latest_grant.rs");
include!("../../ritsu/src/runtime/lease_steps.rs");
macro_rules! lease_constants {
    ($load:ident,$claim:ident,$miss:ident,$release:ident) => {
        verus! {
            spec fn seat_claim()->Ordering {
                if cfg!(weak_lease_control) {Ordering::Relaxed} else {Ordering::$claim}
            }
            spec fn seat_release()->Ordering {Ordering::$release}
        }
    };
}
lease_orders!(lease_constants);
mod mask {
    include!("../proofs/box_queue.rs");
    verus! {
    pub closed spec fn pick(old:u8,index:u8,next:u8)->bool {
        0<old<128 && choose_slot(old)==(index,next)
    }
    pub proof fn deterministic(old:u8,x:u8,y:u8,a:u8,b:u8)
        requires pick(old,x,a),pick(old,y,b),
        ensures x==y,a==b,
    {}
    pub proof fn changed(old:u8,index:u8,next:u8)
        requires pick(old,index,next),
        ensures 0<old<128,index<7,next&(1u8<<index)==0,old==next|(1u8<<index),
    {selection(old);}
    pub fn claim(old:u8)->(out:Option<(u8,u8)>)
        ensures out.is_some()==(0<old<128),
            out.is_some() ==> pick(old,out.unwrap().0,out.unwrap().1),
    {reserve_mask(old)}
    pub fn bit(index:u8)->(out:u8)
        requires index<7,
        ensures out==1u8<<index,
    {released(index)}
    }
}

verus! {
spec fn clear_bit(id:u8)->spec_fn(u8)->bool {
    |mask:u8| mask&(1u8<<id)==0
}
spec fn available_bit(id:u8)->spec_fn(u8)->bool {
    |mask:u8| mask&(1u8<<id)!=0
}
spec fn acquired(c:Rmw<u8>,id:u8)->bool {
    c.order==seat_claim() && mask::pick(c.previous,id,c.next)
}
spec fn returned_bit(c:Rmw<u8>,id:u8)->bool {
    c.order==seat_release() && c.next==c.previous|(1u8<<id)
}

proof fn successful_claim(c:Rmw<u8>,id:u8)
    requires acquired(c,id),
    ensures id<7,removed(c,available_bit(id)),granted(c,clear_bit(id)),
{
    mask::changed(c.previous,id,c.next);
    let next=c.next;
    assert(((next|(1u8<<id))&(1u8<<id))!=0) by(bit_vector) requires id<7;
}

struct LeaseTrace {
    mask:Seq<Rmw<u8>>,
    index:u8,
    claim:int,
    release:int,
}
spec fn holds(a:LeaseTrace)->bool {
    let id=a.index;
    let q=a.mask;
    &&& chain(q,a.claim,a.release) && a.claim<a.release
    &&& acquired(q[a.claim],id) && returned_bit(q[a.release],id)
    // Only this non-cloneable lease can return the reserved bit.
    &&& forall|k:int| a.claim<k<a.release ==> !granted(#[trigger] q[k],available_bit(id))
}

proof fn reserved_until(a:LeaseTrace,k:int)
    requires holds(a),a.claim<k<=a.release,
    ensures clear_bit(a.index)(a.mask[k].previous),
    decreases k-a.claim,
{
    reveal(linked);
    let q=a.mask;
    let id=a.index;
    link(q[k-1],q[k]);
    if k-1==a.claim {successful_claim(q[a.claim],id);}
    else {
        reserved_until(a,k-1);
        assert(!granted(q[k-1],available_bit(id)));
    }
}

proof fn exact_return(a:LeaseTrace)
    requires holds(a),
    ensures a.index<7,granted(a.mask[a.release],available_bit(a.index)),
        source(a.mask,clear_bit(a.index),a.claim,a.release),
        forall|k:int| #[trigger] source(a.mask,clear_bit(a.index),k,a.release) ==> k==a.claim,
{
    let q=a.mask;
    let id=a.index;
    let i=a.claim;
    let j=a.release;
    successful_claim(q[i],id);
    reserved_until(a,j);
    let before=q[j].previous;
    assert(((before|(1u8<<id))&(1u8<<id))!=0) by(bit_vector) requires id<7;
    assert forall|k:int|i<k<j implies !granted(#[trigger] q[k],clear_bit(id)) by {
        reserved_until(a,k);
    }
    latest_grant(q,clear_bit(id),i,i,j);
}

proof fn lease_visible(q:Seq<Rmw<u8>>,i:int,k:int,clean:ThreadView)
    requires chain(q,i,k),i<k,q[i].order==seat_release(),q[k].order==seat_claim(),
        q[i].start.contains(clean),
    ensures q[k].end.contains(clean),
{
    if receives(q[k]) {
        visible(q,i,k);
        ThreadView::contains_trans(q[k].end,q[i].start,clean);
    }
}

proof fn sees_cleanup(a:LeaseTrace,k:int,clean:ThreadView)
    requires holds(a),chain(a.mask,a.claim,k),a.release<k,
        a.mask[a.release].start.contains(clean),acquired(a.mask[k],a.index),
        forall|h:int|a.release<h<k ==> !granted(#[trigger] a.mask[h],available_bit(a.index)),
    ensures a.mask[k].end.contains(clean),
        source(a.mask,available_bit(a.index),a.release,k),
{
    exact_return(a);
    let q=a.mask;
    let id=a.index;
    successful_claim(q[k],id);
    reveal(linked);
    latest_grant(q,available_bit(id),a.release,a.release,k);
    lease_visible(q,a.release,k,clean);
}
}

verus! {
fn lane_claim(old:u8,lane:usize,Ghost(a):Ghost<LeaseTrace>)->(position:usize)
    requires holds(a),old==a.mask[a.claim].previous,lane as int*7+a.index<=usize::MAX,
    ensures position==lane as int*7+a.index,
{
    proof {mask::changed(old,a.index,a.mask[a.claim].next);}
    let (index,next)=mask::claim(old).unwrap();
    proof {mask::deterministic(old,index,a.index,next,a.mask[a.claim].next);}
    routes::restore(lane,index)
}

fn lane_release(position:usize,old:u8,Ghost(a):Ghost<LeaseTrace>,Ghost(lane):Ghost<usize>)
        ->(out:(usize,u8))
    requires holds(a),position==lane as int*7+a.index,old==a.mask[a.release].previous,
    ensures out.0==lane,out.1==1u8<<a.index,old&out.1==0,
        old|out.1==a.mask[a.release].next,
{
    let (destination,index)=routes::locate(position);
    proof {
        exact_return(a);
        assert(index==a.index);
        reserved_until(a,a.release);
    }
    let bit=mask::bit(index);
    assert(old&bit==0);
    (destination,bit)
}
}
