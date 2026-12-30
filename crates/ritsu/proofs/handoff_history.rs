include!("mutex.rs");

verus! {
// A reservation may still be collected or returned after its observer
// has been detached. Keep the ticket and observer at that cut forever.
spec fn ordered<W>(q:Map<u128,W>,next:u128,h:Seq<(u128,W)>)->bool {
    &&& forall|i:int| 0<=i<h.len() ==> h[i].0<next
    &&& forall|i:int,j:int| 0<=i<j<h.len() ==> h[i].0<h[j].0
    &&& forall|i:int,k:u128| 0<=i<h.len() && #[trigger] q.contains_key(k) ==> #[trigger] h[i].0<k
}
spec fn accounted<W>(q:Map<u128,W>,live:Set<u128>,h:Seq<(u128,W)>)->bool {
    forall|k:u128| #[trigger] live.contains(k) && !q.contains_key(k) ==> h.len()>0 && h.last().0==k
}
spec fn record<W>(h:Seq<(u128,W)>,w:Option<(u128,W)>)->Seq<(u128,W)> {
    match w {Some(p)=>h.push(p),None=>h}
}
proof fn extend_history<W>(q:Map<u128,W>,after:Map<u128,W>,next:u128,h:Seq<(u128,W)>,w:Option<(u128,W)>)
    requires ordered(q,next,h),fresh(q,next),selected(q,after,w),
    ensures ordered(after,next,record(h,w)),accounted(after,q.dom(),record(h,w)),
{
    if let Some(p)=w {
        assert(q.contains_key(p.0));
        assert forall|i:int,k:u128| 0<=i<h.push(p).len() && #[trigger] after.contains_key(k)
            implies #[trigger] h.push(p)[i].0<k by {
            assert(q.contains_key(k) && p.0<k);
            if i<h.len() {assert(h[i].0<k);}
        }
        assert forall|i:int,j:int| 0<=i<j<h.push(p).len() implies h.push(p)[i].0<h.push(p)[j].0 by {
            if j==h.len() {assert(h[i].0<p.0);}
        }
    }
}
proof fn start_history<W>()
    ensures ordered(Map::<u128,W>::empty(),0,Seq::empty()),
        accounted(Map::<u128,W>::empty(),Set::empty(),Seq::empty()),
        valid(Map::<u128,W>::empty(),Set::empty(),0,true,false),
{ initial(Map::<u128,W>::empty()); }

fn arrive_or_collect<T,W>(slot:&mut Option<T>,reserved:&mut bool,q:&mut BTreeMap<u128,W>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,Ghost(live):Ghost<Set<u128>>,Ghost(h):Ghost<Seq<(u128,W)>>)
    ->(out:(Option<T>,Option<W>))
    requires btree_map_wf(old(q)),valid(old(q)@,live,*old(next),old(slot).is_some(),*old(reserved)),
        accounted(old(q)@,live,h),ordered(old(q)@,*old(next),h),*old(next)<u128::MAX || old(ticket).is_some() || (old(slot).is_some() && !*old(reserved)),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),ordered(final(q)@,*final(next),h),
        accounted(final(q)@,rights(live,*old(ticket),*final(ticket)),h),
        valid(final(q)@,rights(live,*old(ticket),*final(ticket)),*final(next),final(slot).is_some(),*final(reserved)),
        out.0.is_some()==final(ticket).is_none(),out.0.is_some() ==> at_front(live,*old(ticket)),
        final(ticket).is_some() ==> final(q)@.contains_pair(final(ticket).unwrap(),wake),
{
    observe(slot,reserved,q,next,ticket,wake,Ghost(live))
}
fn relinquish<W>(q:&mut BTreeMap<u128,W>,reserved:&mut bool,ticket:&mut Option<u128>,
    stored:bool,next:u128,Ghost(live):Ghost<Set<u128>>,Ghost(h):Ghost<Seq<(u128,W)>>)
    ->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),valid(old(q)@,live,next,stored,*old(reserved)),ordered(old(q)@,next,h),
        accounted(old(q)@,live,h),old(ticket).is_some(),live.contains(old(ticket).unwrap()),
    ensures btree_map_wf(final(q)),final(ticket).is_none(),ordered(final(q)@,next,record(h,out.1)),
        valid(final(q)@,live.remove(old(ticket).unwrap()),next,stored,*final(reserved)),
        accounted(final(q)@,live.remove(old(ticket).unwrap()),record(h,out.1)),
        if old(q)@.contains_key(old(ticket).unwrap()) {out.1.is_none() && out.0==Some(old(q)@[old(ticket).unwrap()])}
        else {out.0.is_none() && selected(old(q)@,final(q)@,out.1)},
{
    let out=drop_future(q,reserved,ticket,stored,next,Ghost(live));
    proof {
        if out.0.is_none() {
            selected_owner(old(q)@,live,next,stored,*old(reserved),old(ticket).unwrap());
            assert(fresh(old(q)@,next));
            extend_history(old(q)@,q@,next,h,out.1);
        }
    }
    out
}
fn unlock_history<T,W>(slot:&mut Option<T>,guard:&mut Option<T>,q:&mut BTreeMap<u128,W>,
    reserved:&mut bool,next:u128,Ghost(live):Ghost<Set<u128>>,Ghost(h):Ghost<Seq<(u128,W)>>)
    ->(out:Option<(u128,W)>)
    requires old(guard).is_some(),old(slot).is_none(),btree_map_wf(old(q)),
        valid(old(q)@,live,next,false,*old(reserved)),ordered(old(q)@,next,h),
    ensures btree_map_wf(final(q)),valid(final(q)@,live,next,true,*final(reserved)),
        accounted(final(q)@,live,record(h,out)),
        ordered(final(q)@,next,record(h,out)),selected(old(q)@,final(q)@,out),
        *final(slot)==*old(guard),final(guard).is_none(),
{
    let out=return_owned_guard(slot,guard,q,reserved,next,Ghost(live));
    assert(fresh(old(q)@,next));
    proof {extend_history(old(q)@,q@,next,h,out);}
    out
}
}
