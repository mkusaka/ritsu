// A positive fraction of the initialized pointer permission belongs to
// each handle. A payload borrow therefore does not borrow the count.
include!("strong_raw.rs");
include!("../src/commit.rs");
use vstd::resource::frac_opt::Frac;

verus! {
type Share<T>=Frac<PointsTo<Allocation<T>>>;
tracked struct Pool<T> {
    tracked credit:Share<T>,
    tracked count:PermissionUsize,
    tracked free:Dealloc,
}
// Keep fractional-credit equations linear even in the combined queue root.
#[verifier::inline]
spec fn unit()->real { (1 as real)/(18446744073709551616 as real) }
spec fn linked<T>(p:*mut Allocation<T>,s:&Pool<T>)->bool {
    let body=s.credit.resource();
    &&& body.ptr()==p && body.is_init() && p.addr()!=0
    &&& s.free.addr()==p.addr() && s.free.provenance()==p@.provenance
    &&& s.free.size()==size_of::<Allocation<T>>() && s.free.align()==align_of::<Allocation<T>>()
    &&& s.count.id()==body.value().owners.id()
    &&& s.count.value()>0
    &&& s.credit.frac()+(s.count.value() as real)*unit()==1 as real
}
spec fn owns<T>(s:&Pool<T>,h:&Share<T>)->bool {
    h.id()==s.credit.id() && h.frac()==unit()
}
fn first<T>(v:T)->(out:(*mut Allocation<T>,Tracked<Pool<T>>,Tracked<Share<T>>))
    requires size_of::<Allocation<T>>()>0,
    ensures linked(out.0,&out.1@),owns(&out.1@,&out.2@),
        out.1@.credit.resource().value().value==v,out.1@.count.value()==1,
{
    let (p,Tracked(s))=new_raw(v);
    let tracked mut credit=Frac::new(s.body);
    let tracked h=credit.split_to(unit());
    (p,Tracked(Pool{credit,count:s.count,free:s.free}),Tracked(h))
}

fn independent<'a,T>(p:*mut Allocation<T>,Tracked(h):Tracked<&'a Share<T>>)->(out:&'a T)
    requires h.resource().is_init(),h.resource().ptr()==p,
    ensures *out==h.resource().value().value,
{
    proof {h.borrow().is_nonnull();}
    owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(h.borrow()))])
}

fn clone_share<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Pool<T>>,
    Tracked(h):Tracked<&Share<T>>,seen:usize)->(out:Result<Option<Tracked<Share<T>>>,usize>)
    requires linked(p,old(s)),owns(old(s),h),
    ensures linked(p,final(s)),owns(final(s),h),
        final(s).credit.resource()==old(s).credit.resource(),
        final(s).free==old(s).free,
        match out {
            Err(winner)=>winner==old(s).count.value() && winner!=seen
                && final(s).count.value()==winner,
            Ok(None)=>(seen==usize::MAX || seen==0) && final(s).count.value()==old(s).count.value(),
            Ok(Some(new))=>seen==old(s).count.value() && owns(final(s),&new@)
                && final(s).count.value()==old(s).count.value()+1,
        },
{
    proof {h.agree(&s.credit);}
    let header=wrap_owner(p).allocation(Tracked(h.borrow()));
    let permission=Tracked(&mut s.count);
    let mut previous=seen;
    clone_attempt!(header.owners,previous,[permission],reply=>reply,
        return Ok(None),return Err(previous),());
    assert(previous==seen);
    assert(seen<18446744073709551615);
    let tracked fresh=s.credit.split_to(unit());
    Ok(Some(Tracked(fresh)))
}
}

verus! {
fn release_share<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,Tracked(s):Tracked<Pool<T>>,
    Tracked(h):Tracked<Share<T>>,finish:F)->(out:Result<R,Tracked<Pool<T>>>)
    requires linked(p,&s),owns(&s,&h),finish.requires((s.credit.resource().value().value,)),
    ensures match out {
        Ok(v)=>s.count.value()==1 && finish.ensures((s.credit.resource().value().value,),v),
        Err(rest)=>linked(p,&rest@) && rest@.credit.id()==s.credit.id()
            && rest@.credit.resource()==s.credit.resource() && rest@.free==s.free
            && rest@.count.value()+1==s.count.value(),
    },
{
    let tracked mut s=s;
    proof {h.agree(&s.credit);}
    release_owner!(wrap_owner(p),p,[verus_exec_expr!(Tracked(h.borrow()))],
        [verus_exec_expr!(Tracked(&mut s.count))],previous=>verus_exec_expr!({
            proof {s.credit.combine(h);}
            previous
        }),verus_exec_expr!({
            assert(s.credit.frac()==1 as real);
            let tracked (body,_)=s.credit.take_resource();
            let tracked raw=Physical{body,count:s.count,free:s.free};
            Ok(finalize_raw(p,Tracked(raw),finish))
        }),verus_exec_expr!(Err(Tracked(s))))
}

struct Counted<T> {
    ptr:core::ptr::NonNull<Allocation<T>>,
    ownership:Tracked<Share<T>>,
}

fn counted_clone<T>(source:&Counted<T>,Tracked(s):Tracked<&mut Pool<T>>,seen:usize)
    ->(out:Result<Option<Counted<T>>,usize>)
    requires linked(source.ptr.as_ptr(),old(s)),owns(old(s),&source.ownership@),
    ensures linked(source.ptr.as_ptr(),final(s)),owns(final(s),&source.ownership@),
        final(s).credit.resource()==old(s).credit.resource(),final(s).free==old(s).free,
        match out {
            Err(winner)=>winner==old(s).count.value() && winner!=seen
                && final(s).count.value()==winner,
            Ok(None)=>(seen==usize::MAX || seen==0) && final(s).count.value()==old(s).count.value(),
            Ok(Some(new))=>seen==old(s).count.value() && owns(final(s),&new.ownership@)
                && new.ptr.as_ptr()==source.ptr.as_ptr()
                && final(s).count.value()==old(s).count.value()+1,
        },
{
    let p=owner_pointer!(raw source.ptr);
    match clone_share(p,Tracked(&mut *s),Tracked(source.ownership.borrow()),seen) {
        Ok(Some(fresh))=>Ok(Some(cloned_owner!(Counted,source,fresh))),
        Ok(None)=>Ok(None),
        Err(actual)=>Err(actual),
    }
}

fn use_ref<T>(r:&T)->(out:&T)
    ensures *out==*r,
{ r }

// The reference remains live across arbitrary clone attempts and
// successful releases by another owner. Only its holder can end the loan.
fn overlap<T,R,F:FnOnce(T)->R>(v:T,trace:Vec<usize>,finish:F)->(out:R)
    requires size_of::<Allocation<T>>()>0,finish.requires((v,)),
    ensures finish.ensures((v,),out),
{
    let (p,Tracked(mut s),initial)=first(v);
    let owner=Counted{ptr:owner_pointer!(new p),ownership:initial};
    let other=counted_clone(&owner,Tracked(&mut s),1).unwrap().unwrap();
    let cloned=owner_pointer!(raw other.ptr);
    assert(cloned==p);
    let Tracked(a)=owner.ownership;
    let Tracked(b)=other.ownership;
    proof {a.agree(&s.credit);}
    let borrowed=independent(p,Tracked(&a));
    let mut i=0usize;
    while i<trace.len()
        invariant i<=trace.len(),cloned==p,linked(p,&s),s.count.value()==2,
            owns(&s,&a),owns(&s,&b),s.credit.resource().value().value==v,*borrowed==v,
        decreases trace.len()-i,
    {
        let attempt=clone_share(cloned,Tracked(&mut s),Tracked(&b),trace[i]);
        if let Ok(Some(handle))=attempt {
            let Tracked(rest)=release_share(p,Tracked(s),handle,|_:T| ()).unwrap_err();
            proof {s=rest;}
        }
        i+=1;
    }
    let Tracked(last)=release_share(cloned,Tracked(s),Tracked(b),|_:T| ()).unwrap_err();
    let still_live=use_ref(borrowed);
    assert(*still_live==v);
    release_share(p,Tracked(last),Tracked(a),finish).unwrap()
}
}
