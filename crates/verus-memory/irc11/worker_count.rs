// The physical last decrement. Dense history rules out choosing an
// older positive count in the presence of a later release or clone.
include!("worker_arc.rs");
mod counter {
use super::{Rmw,valid,chain,linked,adjacent,count_step,CountHistory,counted,acquire_last};
use vstd::prelude::*;
use vstd::thread_view::{ViewSeen,ReleaseViewSeen,AcquireViewSeen};
use vstd::atomic_weak::*;
use core::sync::atomic::Ordering;
include!("../proofs/support/history_dense.rs");
verus! {
fn release_unit(cell:&PAtomicWeakUsize,Tracked(pt):Tracked<&mut AtomicPointsTo<usize>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(value):Ghost<usize>)
        ->(out:(usize,Tracked<AcquireViewSeen>,Ghost<Rmw<usize>>))
    requires cell.loc()==old(pt).loc(),frontier(*old(pt),base,last,value),value>0,
    ensures out.0==value,frontier(*final(pt),base,last+1,(value-1) as usize),
        final(pt).loc()==cell.loc(),
        ({
            let c=out.2@;
            &&& valid(c) && count_step(c) && c.order==Ordering::Release
            &&& c.previous==value && c.next==value-1
            &&& c.op.load_timestamp==last
            &&& c.before==*old(pt) && c.after==*final(pt)
            &&& c.start==old(vs)@ && c.end==final(vs)@ && c.acquire==out.1@@
        }),
{
    let ghost start=vs@;
    let ghost prior=*pt;
    let amount=if cfg!(double_release_control) {2usize} else {1usize};
    let (old,acquire,op)=cell.fetch_sub_wrapping(amount,Ordering::Release,Tracked(vs),Tracked(rel),Tracked(pt));
    let ghost cut=Rmw{before:prior,after:*pt,previous:old,
        next:vstd::wrapping::usize_specs::wrapping_sub(old,amount),
        start,end:vs@,release:rel@,acquire:acquire@@,op:op@,order:Ordering::Release};
    proof {extend(cut,base,last,value);}
    (old,acquire,Ghost(cut))
}
}

verus! {
spec fn recording(q:Seq<Rmw<usize>>,p:AtomicPointsTo<usize>,base:nat,value:usize)->bool {
    &&& frontier(p,base,base+q.len(),value)
    &&& value>0
    &&& if q.len()==0 {value==1} else {
        &&& chain(q,0,q.len()-1)
        &&& q[0].previous==1
        &&& forall|k:int|0<=k<q.len() ==> count_step(#[trigger] q[k])
        &&& q.last().after==p && q.last().op.load_timestamp+1==base+q.len()
    }
}

#[verifier::spinoff_prover]
proof fn append_chain(q:Seq<Rmw<usize>>,c:Rmw<usize>)
    requires valid(c),q.len()>0 ==> chain(q,0,q.len()-1) && adjacent(q.last(),c),
    ensures chain(q.push(c),0,q.len() as int),
{
    reveal(linked);
    let n=q.len() as int;
    let result=q.push(c);
    assert forall|k:int|0<=k<=n implies valid(#[trigger] result[k]) by {
        if k<n {assert(result[k]==q[k]);}
        else {assert(result[k]==c);}
    }
    assert forall|k:int|0<=k<n implies adjacent(#[trigger] result[k],result[k+1]) by {
        assert(result[k]==q[k]);
        if k+1<n {assert(result[k+1]==q[k+1]);}
        else {assert(q[k]==q.last() && result[k+1]==c);}
    }
}

proof fn record(q:Seq<Rmw<usize>>,c:Rmw<usize>,base:nat)
    requires recording(q,c.before,base,c.previous),
        valid(c),count_step(c),c.op.load_timestamp==base+q.len(),
        frontier(c.after,base,c.op.load_timestamp+1,c.next),
    ensures c.next==0 ==> counted(CountHistory{cuts:q.push(c),last:q.len() as int}),
        c.next>0 ==> recording(q.push(c),c.after,base,c.next),
{
    append_chain(q,c);
    let n=q.len() as int;
    let result=q.push(c);
    assert(result.last()==c);
    if n==0 {assert(result[0]==c);} else {assert(result[0]==q[0]);}
    assert forall|k:int|0<=k<=n implies count_step(#[trigger] result[k]) by {
        if k<n {assert(result[k]==q[k]);}
    }
}

fn drop_count(cell:&PAtomicWeakUsize,Tracked(pt):Tracked<&mut AtomicPointsTo<usize>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(q):Ghost<Seq<Rmw<usize>>>,Ghost(base):Ghost<nat>,Ghost(value):Ghost<usize>)
        ->(out:(Option<Tracked<ViewSeen>>,Ghost<Rmw<usize>>))
    requires cell.loc()==old(pt).loc(),recording(q,*old(pt),base,value),
    ensures ({
        let c=out.1@;
        &&& valid(c) && c.order==Ordering::Release && final(pt).loc()==cell.loc()
        &&& c.before==*old(pt) && c.after==*final(pt)
        &&& c.start==old(vs)@ && c.end==final(vs)@
        &&& c.previous==value && c.next==value-1
        &&& out.0.is_some()==(value==1)
        &&& frontier(*final(pt),base,base+q.len()+1,c.next)
        &&& match out.0 {
            Some(view)=>counted(CountHistory{cuts:q.push(c),last:q.len() as int}) &&
                view@@==c.acquire && view@@.contains(c.start) &&
                forall|k:int|0<=k<q.len() && super::sends(#[trigger] q[k]) ==> view@@.contains(q[k].start),
            None=>recording(q.push(c),*final(pt),base,c.next),
        }
    }),
{
    let (previous,acq,cut)=release_unit(cell,Tracked(pt),Tracked(vs),Tracked(rel),
        Ghost(base),Ghost(base+q.len()),Ghost(value));
    proof {record(q,cut@,base);}
    if previous==1 {
        let result=acquire_last::<usize>(acq,Ghost(q.push(cut@)),Ghost(q.len() as int));
        proof {
            assert(super::sends(q.push(cut@)[q.len() as int]));
            assert forall|k:int|0<=k<q.len() && super::sends(#[trigger] q[k]) implies
                result@@.contains(q[k].start) by {assert(q.push(cut@)[k]==q[k]);}
        }
        (Some(result),cut)
    } else {
        (None,cut)
    }
}
}

// The common case where the implicit weak is also the last weak. Feed
// the strong fence permission straight to the implicit weak release.
// Neither of these histories assumes the final RMW has already run.
verus! {
fn release_both<F>(payload:super::Payload<F>,
        strong:&PAtomicWeakUsize,weak:&PAtomicWeakUsize,
        Tracked(a):Tracked<&mut AtomicPointsTo<usize>>,Tracked(b):Tracked<&mut AtomicPointsTo<usize>>,
        Tracked(active):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(s):Ghost<Seq<Rmw<usize>>>,Ghost(w):Ghost<Seq<Rmw<usize>>>,
        Ghost(bs):Ghost<nat>,Ghost(bw):Ghost<nat>)->(done:Tracked<ViewSeen>)
    requires payload.owns(),payload.perm@.value().is_none(),
        strong.loc()==old(a).loc(),weak.loc()==old(b).loc(),strong.loc()!=weak.loc(),
        recording(s,*old(a),bs,1),recording(w,*old(b),bw,1),
    ensures frontier(*final(a),bs,bs+s.len()+1,0usize),
        frontier(*final(b),bw,bw+w.len()+1,0usize),done@@.contains(old(active)@),
        forall|k:int|0<=k<s.len() && super::sends(#[trigger] s[k]) ==> done@@.contains(s[k].start),
        forall|k:int|0<=k<w.len() && super::sends(#[trigger] w[k]) ==> done@@.contains(w[k].start),
{
    let (first,c)=drop_count(strong,Tracked(a),Tracked(active),Tracked(rel),Ghost(s),Ghost(bs),Ghost(1usize));
    let Tracked(mut acquired)=first.unwrap();
    let ghost prior=acquired@;
    let (last,d)=drop_count(weak,Tracked(b),Tracked(&mut acquired),Tracked(rel),Ghost(w),Ghost(bw),Ghost(1usize));
    let done=last.unwrap();
    proof {
        vstd::thread_view::ThreadView::contains_trans(done@@,prior,old(active)@);
        assert forall|k:int|0<=k<s.len() && super::sends(#[trigger] s[k]) implies
            done@@.contains(s[k].start) by {
            vstd::thread_view::ThreadView::contains_trans(done@@,prior,s[k].start);
        }
    }
    payload.reclaim();
    done
}
}

verus! {
// An explicit weak may outlive both the worker and the join. This
// right cannot destroy the future again. It retains the empty storage
// and identifies the exact implicit weak release in the later trace.
struct Dormant<F> {
    storage:super::Payload<F>,
    anchor:Ghost<Rmw<usize>>,
}
impl<F> Dormant<F> {
    spec fn retained(&self)->bool {
        self.storage.owns() && self.storage.perm@.value().is_none() && super::sends(self.anchor@)
    }
}

fn defer_weak<F>(payload:super::Payload<F>,
        strong:&PAtomicWeakUsize,weak:&PAtomicWeakUsize,
        Tracked(a):Tracked<&mut AtomicPointsTo<usize>>,Tracked(b):Tracked<&mut AtomicPointsTo<usize>>,
        Tracked(active):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(s):Ghost<Seq<Rmw<usize>>>,Ghost(w):Ghost<Seq<Rmw<usize>>>,
        Ghost(bs):Ghost<nat>,Ghost(bw):Ghost<nat>,Ghost(refs):Ghost<usize>)->(out:Dormant<F>)
    requires payload.owns(),payload.perm@.value().is_none(),
        strong.loc()==old(a).loc(),weak.loc()==old(b).loc(),strong.loc()!=weak.loc(),
        recording(s,*old(a),bs,1),recording(w,*old(b),bw,refs),refs>1,
    ensures frontier(*final(a),bs,bs+s.len()+1,0usize),out.storage==payload,out.retained(),
        final(a).loc()==strong.loc(),final(b).loc()==weak.loc(),
        recording(w.push(out.anchor@),*final(b),bw,(refs-1) as usize),
        out.anchor@.start.contains(old(active)@),
        forall|k:int|0<=k<s.len() && super::sends(#[trigger] s[k]) ==> out.anchor@.start.contains(s[k].start),
{
    let (first,_)=drop_count(strong,Tracked(a),Tracked(active),Tracked(rel),Ghost(s),Ghost(bs),Ghost(1usize));
    let Tracked(mut acquired)=first.unwrap();
    let (last,d)=drop_count(weak,Tracked(b),Tracked(&mut acquired),Tracked(rel),Ghost(w),Ghost(bw),Ghost(refs));
    assert(last.is_none());
    proof {
        assert(count_step(w.push(d@)[w.len() as int]));
        assert(super::sends(d@));
    }
    Dormant{storage:payload,anchor:d}
}

fn reclaim_weak<F>(dormant:Dormant<F>,weak:&PAtomicWeakUsize,
        Tracked(b):Tracked<&mut AtomicPointsTo<usize>>,Tracked(active):Tracked<&mut ViewSeen>,
        Tracked(rel):Tracked<ReleaseViewSeen>,Ghost(q):Ghost<Seq<Rmw<usize>>>,
        Ghost(base):Ghost<nat>,Ghost(i):Ghost<int>,Ghost(cleaned):Ghost<vstd::thread_view::ThreadView>)
        ->(done:Tracked<ViewSeen>)
    requires dormant.retained(),weak.loc()==old(b).loc(),recording(q,*old(b),base,1),
        0<=i<q.len(),q[i]==dormant.anchor@,dormant.anchor@.start.contains(cleaned),
    ensures frontier(*final(b),base,base+q.len()+1,0usize),done@@.contains(cleaned),
        final(b).loc()==weak.loc(),
        forall|k:int|0<=k<q.len() && super::sends(#[trigger] q[k]) ==> done@@.contains(q[k].start),
{
    let (last,_)=drop_count(weak,Tracked(b),Tracked(active),Tracked(rel),Ghost(q),Ghost(base),Ghost(1usize));
    let done=last.unwrap();
    proof {
        assert(super::sends(q[i]));
        vstd::thread_view::ThreadView::contains_trans(done@@,q[i].start,cleaned);
    }
    dormant.storage.reclaim();
    done
}
}
verus! {
// The receipt was withdrawn. One weak observer survives the worker's
// last strong and implicit weak. Only its release reclaims the storage.
#[verifier::spinoff_prover]
fn rejected_with_weak<F>(cell:&super::PCell<Option<super::Cargo<super::Payload<F>>>>,
        Tracked(token):Tracked<&mut super::PointsTo<Option<super::Cargo<super::Payload<F>>>>>,
        src:&super::LaneReceipt,dst:&super::LaneReceipt,future:F,parent:Option<usize>,clean:bool,
        word:u64,Ghost(stage):Ghost<super::Stage>,Ghost(x):Ghost<super::Theft>,
        Ghost(d):Ghost<super::LeaseTrace>,Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(j):Ghost<int>,
        Ghost(init):Ghost<vstd::thread_view::ThreadView>,Ghost(r):Ghost<super::ClosedInbox>,
        strong:&PAtomicWeakUsize,weak:&PAtomicWeakUsize,
        Tracked(a):Tracked<&mut AtomicPointsTo<usize>>,Tracked(b):Tracked<&mut AtomicPointsTo<usize>>,
        Tracked(active):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Tracked(other):Tracked<&mut ViewSeen>,Tracked(other_rel):Tracked<ReleaseViewSeen>,
        Ghost(s):Ghost<Seq<Rmw<usize>>>,Ghost(w):Ghost<Seq<Rmw<usize>>>,
        Ghost(bs):Ghost<nat>,Ghost(bw):Ghost<nat>)
        ->(out:(Option<usize>,u8,u8,Tracked<ViewSeen>))
    requires cell.id()==old(token).id(),old(token).value().is_none(),
        super::shipped(x,d),super::staged(stage,x),src.worker!=dst.worker,
        super::matches_lane(*src,x.origin),super::matches_lane(*dst,d),
        super::first_close(q,j,init),r.points==q[j].after,r.before.contains(q[j].end),
        load_acquire(r.points,r.before,r.after,word,r.timestamp,r.msg),
        r.before.contains(x.origin.mask[x.origin.release].end),d.mask[d.release].start.contains(r.after),
        old(active)@.contains(d.mask[d.release].start),
        strong.loc()==old(a).loc(),weak.loc()==old(b).loc(),strong.loc()!=weak.loc(),
        recording(s,*old(a),bs,1),recording(w,*old(b),bw,2),
    ensures final(token).id()==cell.id(),final(token).value().is_none(),
        out.0==parent,out.1==1u8<<x.origin.index,out.2==1u8<<d.index,
        final(a).loc()==strong.loc(),final(b).loc()==weak.loc(),
        frontier(*final(a),bs,bs+s.len()+1,0usize),frontier(*final(b),bw,bw+w.len()+2,0usize),
        out.3@@.contains(old(active)@),out.3@@.contains(x.initialized),
        out.3@@.contains(x.empty.end),out.3@@.contains(q[j].end),
{
    let payload=super::Payload::new(future);
    let (empty,_,run,wake,removed,from,to)=super::cancel_after_transfer(cell,Tracked(&mut *token),
        src,dst,payload,(),parent,true,true,clean,word,Ghost(stage),Ghost(x),Ghost(d),
        Ghost(q),Ghost(j),Ghost(init),Ghost(r));
    assert(!run && wake.is_none());
    let ghost prior=active@;
    let dormant=defer_weak(empty,strong,weak,Tracked(a),Tracked(&mut *b),Tracked(active),Tracked(rel),
        Ghost(s),Ghost(w),Ghost(bs),Ghost(bw),Ghost(2usize));
    let ghost history=if cfg!(missing_implicit_release_control) {w} else {w.push(dormant.anchor@)};
    assert(w.len()<history.len());
    assert(history[w.len() as int]==dormant.anchor@);
    let done=reclaim_weak(dormant,weak,Tracked(b),Tracked(other),Tracked(other_rel),
        Ghost(history),Ghost(bw),Ghost(w.len() as int),Ghost(prior));
    proof {
        let start=d.mask[d.release].start;
        vstd::thread_view::ThreadView::contains_trans(done@@,prior,start);
        vstd::thread_view::ThreadView::contains_trans(done@@,start,x.initialized);
        vstd::thread_view::ThreadView::contains_trans(done@@,start,x.empty.end);
        vstd::thread_view::ThreadView::contains_trans(done@@,start,q[j].end);
    }
    (removed,from,to,done)
}
}
include!("worker_rights.rs");
include!("worker_fanout.rs");
include!("worker_upgrade.rs");
}
