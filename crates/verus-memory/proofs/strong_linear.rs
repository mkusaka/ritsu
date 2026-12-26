// A payload credit is a linear right at one allocation. Reusing the
// numerical address or the count cannot revive a consumed right.
include!("strong.rs");
use vstd::atomic::PermissionUsize;
use vstd::simple_pptr::PointsTo;
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};

verus! {
type Header<T>=(PAtomicUsize,T);
type Handle<T>=GhostPointsTo<nat,PPtr<Header<T>>>;
tracked struct Owners<T> {
    tracked auth:GhostMapAuth<nat,PPtr<Header<T>>>,
    tracked count:PermissionUsize,
    tracked body:PointsTo<Header<T>>,
    ghost fresh:nat,
}

spec fn allocated<T>(s:&Owners<T>,p:PPtr<Header<T>>)->bool {
    &&& s.body.pptr()==p && s.body.is_init()
    &&& s.count.id()==s.body.value().0.id()
    &&& s.count.value()==s.auth@.dom().len()
    &&& s.count.value()>0
    &&& forall |i:nat|#[trigger] s.auth@.dom().contains(i) ==> i<s.fresh && s.auth@[i]==p
}
spec fn owns<T>(s:&Owners<T>,h:&Handle<T>)->bool {
    s.auth.id()==h.id() && h.value()==s.body.pptr()
}
fn allocate<T>(value:T)->(out:(PPtr<Header<T>>,Tracked<Owners<T>>,Tracked<Handle<T>>))
    ensures allocated(&out.1@,out.0),owns(&out.1@,&out.2@),
        out.1@.body.value().1==value,out.1@.count.value()==1,
{
    let (counter,Tracked(count))=PAtomicUsize::new(1);
    let (p,Tracked(body))=PPtr::new((counter,value));
    let tracked (mut auth,_)=GhostMapAuth::<nat,PPtr<Header<T>>>::new(Map::empty());
    let tracked h=auth.insert(0nat,p);
    proof {assert(auth@.dom() =~= set![0nat]);}
    let tracked s=Owners{auth,count,body,fresh:1};
    (p,Tracked(s),Tracked(h))
}

fn read<'a,T>(p:PPtr<Header<T>>,Tracked(s):Tracked<&'a Owners<T>>,Tracked(h):Tracked<&'a Handle<T>>)
    ->(out:&'a T)
    requires allocated(s,p),owns(s,h),
    ensures *out==s.body.value().1,s.auth@.dom().contains(h.key()),
{
    proof {h.agree(&s.auth);}
    &p.borrow(Tracked(&s.body)).1
}

fn try_clone<T>(p:PPtr<Header<T>>,Tracked(s):Tracked<&mut Owners<T>>,
    Tracked(h):Tracked<&Handle<T>>,snapshot:usize)->(out:Result<Option<Tracked<Handle<T>>>,usize>)
    requires allocated(old(s),p),owns(old(s),h),
    ensures allocated(final(s),p),owns(final(s),h),
        final(s).auth.id()==old(s).auth.id(),final(s).body==old(s).body,
        match out {
            Err(winner)=>winner==old(s).count.value() && winner!=snapshot
                && final(s).auth@==old(s).auth@,
            Ok(None)=>(snapshot==usize::MAX || snapshot==0) && final(s).auth@==old(s).auth@,
            Ok(Some(new))=>snapshot==old(s).count.value() && owns(final(s),&new@) && new@.key()!=h.key()
                && !old(s).auth@.dom().contains(new@.key())
                && final(s).auth@==old(s).auth@.insert(new@.key(),p)
                && final(s).count.value()==old(s).count.value()+1,
        },
{
    proof { h.agree(&s.auth); }
    let body=p.borrow(Tracked(&s.body));
    let permission=Tracked(&mut s.count);
    let attempt=retain_attempt!(snapshot,next,body.0.compare_exchange(permission,snapshot,next));
    let result=match attempt {Some(v)=>v,None=>return Ok(None)};
    match result {
        Err(actual)=>Err(actual),
        Ok(_)=>{
            let ghost key=s.fresh;
            proof { assert(!s.auth@.dom().contains(key)); }
            let tracked fresh=s.auth.insert(key,p);
            proof {
                s.fresh=key+1;
                assert(s.auth@.dom() =~= old(s).auth@.dom().insert(key));
                assert forall |i:nat| #[trigger] s.auth@.dom().contains(i) implies
                    i<s.fresh && s.auth@[i]==p by {
                    if i!=key { assert(old(s).auth@.dom().contains(i)); }
                }
            }
            Ok(Some(Tracked(fresh)))
        }
    }
}
}

verus! {
fn release<T>(p:PPtr<Header<T>>,Tracked(s):Tracked<Owners<T>>,Tracked(h):Tracked<Handle<T>>)
    ->(out:Result<T,Tracked<Owners<T>>>)
    requires allocated(&s,p),owns(&s,&h),
    ensures match out {
        Ok(v)=>s.count.value()==1 && s.auth@.dom()==set![h.key()] && v==s.body.value().1,
        Err(rest)=>allocated(&rest@,p) && rest@.auth.id()==s.auth.id() && rest@.body==s.body
            && rest@.count.value()+1==s.count.value()
            && rest@.auth@==s.auth@.remove(h.key()),
    },
{
    let tracked mut s=s;
    let ghost before=s.auth@;
    let ghost key=h.key();
    proof {
        h.agree(&s.auth);
        s.auth.delete_points_to(h);
        assert(s.auth@.dom() =~= before.dom().remove(key));
        assert forall |i:nat| #[trigger] s.auth@.dom().contains(i) implies
            i<s.fresh && s.auth@[i]==p by {
            assert(before.dom().contains(i));
        }
    }
    let cell=p.borrow(Tracked(&s.body));
    let previous=cell.0.fetch_sub(Tracked(&mut s.count),1);
    if owns_allocation(previous) {
        proof {
            assert(s.auth@.dom() =~= Set::<nat>::empty());
            assert(before.dom() =~= set![key]);
        }
        Ok(p.into_inner(Tracked(s.body)).1)
    } else {
        Err(Tracked(s))
    }
}

// Interleaved retain, losing stale clone, equal-count ABA, and a
// last drop by a different handle than the original allocation.
fn transferred<T>(value:T)->(out:T)
    ensures out==value,
{
    let (p,Tracked(mut s),Tracked(a))=allocate(value);
    let snapshot=p.borrow(Tracked(&s.body)).0.load(Tracked(&s.count));
    let Tracked(b)=try_clone(p,Tracked(&mut s),Tracked(&a),snapshot).unwrap().unwrap();
    let failed=try_clone(p,Tracked(&mut s),Tracked(&a),snapshot);
    assert(failed.is_err());
    let actual=failed.unwrap_err();
    let Tracked(c)=try_clone(p,Tracked(&mut s),Tracked(&a),actual).unwrap().unwrap();
    let Tracked(mut s)=match release(p,Tracked(s),Tracked(b)) {
        Err(rest)=>rest,Ok(v)=>{assert(false);return v;}
    };
    let Tracked(d)=try_clone(p,Tracked(&mut s),Tracked(&a),actual).unwrap().unwrap();
    let Tracked(s)=match release(p,Tracked(s),Tracked(a)) {
        Err(rest)=>rest,Ok(v)=>{assert(false);return v;}
    };
    let Tracked(s)=match release(p,Tracked(s),Tracked(c)) {
        Err(rest)=>rest,Ok(v)=>{assert(false);return v;}
    };
    let borrowed=read(p,Tracked(&s),Tracked(&d));
    assert(*borrowed==value);
    release(p,Tracked(s),Tracked(d)).unwrap()
}
}

verus! {
// The original handle stays borrowed while a stack of live clones
// grows and shrinks. Each stack entry owns a distinct linear token.
// At end of input drain all remaining clones before returning the body.
fn grouped<T>(value:T,trace:Vec<bool>)->(out:T)
    ensures out==value,
{
    let (p,Tracked(mut s),Tracked(root))=allocate(value);
    let tracked mut handles=Map::<usize,Handle<T>>::tracked_empty();
    let mut i=0usize;
    let mut count=1usize;
    while i<trace.len() || count>1
        invariant i<=trace.len(),count>0,allocated(&s,p),owns(&s,&root),
            s.count.value()==count,s.body.value().1==value,
            forall |k:usize| #[trigger] handles.dom().contains(k)==(1<=k<count),
            forall |k:usize| #![trigger handles[k]] 1<=k<count ==> owns(&s,&handles[k]),
        decreases trace.len()-i,count,
    {
        let copy=if i<trace.len() {
            let decision=trace[i];
            i+=1;
            decision
        } else {false};
        if copy && count<usize::MAX {
            let observed=p.borrow(Tracked(&s.body)).0.load(Tracked(&s.count));
            let Tracked(new)=try_clone(p,Tracked(&mut s),Tracked(&root),observed).unwrap().unwrap();
            proof {handles.tracked_insert(count,new);}
            count+=1;
        } else if !copy && count>1 {
            count-=1;
            let tracked last=handles.tracked_remove(count);
            match release(p,Tracked(s),Tracked(last)) {
                Err(v)=>{let Tracked(rest)=v;proof {s=rest;}}
                Ok(v)=>{assert(false);return v;}
            }
        }
    }
    release(p,Tracked(s),Tracked(root)).unwrap()
}
}
