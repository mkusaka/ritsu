// Couple every logical owner to the allocation and its precise provenance.
// A reused address, even with an equal reference count, grants no credit.
include!("strong_raw.rs");
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};

verus! {
type Right<T>=GhostPointsTo<nat,*mut Allocation<T>>;
tracked struct Bound<T> {
    tracked auth:GhostMapAuth<nat,*mut Allocation<T>>,
    tracked physical:Physical<T>,
    ghost fresh:nat,
}
spec fn valid<T>(s:&Bound<T>,p:*mut Allocation<T>)->bool {
    &&& backing(p,&s.physical)
    &&& s.physical.count.value()==s.auth@.dom().len()
    &&& forall |i:nat| #[trigger] s.auth@.dom().contains(i) ==> i<s.fresh && s.auth@[i]==p
}
spec fn entitled<T>(s:&Bound<T>,h:&Right<T>)->bool {
    s.auth.id()==h.id() && h.value()==s.physical.body.ptr()
}
fn create<T>(value:T)->(out:(*mut Allocation<T>,Tracked<Bound<T>>,Tracked<Right<T>>))
    requires size_of::<Allocation<T>>()>0,
    ensures valid(&out.1@,out.0),entitled(&out.1@,&out.2@),
        out.1@.physical.body.value().value==value,out.1@.physical.count.value()==1,
{
    let (p,Tracked(physical))=new_raw(value);
    let tracked (mut auth,_)=GhostMapAuth::<nat,*mut Allocation<T>>::new(Map::empty());
    let tracked h=auth.insert(0nat,p);
    proof {assert(auth@.dom() =~= set![0nat]);}
    (p,Tracked(Bound{auth,physical,fresh:1}),Tracked(h))
}

fn borrow<'a,T>(p:*mut Allocation<T>,Tracked(s):Tracked<&'a Bound<T>>,Tracked(h):Tracked<&'a Right<T>>)
    ->(out:&'a T)
    requires valid(s,p),entitled(s,h),
    ensures *out==s.physical.body.value().value,s.auth@.dom().contains(h.key()),
{
    proof {h.agree(&s.auth);}
    view_raw(p,Tracked(&s.physical))
}

fn copy<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Bound<T>>,
    Tracked(h):Tracked<&Right<T>>,seen:usize)->(out:Result<Option<Tracked<Right<T>>>,usize>)
    requires valid(old(s),p),entitled(old(s),h),
    ensures valid(final(s),p),entitled(final(s),h),
        final(s).auth.id()==old(s).auth.id(),final(s).physical.body==old(s).physical.body,
        final(s).physical.free==old(s).physical.free,
        match out {
            Err(winner)=>winner==old(s).physical.count.value() && winner!=seen
                && final(s).auth@==old(s).auth@,
            Ok(None)=>(seen==usize::MAX || seen==0) && final(s).auth@==old(s).auth@,
            Ok(Some(new))=>seen==old(s).physical.count.value() && entitled(final(s),&new@)
                && new@.key()!=h.key() && !old(s).auth@.dom().contains(new@.key())
                && final(s).auth@==old(s).auth@.insert(new@.key(),p)
                && final(s).physical.count.value()==old(s).physical.count.value()+1,
        },
{
    proof {h.agree(&s.auth);}
    match retain_raw(p,Tracked(&mut s.physical),seen) {
        None=>Ok(None),
        Some(Err(actual))=>Err(actual),
        Some(Ok(_))=>{
            let ghost key=s.fresh;
            proof {assert(!s.auth@.dom().contains(key));}
            let tracked fresh=s.auth.insert(key,p);
            proof {
                s.fresh=key+1;
                assert(s.auth@.dom() =~= old(s).auth@.dom().insert(key));
                assert forall |i:nat| #[trigger] s.auth@.dom().contains(i) implies
                    i<s.fresh && s.auth@[i]==p by {
                    if i!=key {assert(old(s).auth@.dom().contains(i));}
                }
            }
            Ok(Some(Tracked(fresh)))
        }
    }
}

fn consume<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,Tracked(s):Tracked<Bound<T>>,
    Tracked(h):Tracked<Right<T>>,finish:F)->(out:Result<R,Tracked<Bound<T>>>)
    requires valid(&s,p),entitled(&s,&h),finish.requires((s.physical.body.value().value,)),
    ensures match out {
        Ok(v)=>s.auth@.dom()==set![h.key()] && finish.ensures((s.physical.body.value().value,),v),
        Err(rest)=>valid(&rest@,p) && rest@.auth.id()==s.auth.id()
            && rest@.physical.body==s.physical.body && rest@.physical.free==s.physical.free
            && rest@.physical.count.value()+1==s.physical.count.value()
            && rest@.auth@==s.auth@.remove(h.key()),
    },
{
    let tracked Bound{mut auth,physical,fresh}=s;
    let ghost before=auth@;
    let ghost key=h.key();
    proof {
        h.agree(&auth);
        auth.delete_points_to(h);
        assert(auth@.dom() =~= before.dom().remove(key));
        assert forall |i:nat| #[trigger] auth@.dom().contains(i) implies
            i<fresh && auth@[i]==p by {assert(before.dom().contains(i));}
    }
    match release_raw(p,Tracked(physical),finish) {
        Ok(v)=>{
            proof {
                assert(auth@.dom() =~= Set::<nat>::empty());
                assert(before.dom() =~= set![key]);
            }
            Ok(v)
        }
        Err(r)=>{let Tracked(rest)=r; Err(Tracked(Bound{auth,physical:rest,fresh}))},
    }
}
}

verus! {
// A history can select any live handle and any previously observed count.
// Ignore unavailable selectors. Keep the last owner for the final callback.
// Swap-remove makes the next selector independent of the previous issuer.
fn history<T,R,F:FnOnce(T)->R>(value:T,steps:Vec<(bool,usize,usize)>,finish:F)->(out:R)
    requires size_of::<Allocation<T>>()>0,finish.requires((value,)),
    ensures finish.ensures((value,),out),
{
    let (p,Tracked(mut s),Tracked(initial))=create(value);
    let tracked mut handles=Map::<usize,Right<T>>::tracked_empty();
    proof {handles.tracked_insert(0usize,initial);}
    let ghost dealloc=s.physical.free;
    let mut count=1usize;
    let mut i=0usize;
    while i<steps.len() || count>1
        invariant i<=steps.len(),count>0,valid(&s,p),
            s.physical.free==dealloc,
            s.physical.count.value()==count,s.physical.body.value().value==value,
            forall |k:usize| #[trigger] handles.dom().contains(k)==(k<count),
            forall |k:usize| #![trigger handles[k]] k<count ==> entitled(&s,&handles[k]),
        decreases steps.len()-i,count,
    {
        let (clone,k,seen)=if i<steps.len() {
            let step=steps[i];
            i+=1;
            step
        } else {(false,0usize,0usize)};
        if k<count {
            let tracked right=handles.tracked_remove(k);
            let read=borrow(p,Tracked(&s),Tracked(&right));
            assert(*read==value);
            if clone {
                let result=copy(p,Tracked(&mut s),Tracked(&right),seen);
                proof {handles.tracked_insert(k,right);}
                if let Ok(Some(h))=result {
                    let Tracked(new)=h;
                    proof {handles.tracked_insert(count,new);}
                    count+=1;
                }
            } else if count>1 {
                let Tracked(rest)=consume(p,Tracked(s),Tracked(right),|_:T| ()).unwrap_err();
                proof {s=rest;}
                count-=1;
                if k<count {
                    proof {
                        let tracked moved=handles.tracked_remove(count);
                        handles.tracked_insert(k,moved);
                    }
                }
            } else {
                proof {handles.tracked_insert(k,right);}
            }
        }
    }
    let tracked last=handles.tracked_remove(0usize);
    consume(p,Tracked(s),Tracked(last),finish).unwrap()
}
}
