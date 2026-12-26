// The anchor lock serializes final drop and upgrade. Active owners each
// carry one anchor and payload credit. The slot holds the extra payload
// credit which keeps user destruction outside the lock.
include!("strong_linear.rs");
include!("../src/weak_steps.rs");

macro_rules! weak_checked {
    (fn detach_last<T>($s:ident:&mut Option<T>,$n:ident:usize)->Option<T> $body:block) => {
        verus! {
            fn detach_last<T>($s:&mut Option<T>,$n:usize)->(out:Option<T>)
                ensures if $n==1 {out==*old($s) && final($s).is_none()}
                    else {out.is_none() && *final($s)==*old($s)},
            $body
        }
    };
}
weak_steps!(weak_checked);

verus! {
struct Pair<T> {
    payload:PAtomicUsize,
    anchor:PAtomicUsize,
    slot:Option<T>,
}
tracked struct Rights {
    tracked payload:PermissionUsize,
    tracked anchor:PermissionUsize,
    ghost active:nat,
    ghost weak:nat,
}
spec fn balanced<T>(p:&Pair<T>,r:&Rights)->bool {
    &&& p.anchor.id()==r.anchor.id()
    &&& p.payload.id()==r.payload.id()
    &&& r.anchor.value()==r.active+r.weak
    &&& r.payload.value()==r.active+(if r.active>0 {1nat} else {0nat})
    &&& p.slot.is_some()==(r.active>0)
}

fn pair<T>(value:T)->(out:(Pair<T>,Tracked<Rights>))
    ensures balanced(&out.0,&out.1@),out.1@.active==1,out.1@.weak==0,
        out.0.slot==Some(value),
{
    let (payload,Tracked(credit))=PAtomicUsize::new(2);
    let (anchor,Tracked(root))=PAtomicUsize::new(1);
    let tracked r=Rights{payload:credit,anchor:root,active:1,weak:0};
    (Pair{payload,anchor,slot:Some(value)},Tracked(r))
}

fn weak_ref<T>(p:&Pair<T>,Tracked(r):Tracked<&mut Rights>)
    requires balanced(p,old(r)),0<old(r).anchor.value()<usize::MAX,
    ensures balanced(p,final(r)),final(r).active==old(r).active,final(r).weak==old(r).weak+1,
{
    let n=p.anchor.load(Tracked(&r.anchor));
    let next=retained(n).unwrap();
    let granted=p.anchor.compare_exchange(Tracked(&mut r.anchor),n,next);
    assert(granted==Ok::<usize,usize>(n));
    proof {r.weak=r.weak+1;}
}

fn clone_or_upgrade<T>(p:&Pair<T>,Tracked(r):Tracked<&mut Rights>,upgrade:bool)
    ->(success:bool)
    requires balanced(p,old(r)),
        if upgrade {old(r).weak>0} else {old(r).active>0},
        old(r).anchor.value()<usize::MAX,old(r).payload.value()<usize::MAX,
    ensures balanced(p,final(r)),success==(old(r).active>0),
        final(r).weak==old(r).weak,final(r).active==old(r).active+(if success {1nat} else {0nat}),
{
    if p.slot.is_none() {return false;}
    let n=p.payload.load(Tracked(&r.payload));
    let m=p.anchor.load(Tracked(&r.anchor));
    let next=retained(n).unwrap();
    let inc=retained(m).unwrap();
    let held=p.anchor.compare_exchange(Tracked(&mut r.anchor),m,inc);
    let granted=p.payload.compare_exchange(Tracked(&mut r.payload),n,next);
    assert(granted==Ok::<usize,usize>(n) && held==Ok::<usize,usize>(m));
    proof {r.active=r.active+1;}
    true
}

fn drop_weak<T>(p:&Pair<T>,Tracked(r):Tracked<&mut Rights>)->(free_anchor:bool)
    requires balanced(p,old(r)),old(r).weak>0,
    ensures balanced(p,final(r)),final(r).active==old(r).active,final(r).weak+1==old(r).weak,
        free_anchor==(final(r).weak==0 && final(r).active==0),
        free_anchor ==> p.slot.is_none(),
{
    let n=p.anchor.fetch_sub(Tracked(&mut r.anchor),1);
    proof {r.weak=(r.weak-1) as nat;}
    owns_allocation(n)
}

fn drop_owner<T>(p:&mut Pair<T>,Tracked(r):Tracked<&mut Rights>)
    ->(out:(Option<T>,bool))
    requires balanced(old(p),old(r)),old(r).active>0,
    ensures balanced(final(p),final(r)),final(r).active+1==old(r).active,
        final(r).weak==old(r).weak,
        out.0.is_some()==(final(r).active==0),
        out.0.is_some() ==> out.0==old(p).slot && final(p).slot.is_none(),
        out.0.is_none() ==> final(p).slot==old(p).slot,
        out.1==(final(r).active==0 && final(r).weak==0),
{
    let first=p.payload.fetch_sub(Tracked(&mut r.payload),1);
    let premature=owns_allocation(first);
    assert(!premature);
    proof {r.active=(r.active-1) as nat;}
    let count=p.payload.load(Tracked(&r.payload));
    let detached=detach_last(&mut p.slot,count);
    if detached.is_some() {
        let last=p.payload.fetch_sub(Tracked(&mut r.payload),1);
        let destroy=owns_allocation(last);
        assert(destroy);
    }
    let n=p.anchor.fetch_sub(Tracked(&mut r.anchor),1);
    (detached,owns_allocation(n))
}
}

verus! {
// The count read need not be immediately after the active decrement.
// Between it and the decrement a clone needs some other live owner.
// The same lock excludes another closing decrement or weak upgrade.
// A concurrent fast release leaves at least two physical credits.
proof fn concurrent_clones(active:nat,extra:nat,fast:nat,observed:usize)
    requires active>0,observed+fast==active+extra,extra>0 ==> active>1,
        fast>0 ==> observed>=2,
    ensures (observed==1)==(active==1),
{}

fn retained_weak<T>(value:T,n:usize)->(out:T)
    requires n<usize::MAX-3,
    ensures out==value,
{
    let (ptr,Tracked(permission))=PPtr::new(value);
    let (mut p,Tracked(mut r))=pair(ptr);
    weak_ref(&p,Tracked(&mut r));
    let mut i=0usize;
    while i<n
        invariant balanced(&p,&r),p.slot==Some(ptr),r.weak==1,r.active==i+1,
            i<=n,n<usize::MAX-3,
        decreases n-i,
    {
        let ok=clone_or_upgrade(&p,Tracked(&mut r),i%2==0);
        assert(ok);
        i+=1;
    }
    while i>0
        invariant balanced(&p,&r),p.slot==Some(ptr),r.weak==1,r.active==i+1,
        decreases i,
    {
        let (released,closed)=drop_owner(&mut p,Tracked(&mut r));
        assert(!closed && released.is_none());
        i-=1;
    }
    let (last,closed)=drop_owner(&mut p,Tracked(&mut r));
    assert(!closed && last==Some(ptr) && p.slot.is_none());
    let payload=last.unwrap().into_inner(Tracked(permission));
    let revived=clone_or_upgrade(&p,Tracked(&mut r),true);
    assert(!revived);
    let freed=drop_weak(&p,Tracked(&mut r));
    assert(freed);
    payload
}
}

include!("../src/anchor_steps.rs");
macro_rules! check_anchor {
    (fn shared_release($n:ident:usize)->Option<usize> $body:block) => {
        verus! {
            fn shared_release($n:usize)->(out:Option<usize>)
                ensures out.is_some()==($n>2),
                    out.is_some() ==> out.unwrap()+1==$n && out.unwrap()>=2,
            $body
        }
    };
}
anchor_steps!(check_anchor);

verus! {
// A stale snapshot cannot consume the owner's credit. The count cut
// that does succeed must leave at least one other active owner.
fn fast_drop<T>(p:&Pair<T>,Tracked(r):Tracked<&mut Rights>,seen:usize)->(done:bool)
    requires balanced(p,old(r)),old(r).active>0,
    ensures balanced(p,final(r)),final(r).weak==old(r).weak,
        done ==> final(r).active+1==old(r).active && final(r).active>0,
        !done ==> final(r).active==old(r).active,
        done==(seen==old(r).payload.value() && seen>2),
{
    if let Some(next)=shared_release(seen) {
        if p.payload.compare_exchange(Tracked(&mut r.payload),seen,next).is_ok() {
            let other=p.anchor.fetch_sub(Tracked(&mut r.anchor),1);
            let free=owns_allocation(other);
            assert(!free);
            proof {r.active=(r.active-1) as nat;}
            return true;
        }
    }
    false
}
}

use vstd::cell::pcell::PCell;
verus! {
fn nonfinal<T>(p:PPtr<Header<T>>,s:Tracked<Owners<T>>,h:Tracked<Handle<T>>)
    ->(out:Tracked<Owners<T>>)
    requires allocated(&s@,p),owns(&s@,&h@),s@.count.value()>1,
    ensures allocated(&out@,p),out@.body==s@.body,out@.auth.id()==s@.auth.id(),
        out@.count.value()+1==s@.count.value(),out@.auth@==s@.auth@.remove(h@.key()),
{
    match release(p,s,h) {
        Err(rest)=>rest,
        Ok(_)=>{assert(false);unreached()}
    }
}

// The mutex provides exclusive access to the anchor's PCell permission.
// Its stored handle is the only remaining right after the final active
// debit. The weak observer retains the anchor but not the payload.
fn physical_weak<T>(value:T)->(out:T)
    ensures out==value,
{
    let (p,Tracked(mut owners),active)=allocate(value);
    let saved=try_clone(p,Tracked(&mut owners),Tracked(active.borrow()),1).unwrap().unwrap();
    let (slot,Tracked(mut permission))=PCell::new(Some((p,saved)));
    let (anchor,Tracked(mut roots),root)=allocate(slot);
    let weak=try_clone(anchor,Tracked(&mut roots),Tracked(root.borrow()),1).unwrap().unwrap();
    // Reserve the anchor first, then borrow the stored payload handle
    // under the lock to upgrade. The new owner may outlive the original.
    let upgraded=try_clone(anchor,Tracked(&mut roots),Tracked(weak.borrow()),2).unwrap().unwrap();
    let access=read(anchor,Tracked(&roots),Tracked(weak.borrow()));
    let stored=access.borrow(Tracked(&permission)).as_ref().unwrap();
    let upgraded_owner=try_clone(stored.0,Tracked(&mut owners),Tracked(stored.1.borrow()),2)
        .unwrap().unwrap();
    let dropped=fast_linear(p,Tracked(&mut owners),active,3);
    assert(dropped.is_none());
    let Tracked(roots)=nonfinal(anchor,Tracked(roots),root);
    let root=upgraded;
    let held=fast_linear(p,Tracked(&mut owners),upgraded_owner,3).unwrap();
    let Tracked(owners)=nonfinal(p,Tracked(owners),held);
    let cell=read(anchor,Tracked(&roots),Tracked(root.borrow()));
    let current=cell.borrow(Tracked(&permission)).as_ref().unwrap();
    let count=current.0.borrow(Tracked(&owners.body)).0.load(Tracked(&owners.count));
    let last=detach_last(cell.borrow_mut(Tracked(&mut permission)),count);
    let closed=cell.borrow(Tracked(&permission));
    assert(closed.is_none());
    let (payload,credit)=last.unwrap();
    let result=release(payload,Tracked(owners),credit).unwrap();
    let Tracked(roots)=nonfinal(anchor,Tracked(roots),root);
    let expired=read(anchor,Tracked(&roots),Tracked(weak.borrow()));
    let denied=expired.borrow(Tracked(&permission));
    assert(denied.is_none());
    let empty=release(anchor,Tracked(roots),weak).unwrap();
    let remaining=empty.into_inner(Tracked(permission));
    assert(remaining.is_none());
    result
}
}

verus! {
// A successful fast release consumes the token at the CAS. A failed
// one returns precisely the same handle for a serialized release.
fn fast_linear<T>(p:PPtr<Header<T>>,Tracked(s):Tracked<&mut Owners<T>>,
    h:Tracked<Handle<T>>,seen:usize)->(out:Option<Tracked<Handle<T>>>)
    requires allocated(old(s),p),owns(old(s),&h@),
    ensures allocated(final(s),p),final(s).body==old(s).body,
        final(s).auth.id()==old(s).auth.id(),
        out.is_none()==(seen==old(s).count.value() && seen>2),
        match out {
            None=>final(s).auth@==old(s).auth@.remove(h@.key()) &&
                final(s).count.value()+1==old(s).count.value() && final(s).count.value()>=2,
            Some(original)=>original==h && final(s).auth@==old(s).auth@,
        },
{
    let body=p.borrow(Tracked(&s.body));
    if let Some(next)=shared_release(seen) {
        if body.0.compare_exchange(Tracked(&mut s.count),seen,next).is_ok() {
            let Tracked(right)=h;
            proof {
                right.agree(&s.auth);
                s.auth.delete_points_to(right);
                assert(s.auth@.dom() =~= old(s).auth@.dom().remove(h@.key()));
                assert forall|i:nat| #[trigger] s.auth@.dom().contains(i) implies
                    i<s.fresh && s.auth@[i]==p by {
                    assert(old(s).auth@.dom().contains(i));
                }
            }
            return None;
        }
    }
    Some(h)
}
}
