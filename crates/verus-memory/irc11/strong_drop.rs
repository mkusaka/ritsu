// Executable weak-atomic suffix with typed raw storage. The complete
// successful RMW history has no holes after the initial timestamp.
include!("strong_progress.rs");
include!("../src/strong_layout.rs");
use vstd::atomic_weak::PAtomicWeakUsize as AtomicUsize;
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};
use vstd::raw_ptr::{ptr_mut_read,ptr_ref,deallocate,PointsTo,Dealloc};
use vstd::resource::frac_opt::Frac;
use vstd::layout::{size_of,align_of};
macro_rules! checked_layout {
    ($allocation:item)=>{verus! {$allocation}};
}
strong_layout!(checked_layout);
macro_rules! production {
    ($retain:ident,$release:ident,$observe:ident,$read:ident) => {
        verus! {const RELEASE:Ordering=Ordering::$release;}
    };
}
strong_orders!(production);

verus! {
type Share<T>=Frac<PointsTo<Allocation<T>>>;
spec fn unit()->real { (1 as real)/(18446744073709551616 as real) }
tracked struct Pool<T> {
    tracked credit:Share<T>,
    tracked free:Dealloc,
    tracked count:AtomicPointsTo<usize>,
    ghost base:nat,
    ghost last:nat,
    ghost n:usize,
    ghost seen:Set<ThreadView>,
}

spec fn dense(p:AtomicPointsTo<usize>,base:nat,last:nat,n:usize)->bool {
    &&& base<=last
    &&& forall|i:nat| base<=i<last ==> (#[trigger] p.hist().get(i)).unwrap().0>0
    &&& forall|i:nat| #[trigger] p.hist().contains_timestamp(i)==(base<=i<=last)
    &&& p.hist().get(last).is_some() && p.hist().get(last).unwrap().0==n
}

spec fn linked<T>(p:*mut Allocation<T>,s:&Pool<T>)->bool {
    let body=s.credit.resource();
    &&& body.ptr()==p && body.is_init() && p.addr()!=0
    &&& s.free.addr()==p.addr() && s.free.provenance()==p@.provenance
    &&& s.free.size()==size_of::<Allocation<T>>() && s.free.align()==align_of::<Allocation<T>>()
    &&& s.count.loc()==body.value().owners.loc()
    &&& s.n>0
    &&& s.credit.frac()+(s.n as real)*unit()==1 as real
    &&& dense(s.count,s.base,s.last,s.n)
    &&& forall|v:ThreadView|#[trigger] s.seen.contains(v) ==>
        s.count.hist().get(s.last).unwrap().1.contains(v)
}
spec fn owns<T>(s:&Pool<T>,h:&Share<T>)->bool {
    h.id()==s.credit.id() && h.frac()==unit()
}

proof fn contiguous(c:Cut,base:nat,last:nat,n:usize,order:Ordering)
    requires n>0,dense(c.before,base,last,n),update_success(c.before,c.after,c.start,c.end,
        c.release,c.acquire,c.previous,c.next,order,c.op),
    ensures c.op.load_timestamp==last,c.previous==n,
        dense(c.after,base,last+1,c.next),
        c.before.hist().get(last)==Some((n,c.op.load_message_view)),
        c.after.hist().get(last+1)==Some((c.next,c.op.store_message_view)),
{
    let t=c.op.load_timestamp;
    assert(c.before.hist().contains_timestamp(t));
    assert(!c.before.hist().contains_timestamp(t+1));
    assert(t==last);
    assert forall|k:nat| base<=k<last+1 implies (#[trigger] c.after.hist().get(k)).unwrap().0>0 by {
        assert(c.before.hist().contains_timestamp(k));
        assert(c.before.hist().get(k)==c.after.hist().get(k));
    }
    assert forall|k:nat| #[trigger] c.after.hist().contains_timestamp(k)==(base<=k<=last+1) by {
        if base<=k<=last+1 {
            if k<=last {assert(c.before.hist().contains_timestamp(k));}
            else {history_insert_contains_inserted_timestamp(c.before.hist(),last+1,c.next,c.op.store_message_view);}
        }
        if c.after.hist().contains_timestamp(k) {
            history_insert_contains_timestamp_cases(c.before.hist(),last+1,c.next,c.op.store_message_view,k);
        }
    }
}
}

#[allow(unused_macros)]
mod decisions {
use super::*;
include!("../src/strong_steps.rs");
macro_rules! last_release {
    ($unused:item fn owns_allocation($m:ident:usize)->bool $body:block) => {
        verus! {
            pub(super) fn owns_allocation($m:usize)->(out:bool)
                ensures out==($m==1),
            $body
        }
    };
}
strong_steps!(last_release);
}
use decisions::owns_allocation;

verus! {
proof fn imported(c:Cut)
    requires update_success(c.before,c.after,c.start,c.end,c.release,c.acquire,
        c.previous,c.next,release_order(),c.op),
    ensures c.end.contains(c.start),c.end.contains(c.op.load_message_view),
        c.op.store_message_view.contains(c.end),
{
    ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
    ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
    ThreadView::contains_strict_contains(c.op.store_message_view,c.op.load_message_view);
    ThreadView::contains_trans(c.end,c.op.store_message_view,c.op.load_message_view);
}

// A callback must run under the acquired view and while the
// allocation's exact deallocation permission is still available.
fn invoke<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,value:T,finish:F,Tracked(free):Tracked<&Dealloc>,
    Tracked(view):Tracked<&ViewSeen>,Ghost(seen):Ghost<Set<ThreadView>>)->(out:R)
    requires free.addr()==p.addr(),free.provenance()==p@.provenance,
        forall|v:ThreadView| #[trigger] seen.contains(v) ==> view@.contains(v),
        finish.requires((value,)),
    ensures finish.ensures((value,),out),
{
    finish(value)
}

// Use the production NonNull construction and raw extraction. The
// initialized borrow still requires this handle's tracked credit.
struct Owner<T> { ptr:core::ptr::NonNull<Allocation<T>> }
fn wrap_owner<T>(p:*mut Allocation<T>)->(out:Owner<T>)
    requires p.addr()!=0,
    ensures out.ptr.as_ptr()==p,
{
    Owner{ptr:owner_pointer!(new p)}
}
impl<T> Owner<T> {
    fn as_ptr(&self)->(out:*mut Allocation<T>)
        ensures out==self.ptr.as_ptr(),
    {owner_pointer!(raw self.ptr)}
    fn allocation<'a>(&self,Tracked(h):Tracked<&'a Share<T>>)->(out:&'a Allocation<T>)
        requires h.resource().ptr()==self.ptr.as_ptr(),h.resource().is_init(),
        ensures *out==h.resource().value(),
    {
        ptr_ref(self.as_ptr() as *const Allocation<T>,Tracked(h.borrow()))
    }
}

fn release<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,Tracked(s):Tracked<Pool<T>>,
    Tracked(h):Tracked<Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,finish:F)
    ->(out:Result<R,Tracked<Pool<T>>>)
    requires linked(p,&s),owns(&s,&h),finish.requires((s.credit.resource().value().value,)),
    ensures final(vs)@.contains(old(vs)@),
        forall|v:ThreadView| #[trigger] s.seen.contains(v) ==> final(vs)@.contains(v),
        match out {
            Ok(v)=>s.n==1 && finish.ensures((s.credit.resource().value().value,),v),
            Err(rest)=>linked(p,&rest@) && rest@.credit.id()==s.credit.id()
                && rest@.count.get_timestamp(final(vs)@).is_some()
                && rest@.last<=rest@.count.get_timestamp(final(vs)@).unwrap()
                && rest@.credit.resource()==s.credit.resource() && rest@.free==s.free
                && rest@.n+1==s.n && rest@.seen==s.seen.insert(old(vs)@),
        },
{
    let tracked mut s=s;
    proof {h.agree(&s.credit);}
    let ghost before=s.count;
    let tracked rel=ReleaseViewSeen::new();
    release_owner!(wrap_owner(p),p,[verus_exec_expr!(Tracked(&h))],
        [verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),
            verus_exec_expr!(Tracked(&mut s.count))],
        receipt=>verus_exec_expr!({
            let (previous,Tracked(acq),Ghost(op))=receipt;
            proof {
                let c=Cut{before,after:s.count,start:old(vs)@,end:vs@,release:rel@,acquire:acq@,
                    previous,next:vstd::wrapping::usize_specs::wrapping_sub(previous,1),op};
                contiguous(c,s.base,s.last,s.n,release_order());
                imported(c);
                assert(c.next+1==s.n);
                assert forall|v:ThreadView| #[trigger] s.seen.contains(v) implies vs@.contains(v) by {
                    ThreadView::contains_trans(vs@,op.load_message_view,v);
                }
                assert forall|v:ThreadView| #[trigger] s.seen.insert(old(vs)@).contains(v)
                    implies op.store_message_view.contains(v) by {
                    ThreadView::contains_trans(op.store_message_view,vs@,v);
                }
                s.seen=s.seen.insert(old(vs)@);
                s.n=c.next;
                s.last=s.last+1;
                s.credit.combine(h);
            }
            previous
        }),verus_exec_expr!({
            assert(s.n==0 && s.credit.frac()==1 as real);
            let tracked (mut body,_)=s.credit.take_resource();
            let allocation=ptr_mut_read(p,Tracked(&mut body));
            let result=invoke(p,allocation.value,finish,Tracked(&s.free),Tracked(&*vs),Ghost(s.seen));
            let size=core::mem::size_of::<Allocation<T>>();
            let align=core::mem::align_of::<Allocation<T>>();
            let tracked bytes=body.into_raw();
            deallocate(p as *mut u8,size,align,Tracked(bytes),Tracked(s.free));
            Ok(result)
        }),verus_exec_expr!(Err(Tracked(s))))
}
}

verus! {
// Each scheduled invocation brings its own view. The count parameter is
// the number of handles supplied by the caller, never a speculative load.
fn drain<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,Tracked(s):Tracked<Pool<T>>,
    Tracked(rights):Tracked<Map<nat,Share<T>>>,Tracked(views):Tracked<Map<nat,ViewSeen>>,
    mut count:usize,Ghost(r):Ghost<Suffix>,finish:F)->(out:(R,Tracked<ViewSeen>))
    requires linked(p,&s),service(r),count==s.n,
        rights.dom()==(r.state)(0).live,rights.dom().len()==count,
        views.dom()==rights.dom(),
        forall|h:nat| #[trigger] rights.dom().contains(h) ==> owns(&s,&rights[h]),
        finish.requires((s.credit.resource().value().value,)),
    ensures finish.ensures((s.credit.resource().value().value,),out.0),
        forall|h:nat| #[trigger] views.dom().contains(h) ==> out.1@@.contains(views[h]@),
        forall|v:ThreadView| #[trigger] s.seen.contains(v) ==> out.1@@.contains(v),
{
    let tracked mut s=s;
    let tracked mut rights=rights;
    let ghost value=s.credit.resource().value().value;
    let ghost allocation=s.free;
    let ghost initial=s.seen;
    let ghost (k,f)=terminal(r);
    let ghost mut i=0nat;
    while count>1
        invariant service(r),i<=k,k<f,(r.action)(k) is Release,
            (r.state)(k).live.len()==1,(r.state)(k).loans.is_empty(),
            linked(p,&s),s.free==allocation,s.credit.resource().value().value==value,
            count==s.n,rights.dom()==(r.state)(i).live,rights.dom().len()==count,
            rights.dom().subset_of(views.dom()),initial.subset_of(s.seen),
            forall|h:nat| #[trigger] rights.dom().contains(h) ==> owns(&s,&rights[h]),
            forall|h:nat| #[trigger] views.dom().contains(h) && !rights.dom().contains(h)
                ==> s.seen.contains(views[h]@),
        decreases count,
    {
        let ghost (at,h)=next_release(r,i,k);
        assert(at<k && clean((r.state)(at),h));
        let tracked right=rights.tracked_remove(h);
        let tracked mut view=*views.tracked_borrow(h);
        let Tracked(rest)=release(p,Tracked(s),Tracked(right),Tracked(&mut view),|_unused:T| ()).unwrap_err();
        proof {
            s=rest;
            i=at+1;
        }
        count-=1;
    }
    let ghost (at,h)=next_release(r,i,k);
    proof {
        if at<k {
            prefix(r,at+1,k);
            assert((r.state)(at+1).live.is_empty());
            assert((r.state)(k).live.is_empty());
            assert(false);
        }
        assert(at==k && clean((r.state)(k),h));
        assert((r.action)(f)==Change::Finish);
        assert(rights.dom() =~= set![h]);
    }
    let tracked last=rights.tracked_remove(h);
    let tracked mut view=*views.tracked_borrow(h);
    let result=release(p,Tracked(s),Tracked(last),Tracked(&mut view),finish).unwrap();
    (result,Tracked(view))
}
}
