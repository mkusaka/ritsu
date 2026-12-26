// The gated worker takes the two inbox locks in index order. The
// selected entry goes directly to polling, never through a second queue.
mod credit {
include!("returns.rs");
verus! {
pub(super) fn reconcile(dst:&mut usize,pending:usize)
    requires pending<=*old(dst),
    ensures *final(dst)+pending==*old(dst),
{
    apply_returns(dst,pending);
}
pub(super) fn move_live(src:&mut usize,dst:&mut usize)
    requires *old(src)>0,*old(dst)<usize::MAX,
    ensures *final(src)+1==*old(src),*final(dst)==*old(dst)+1,
{
    transfer_live(src,dst);
}
}
}
include!("../../verus-memory/proofs/admission_progress.rs");

verus! {
struct Job<T> {
    payload:T,
    owner:usize,
}
fn steal_ready<T>(q:&mut AdmissionDeque<Job<T>>,movable:&mut usize,
    src:&mut usize,dst:&mut usize,capacity:usize,src_returns:usize,dst_returns:usize,
    victim:usize,thief:usize,Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,
    Ghost(m):Ghost<Seq<usize>>)->(out:Job<T>)
    requires good(old(q),s,f,m),*old(movable)==m.len(),m.len()>0,
        src_returns+s.len()<=*old(src)<=capacity,
        dst_returns<=*old(dst)<=capacity,*old(dst)-dst_returns<capacity,victim!=thief,
        forall|i:int|0<=i<s.len() ==> (#[trigger] jobs(old(q),s)[i]).owner==victim,
    ensures *final(src)+1==*old(src),*final(dst)+dst_returns==*old(dst)+1,
        *final(dst)<=capacity,*final(movable)+1==*old(movable),
        out.owner==thief,
        ({
            let k=selection(old(q),s,m,true);
            &&& 0<=k<s.len()
            &&& jobs(old(q),s)[k].owner==victim && jobs(old(q),s)[k].payload==out.payload
            &&& old(q).cells[s[k] as int].movable
            &&& good(final(q),s.remove(k),seq![s[k]]+f,remaining_mobile(old(q),s,m,k))
            &&& edit(jobs(old(q),s),Some(k),jobs(final(q),s.remove(k)))
            &&& src_returns+s.remove(k).len()<=*final(src)
            &&& *final(movable)==final(q).movable
            &&& forall|i:int|0<=i<s.remove(k).len() ==>
                (#[trigger] jobs(final(q),s.remove(k))[i]).owner==victim
        }),
{
    credit::reconcile(dst,dst_returns);
    let ghost k=selection(q,s,m,true);
    proof {
        assert(mobile(q,s,m,m.len()-1));
        assert(0<=k<s.len());
        assert(occupied(q,s,k));
    }
    let mut entry=dispatch(q,true,Ghost(s),Ghost(f),Ghost(m)).unwrap();
    if !cfg!(skip_steal_retag) {entry.owner=thief;}
    *movable-=1;
    credit::move_live(src,dst);
    proof {
        let before=jobs(old(q),s);
        let after=jobs(q,s.remove(k));
        before.remove_ensures(k);
        assert forall|i:int|0<=i<s.remove(k).len() implies (#[trigger] after[i]).owner==victim by {
            if i<k {assert(before[i].owner==victim);}
            else {assert(before[i+1].owner==victim);}
        }
    }
    entry
}
}
