// Establish the raw pool invariant from allocation. No observation
// about the value returned on CAS failure is used by this client.
include!("strong_drop.rs");
include!("../src/commit.rs");
use vstd::raw_ptr::{allocate,ptr_mut_write};
use vstd::layout::layout_for_type_is_valid;
include!("../src/strong_steps.rs");
macro_rules! clone_decision {
    (fn retained($n:ident:usize)->Option<usize> $body:block $unused:item) => {
        verus! {
            fn retained($n:usize)->(out:Option<usize>)
                ensures out.is_some()==(0<$n<usize::MAX),
                    out.is_some() ==> out.unwrap()==$n+1,
            $body
        }
    };
}
strong_steps!(clone_decision);
macro_rules! clone_orders {
    ($retain:ident,$release:ident,$observe:ident,$read:ident) => {
        verus! {
            const RETAIN:Ordering=Ordering::$retain;
            const OBSERVE:Ordering=Ordering::$observe;
        }
    };
}
strong_orders!(clone_orders);

verus! {
fn create<T>(value:T)->(out:(*mut Allocation<T>,Tracked<Pool<T>>,Tracked<Share<T>>,Tracked<ViewSeen>))
    requires size_of::<Allocation<T>>()>0,
    ensures linked(out.0,&out.1@),owns(&out.1@,&out.2@),out.1@.n==1,
        out.1@.credit.resource().value().value==value,out.1@.seen.is_empty(),
        out.1@.count.get_timestamp(out.3@@)==Some(out.1@.last),
{
    layout_for_type_is_valid::<Allocation<T>>();
    let size=core::mem::size_of::<Allocation<T>>();
    let align=core::mem::align_of::<Allocation<T>>();
    let (raw,Tracked(region),Tracked(free))=allocate(size,align);
    let p=raw as *mut Allocation<T>;
    let tracked mut body=region.into_typed::<Allocation<T>>(raw.addr());
    let (allocation,Tracked(count),view,Ghost(base))=owner_init!(value,[permission,initial,time]);
    ptr_mut_write(p,Tracked(&mut body),allocation);
    proof {body.is_nonnull();}
    let tracked mut credit=Frac::new(body);
    let tracked owner=credit.split_to(unit());
    let tracked pool=Pool{credit,free,count,base,last:base,n:1,seen:Set::empty()};
    (p,Tracked(pool),Tracked(owner),view)
}

// A Relaxed load can be stale, but every timestamp accessible to
// this allocation while the root share is live still has owners.
fn snapshot<T>(header:&Allocation<T>,Tracked(s):Tracked<&Pool<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(seen:usize)
    requires s.count.loc()==header.owners.loc(), s.n>0,dense(s.count,s.base,s.last,s.n),
    ensures seen>0,final(vs)@.contains(old(vs)@),
{
    let (seen,_,Ghost(ld))=header.owners.load(OBSERVE,Tracked(vs),Tracked(&s.count));
    assert(s.count.hist().contains_timestamp(ld.timestamp));
    assert(s.base<=ld.timestamp<=s.last);
    assert(seen>0);
    seen
}

// Return the actual retry word without assuming it describes the
// counter history. Even a zero or saturated word mints no new share.
fn retain_observed<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Pool<T>>,
    Tracked(h):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,seen:usize)
    ->(out:Result<Option<Tracked<Share<T>>>,usize>)
    requires linked(p,old(s)),owns(old(s),h),
    ensures linked(p,final(s)),owns(final(s),h),final(s).free==old(s).free,
        final(s).credit.resource()==old(s).credit.resource(),final(s).seen==old(s).seen,
        final(vs)@.contains(old(vs)@),
        out.is_ok() && out.unwrap().is_some() ==> final(s).count.get_timestamp(final(vs)@).is_some()
            && final(s).count.get_timestamp(final(vs)@).unwrap()>=final(s).last,
        final(s).last==old(s).last+if out.is_ok() && out.unwrap().is_some() {1nat} else {0nat},
        forall|t:nat| t<=old(s).last ==> #[trigger] final(s).count.hist().get(t)==old(s).count.hist().get(t),
        match out {
            Ok(None)=>final(s).n==old(s).n && final(s).count==old(s).count &&
                (seen==usize::MAX || seen==0),
            Err(actual)=>final(s).n==old(s).n && final(s).count==old(s).count &&
                actual!=seen && 0<seen<usize::MAX,
            Ok(Some(new))=>seen==old(s).n && final(s).n==old(s).n+1 && owns(final(s),&new@),
        },
{
    proof {h.agree(&s.credit); ThreadView::contains_refl(vs@);}
    let header=wrap_owner(p).allocation(Tracked(h));
    let tracked rel=ReleaseViewSeen::new();
    let view=Tracked(&mut *vs);
    let fence=Tracked(rel);
    let permission=Tracked(&mut s.count);
    let mut previous=seen;
    let (Tracked(acq),Ghost(op))=clone_attempt!(header.owners,previous,[view,fence,permission],
        (reply,acquired,operation)=>reply,return Ok(None),return Err(previous),(acquired,operation));
    assert(previous==seen);
    proof {
        let c=Cut{before:old(s).count,after:s.count,start:old(vs)@,end:vs@,release:rel@,
            acquire:acq@,previous:seen,next:(seen+1) as usize,op};
        contiguous(c,s.base,s.last,s.n,retain_order());
        ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
        ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
        ThreadView::contains_strict_contains(op.store_message_view,op.load_message_view);
        assert forall|v:ThreadView| #[trigger] s.seen.contains(v) implies
            op.store_message_view.contains(v) by {
            ThreadView::contains_trans(op.store_message_view,op.load_message_view,v);
        }
        assert(seen<18446744073709551615);
        assert(s.n==seen);
        assert(s.credit.frac()+(seen as real)*unit()==1 as real);
        assert((seen as real) <= 18446744073709551614 as real);
        assert((0 as real)<unit());
        assert(unit() * (18446744073709551616 as real)==1 as real);
        let x=seen as real;
        let u=unit();
        assert(x*u <= (18446744073709551614 as real)*u) by(nonlinear_arith)
            requires x<=18446744073709551614 as real, u>0 as real;
        assert(unit()<s.credit.frac());
        assert(c.after.get_timestamp(c.end).is_some());
        assert(c.after.get_timestamp(c.end).unwrap()>=s.last+1);
        s.last=s.last+1;
        s.n=c.next;
    }
    let tracked fresh=s.credit.split_to(unit());
    proof {
        let before=old(s).n as real;
        let after=s.n as real;
        let u=unit();
        assert(after*u==before*u+u) by(nonlinear_arith) requires after==before+1 as real;
        assert(s.credit.frac()+u==old(s).credit.frac());
        assert(s.credit.frac()+after*u==1 as real);
        assert(s.count.loc()==s.credit.resource().value().owners.loc());
        assert(dense(s.count,s.base,s.last,s.n));
        assert(linked(p,&*s));
    }
    Ok(Some(Tracked(fresh)))
}

fn retain<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Pool<T>>,
    Tracked(h):Tracked<&Share<T>>,Tracked(vs):Tracked<&mut ViewSeen>,seen:usize)
    ->(out:Option<Tracked<Share<T>>>)
    requires linked(p,old(s)),owns(old(s),h),seen>0,
    ensures linked(p,final(s)),owns(final(s),h),final(s).free==old(s).free,
        final(s).credit.resource()==old(s).credit.resource(),final(s).seen==old(s).seen,
        final(vs)@.contains(old(vs)@),
        out.is_some() ==> final(s).count.get_timestamp(final(vs)@).is_some()
            && final(s).count.get_timestamp(final(vs)@).unwrap()>=final(s).last,
        final(s).last==old(s).last+if out.is_some() {1nat} else {0nat},
        forall|t:nat| t<=old(s).last ==> #[trigger] final(s).count.hist().get(t)==old(s).count.hist().get(t),
        match out {
            None=>final(s).n==old(s).n && final(s).count==old(s).count,
            Some(new)=>seen==old(s).n && final(s).n==old(s).n+1 && owns(final(s),&new@),
        },
{
    match retain_observed(p,Tracked(s),Tracked(h),Tracked(vs),seen) {
        Ok(out)=>out,
        Err(_)=>None,
    }
}
}

verus! {
// Keep a loan until the peer has gone away. The duration of the loan
// and the delay before the last callback returns are both unbounded.
spec fn plan(two:bool,delay:nat,callback:nat)->Suffix {
    Suffix {
        state:|i:nat|Remaining{
            live:if i==0 && two {set![0nat,1nat]}
                else if i<=delay+2 {set![0nat]} else {Set::empty()},
            loans:if i<=delay+1 {set![(0nat,0nat)]} else {Set::empty()},
            freed:i>delay+callback+3,
        },
        action:|i:nat|if i==0 && two {Change::Release(1)}
            else if i==delay+1 {Change::End(0,0)}
            else if i==delay+2 {Change::Release(0)}
            else if i==delay+callback+3 {Change::Finish}
            else {Change::Idle},
    }
}
proof fn scheduled(two:bool,delay:nat,callback:nat)
    ensures service(plan(two,delay,callback)),
{
    let r=plan(two,delay,callback);
    assert forall|i:nat| #[trigger] step(r,i) by {
        let a=(r.state)(i);
        let b=(r.state)(i+1);
        if i==0 && two {assert(b.live =~= a.live.remove(1nat));}
        if i==delay+1 {assert(b.loans =~= a.loans.remove((0nat,0nat)));}
        if i==delay+2 {assert(b.live =~= a.live.remove(0nat));}
    }
    assert forall|i:nat| #[trigger] fair(r,i) by {
        let x=(r.state)(i);
        assert((r.action)(delay+1)==Change::End(0,0));
        assert((r.action)(delay+2)==Change::Release(0));
        assert((r.action)(delay+callback+3)==Change::Finish);
        if i==0 && two {assert((r.action)(0)==Change::Release(1));}
        if i<=delay+1 {assert(x.loans.contains((0nat,0nat)));assert(!clean(x,0));}
    }
}

fn lifetime<T,R,F:FnOnce(T)->R>(v:T,finish:F,Ghost(delay):Ghost<nat>,Ghost(wait):Ghost<nat>)
    ->(out:R)
    requires size_of::<Allocation<T>>()>0,finish.requires((v,)),
    ensures finish.ensures((v,),out),
{
    let (p,Tracked(mut s),Tracked(owner),Tracked(mut view))=create(v);
    let copy=retain(p,Tracked(&mut s),Tracked(&owner),Tracked(&mut view),1);
    let tracked mut rights=Map::<nat,Share<T>>::tracked_empty();
    let tracked mut views=Map::<nat,ViewSeen>::tracked_empty();
    proof {
        owner.agree(&s.credit);
        rights.tracked_insert(0nat,owner);
        views.tracked_insert(0nat,view);
    }
    let count=match copy {
        Some(second)=>{
            let Tracked(h)=second;
            proof {
                rights.tracked_insert(1nat,h);
                views.tracked_insert(1nat,view);
            }
            2usize
        },
        None=>1usize,
    };
    let ghost r=plan(count==2,delay,wait);
    proof {
        scheduled(count==2,delay,wait);
        assert(rights.dom() =~= (r.state)(0).live);
        assert(rights.dom() =~= views.dom());
    }
    let (out,Tracked(observed))=drain(p,Tracked(s),Tracked(rights),Tracked(views),count,Ghost(r),finish);
    assert(views.dom().contains(0nat));
    assert(observed@.contains(view@));
    out
}
}

verus! {
fn use_ref<T>(v:&T)->(out:&T) ensures *out==*v,{v}

// Unlike the abstract loan in the schedule, this is a typed reference
// through the first share used after a possible peer release.
fn borrowed<T,R,F:FnOnce(T)->R>(v:T,finish:F,Tracked(peer):Tracked<ViewSeen>)->(out:R)
    requires size_of::<Allocation<T>>()>0,finish.requires((v,)),
    ensures finish.ensures((v,),out),
{
    let (p,Tracked(mut s),Tracked(owner),Tracked(mut view))=create(v);
    proof {owner.agree(&s.credit);}
    let loan=owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(&owner))]);
    let copy=retain(p,Tracked(&mut s),Tracked(&owner),Tracked(&mut view),1);
    let ghost success=copy.is_some();
    if let Some(other)=copy {
        let tracked mut published=peer;
        let Tracked(rest)=release(p,Tracked(s),other,Tracked(&mut published),|_unused:T| ()).unwrap_err();
        proof {s=rest;}
    }
    let current=use_ref(loan);
    assert(*current==v);
    assert(success ==> s.seen.contains(peer@));
    let result=release(p,Tracked(s),Tracked(owner),Tracked(&mut view),finish).unwrap();
    assert(success ==> view@.contains(peer@));
    result
}
}
