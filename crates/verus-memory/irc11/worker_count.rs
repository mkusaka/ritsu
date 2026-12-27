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
        final(pt).get_timestamp(final(vs)@).is_some(),
        final(pt).get_timestamp(final(vs)@).unwrap()>=last+1,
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
proof fn append_chain<T>(q:Seq<Rmw<T>>,c:Rmw<T>)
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
        &&& c.op.load_timestamp==base+q.len()
        &&& final(pt).get_timestamp(final(vs)@).is_some()
        &&& final(pt).get_timestamp(final(vs)@).unwrap()>=base+q.len()+1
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
        final(a).loc()==strong.loc(),final(b).loc()==weak.loc(),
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
        final(a).get_timestamp(final(active)@).is_some(),
        final(a).get_timestamp(final(active)@).unwrap()>=bs+s.len()+1,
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
#[verifier::spinoff_prover]
fn release_retained<F>(empty:super::Payload<F>,strong:&PAtomicWeakUsize,weak:&PAtomicWeakUsize,
        Tracked(a):Tracked<&mut AtomicPointsTo<usize>>,Tracked(b):Tracked<&mut AtomicPointsTo<usize>>,
        Tracked(active):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Tracked(other):Tracked<&mut ViewSeen>,Tracked(other_rel):Tracked<ReleaseViewSeen>,
        Ghost(s):Ghost<Seq<Rmw<usize>>>,Ghost(w):Ghost<Seq<Rmw<usize>>>,
        Ghost(bs):Ghost<nat>,Ghost(bw):Ghost<nat>)->(done:Tracked<ViewSeen>)
    requires empty.owns(),empty.perm@.value().is_none(),
        strong.loc()==old(a).loc(),weak.loc()==old(b).loc(),strong.loc()!=weak.loc(),
        recording(s,*old(a),bs,1),recording(w,*old(b),bw,2),
    ensures final(a).loc()==strong.loc(),final(b).loc()==weak.loc(),
        frontier(*final(a),bs,bs+s.len()+1,0usize),frontier(*final(b),bw,bw+w.len()+2,0usize),
        done@@.contains(old(active)@),
{
    let ghost prior=active@;
    let early=if cfg!(early_upgrade_probe_control) {
        let (value,_,_)=strong.load(Ordering::Relaxed,Tracked(&mut *active),Tracked(&*a));
        Some(value)
    } else {None};
    let dormant=defer_weak(empty,strong,weak,Tracked(&mut *a),Tracked(&mut *b),Tracked(&mut *active),Tracked(rel),
        Ghost(s),Ghost(w),Ghost(bs),Ghost(bw),Ghost(2usize));
    let (seen,_,Ghost(ld))=strong.load(Ordering::Relaxed,Tracked(active),Tracked(&*a));
    proof {
        // The writer view is a lower bound. Membership in the dense
        // history also bounds the actual observation from above.
        assert(a.hist().contains_timestamp(ld.timestamp));
        assert(ld.timestamp==bs+s.len()+1);
        assert(seen==0);
    }
    let observed=match early {Some(value)=>value,None=>seen};
    assert(observed==0);
    let ghost history=if cfg!(missing_implicit_release_control) {w} else {w.push(dormant.anchor@)};
    assert(w.len()<history.len());
    assert(history[w.len() as int]==dormant.anchor@);
    let done=reclaim_weak(dormant,weak,Tracked(b),Tracked(other),Tracked(other_rel),
        Ghost(history),Ghost(bw),Ghost(w.len() as int),Ghost(prior));
    done
}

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
    let done=release_retained(empty,strong,weak,Tracked(a),Tracked(b),Tracked(active),Tracked(rel),
        Tracked(other),Tracked(other_rel),Ghost(s),Ghost(w),Ghost(bs),Ghost(bw));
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
verus! {
spec fn reserved_prefix(q:Seq<Rmw<u8>>,id:u8,pt:AtomicPointsTo<u8>,base:nat)->bool {
    &&& chain(q,0,q.len()-1) && super::acquired(q[0],id)
    &&& q.last().after==pt
    &&& frontier(pt,base,q.last().op.load_timestamp+1,q.last().next)
    &&& forall|k:int|0<k<q.len() ==> !super::granted(#[trigger] q[k],super::available_bit(id))
}

#[verifier::spinoff_prover]
fn release_credit(cell:&PAtomicWeakU8,position:usize,
        Tracked(p):Tracked<&mut AtomicPointsTo<u8>>,Tracked(vs):Tracked<&mut ViewSeen>,
        Ghost(q):Ghost<Seq<Rmw<u8>>>,Ghost(base):Ghost<nat>,Ghost(id):Ghost<u8>,Ghost(lane):Ghost<usize>)
        ->(out:(usize,u8,Ghost<super::LeaseTrace>))
    requires cell.loc()==old(p).loc(),reserved_prefix(q,id,*old(p),base),
        position==lane as int*7+id,
    ensures out.0==lane,out.1==1u8<<id,cell.loc()==final(p).loc(),
        q.last().next&out.1==0,frontier(*final(p),base,q.last().op.load_timestamp+2,q.last().next|out.1),
        ({
            let trace=out.2@;
            let c=trace.mask[trace.release];
            &&& super::holds(trace) && trace.claim==0 && trace.index==id
            &&& trace.release==q.len() && trace.mask==q.push(c)
            &&& c.before==*old(p) && c.after==*final(p)
            &&& c.previous==q.last().next && c.next==q.last().next|out.1
            &&& c.start==old(vs)@ && c.end==final(vs)@
            &&& final(vs)@.contains(old(vs)@)
        }),
{
    let (row,index)=super::routes::locate(position);
    proof {
        super::successful_claim(q[0],id);
        assert(index==id);
    }
    let bit=super::mask::bit(index);
    let order=if cfg!(weak_credit_return_control) {Ordering::Relaxed} else {Ordering::Release};
    let tracked rel=ReleaseViewSeen::new();
    let (previous,Tracked(acq),Ghost(op))=cell.fetch_or(bit,order,Tracked(&mut *vs),
        Tracked(rel),Tracked(&mut *p));
    let ghost c=Rmw{before:*old(p),after:*p,start:old(vs)@,end:vs@,release:rel@,
        acquire:acq@,previous,next:previous|bit,op,order};
    let ghost trace=super::LeaseTrace{mask:q.push(c),claim:0,index:id,release:q.len() as int};
    proof {
        assert(super::returned_bit(c,id));
        extend(c,base,q.last().op.load_timestamp+1,q.last().next);
        append_chain(q,c);
        assert forall|k:int|0<k<trace.release implies
            !super::granted(#[trigger] trace.mask[k],super::available_bit(id)) by {
            assert(trace.mask[k]==q[k]);
        }
        assert(super::holds(trace));
        super::reserved_until(trace,trace.release);
        super::retained(c);
        assert(previous&bit==0);
    }
    (row,bit,Ghost(trace))
}
}
verus! {
// Start after the old seat was returned and its synchronous callback
// completed. The final destination release event is not an input.
#[verifier::spinoff_prover]
fn reject_credit<F,H>(job:super::Cargo<super::Payload<F>>,handle:H,parent:Option<usize>,
        abandoned:bool,before:bool,clean:bool,control:&PAtomicWeakU64,mask:&PAtomicWeakU8,
        Tracked(word):Tracked<&AtomicPointsTo<u64>>,Tracked(bits):Tracked<&mut AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Ghost(x):Ghost<super::Theft>,
        Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(j):Ghost<int>,Ghost(init):Ghost<vstd::thread_view::ThreadView>,
        Ghost(prefix):Ghost<Seq<Rmw<u8>>>,Ghost(base):Ghost<nat>,Ghost(id):Ghost<u8>,
        Ghost(lane):Ghost<usize>)->(out:(super::Payload<F>,H,Option<usize>,Option<usize>,u8,Ghost<super::LeaseTrace>))
    requires job.outcome.is_some(),job.outcome.unwrap().live(),job.credit.position==lane as int*7+id,
        super::first_close(q,j,init),control.loc()==word.loc(),*word==q[j].after,
        old(vs)@.contains(q[j].end),old(vs)@.contains(x.origin.mask[x.origin.release].end),
        mask.loc()==old(bits).loc(),reserved_prefix(prefix,id,*old(bits),base),
        super::moved_slot(x),super::holds(x.origin),
        x.origin.mask[x.origin.claim].before.loc()!=prefix[0].before.loc(),
        x.ready[x.steal].start.contains(prefix[0].end),
        x.origin.mask[x.origin.release].start.contains(x.empty.end),
    ensures out.0.owns(),out.0.body==job.outcome.unwrap().body,out.0.perm@.value().is_none(),
        out.1==handle,out.2==if abandoned && before {None} else {parent},
        out.3==if abandoned && before {parent} else {None},
        out.4==1u8<<id,mask.loc()==final(bits).loc(),
        frontier(*final(bits),base,prefix.last().op.load_timestamp+2,prefix.last().next|out.4),
        super::shipped(x,out.5@),super::landed(x,out.5@),
        out.5@.mask[out.5@.release].after==*final(bits),
        final(vs)@.contains(x.initialized),final(vs)@.contains(x.empty.end),
        final(vs)@.contains(q[j].end),
{
    let (raw,Ghost(r))=super::callback_observe(control,Tracked(word),Tracked(&mut *vs),
        Ghost(q),Ghost(j),Ghost(init));
    let bytes=vstd::bytes::u64_to_le_bytes(raw);
    let rejected=super::accept_claim(Some(job),bytes[7]>=8).err().unwrap().unwrap();
    let mut credit=Some(rejected.credit);
    let (owned,cancelled)=super::reply::unstarted::<super::Credit,u8>(&mut credit);
    let mut payload=rejected.outcome.unwrap();
    *payload.body.borrow_mut(Tracked(payload.perm.borrow_mut()))=None;
    let (row,bit,Ghost(d))=release_credit(mask,owned.position,Tracked(&mut *bits),
        Tracked(&mut *vs),Ghost(prefix),Ghost(base),Ghost(id),Ghost(lane));
    proof {
        let c=d.mask[d.release];
        assert(d.mask[0]==prefix[0]);
        assert(super::shipped(x,d));
        super::stolen(x,d);
        assert(c.start==r.after);
        vstd::thread_view::ThreadView::contains_refl(r.after);
        super::reject_visible(r,raw,x,d);
        vstd::thread_view::ThreadView::contains_trans(c.end,c.start,x.empty.end);
        vstd::thread_view::ThreadView::contains_trans(c.end,c.start,x.initialized);
        vstd::thread_view::ThreadView::contains_trans(c.end,c.start,q[j].end);
    }
    let mut receipt=Some(handle);
    let (owner,_,_,wake,removed,due)=super::reply::publish(&mut receipt,Some(None),0,cancelled,
        abandoned,before,clean,parent);
    assert(credit.is_none() && receipt.is_none() && due.is_none());
    (payload,owner,wake,removed,bit,Ghost(d))
}
}
verus! {
// With a withdrawn joiner the last worker may have to wait for an
// explicit weak observer. The worker view flows through
// the read, release and last count without a guessed intermediate view.
#[verifier::spinoff_prover]
fn reject_last<F>(job:super::Cargo<super::Payload<F>>,parent:Option<usize>,clean:bool,escaped:bool,
        control:&PAtomicWeakU64,mask:&PAtomicWeakU8,Tracked(word):Tracked<&AtomicPointsTo<u64>>,
        Tracked(bits):Tracked<&mut AtomicPointsTo<u8>>,Tracked(vs):Tracked<&mut ViewSeen>,
        Ghost(x):Ghost<super::Theft>,Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(j):Ghost<int>,
        Ghost(init):Ghost<vstd::thread_view::ThreadView>,Ghost(prefix):Ghost<Seq<Rmw<u8>>>,
        Ghost(base):Ghost<nat>,Ghost(id):Ghost<u8>,Ghost(lane):Ghost<usize>,
        strong:&PAtomicWeakUsize,weak:&PAtomicWeakUsize,
        Tracked(a):Tracked<&mut AtomicPointsTo<usize>>,Tracked(b):Tracked<&mut AtomicPointsTo<usize>>,
        Tracked(other):Tracked<&mut ViewSeen>,Tracked(other_rel):Tracked<ReleaseViewSeen>,
        Tracked(rel):Tracked<ReleaseViewSeen>,Ghost(s):Ghost<Seq<Rmw<usize>>>,
        Ghost(w):Ghost<Seq<Rmw<usize>>>,Ghost(bs):Ghost<nat>,Ghost(bw):Ghost<nat>)
        ->(out:(Option<usize>,u8,Tracked<ViewSeen>))
    requires job.outcome.is_some(),job.outcome.unwrap().live(),job.credit.position==lane as int*7+id,
        super::first_close(q,j,init),control.loc()==word.loc(),*word==q[j].after,
        old(vs)@.contains(q[j].end),old(vs)@.contains(x.origin.mask[x.origin.release].end),
        mask.loc()==old(bits).loc(),reserved_prefix(prefix,id,*old(bits),base),
        super::moved_slot(x),super::holds(x.origin),
        x.origin.mask[x.origin.claim].before.loc()!=prefix[0].before.loc(),
        x.ready[x.steal].start.contains(prefix[0].end),
        x.origin.mask[x.origin.release].start.contains(x.empty.end),
        strong.loc()==old(a).loc(),weak.loc()==old(b).loc(),strong.loc()!=weak.loc(),
        recording(s,*old(a),bs,1),recording(w,*old(b),bw,if escaped {2usize} else {1usize}),
    ensures out.0==parent,out.1==1u8<<id,mask.loc()==final(bits).loc(),
        frontier(*final(bits),base,prefix.last().op.load_timestamp+2,prefix.last().next|out.1),
        final(a).loc()==strong.loc(),final(b).loc()==weak.loc(),
        frontier(*final(a),bs,bs+s.len()+1,0usize),frontier(*final(b),bw,bw+w.len()+(if escaped {2nat} else {1nat}),0usize),
        out.2@@.contains(x.initialized),out.2@@.contains(x.empty.end),out.2@@.contains(q[j].end),
{
    let (empty,_,wake,removed,bit,_)=reject_credit(job,(),parent,true,true,clean,control,mask,
        Tracked(word),Tracked(bits),Tracked(&mut *vs),Ghost(x),Ghost(q),Ghost(j),Ghost(init),
        Ghost(prefix),Ghost(base),Ghost(id),Ghost(lane));
    assert(wake.is_none());
    let ghost released=vs@;
    let done=if escaped {
        release_retained(empty,strong,weak,Tracked(a),Tracked(b),Tracked(vs),Tracked(rel),
            Tracked(other),Tracked(other_rel),Ghost(s),Ghost(w),Ghost(bs),Ghost(bw))
    } else {
        release_both(empty,strong,weak,Tracked(a),Tracked(b),Tracked(vs),Tracked(rel),
            Ghost(s),Ghost(w),Ghost(bs),Ghost(bw))
    };
    proof {
        vstd::thread_view::ThreadView::contains_trans(done@@,released,x.initialized);
        vstd::thread_view::ThreadView::contains_trans(done@@,released,x.empty.end);
        vstd::thread_view::ThreadView::contains_trans(done@@,released,q[j].end);
    }
    (removed,bit,done)
}
}
include!("worker_rights.rs");
include!("worker_fanout.rs");
include!("worker_upgrade.rs");
}
