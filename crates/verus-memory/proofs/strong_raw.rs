// The raw allocation boundary is modeled by typed pointer permissions.
// NonNull uses vstd's specified round trip. Box conversion is still trusted.
include!("strong.rs");
include!("../src/strong_layout.rs");
use vstd::atomic::{PAtomicUsize as AtomicUsize,PermissionUsize};
use vstd::raw_ptr::{allocate,deallocate,ptr_mut_read,ptr_mut_write,ptr_ref,PointsTo,Dealloc};
use vstd::layout::{size_of,align_of,layout_for_type_is_valid};
macro_rules! checked_allocation {
    ($allocation:item)=>{verus! {$allocation}};
}
strong_layout!(checked_allocation);

verus! {
tracked struct Physical<T> {
    tracked body:PointsTo<Allocation<T>>,
    tracked free:Dealloc,
    tracked count:PermissionUsize,
}
spec fn associated<T>(p:*mut Allocation<T>,s:&Physical<T>)->bool {
    &&& s.body.ptr()==p && s.body.is_init()
    &&& p.addr()!=0
    &&& s.free.addr()==p.addr()
    &&& s.free.provenance()==p@.provenance
    &&& s.free.size()==size_of::<Allocation<T>>()
    &&& s.free.align()==align_of::<Allocation<T>>()
    &&& s.count.id()==s.body.value().owners.id()
}
spec fn backing<T>(p:*mut Allocation<T>,s:&Physical<T>)->bool {
    associated(p,s) && s.count.value()>0
}

fn new_raw<T>(value:T)->(out:(*mut Allocation<T>,Tracked<Physical<T>>))
    requires size_of::<Allocation<T>>()>0,
    ensures backing(out.0,&out.1@),out.1@.body.value().value==value,out.1@.count.value()==1,
{
    layout_for_type_is_valid::<Allocation<T>>();
    let size=core::mem::size_of::<Allocation<T>>();
    let align=core::mem::align_of::<Allocation<T>>();
    let (raw,Tracked(region),Tracked(free))=allocate(size,align);
    let p=raw as *mut Allocation<T>;
    let tracked mut body=region.into_typed::<Allocation<T>>(raw.addr());
    let (allocation,Tracked(count))=owner_init!(value,[permission]);
    ptr_mut_write(p,Tracked(&mut body),allocation);
    proof {body.is_nonnull();}
    let owner=wrap_owner(p);
    (owner.as_ptr(),Tracked(Physical{body,free,count}))
}

fn view_raw<'a,T>(p:*mut Allocation<T>,Tracked(s):Tracked<&'a Physical<T>>)->(out:&'a T)
    requires backing(p,s),
    ensures *out==s.body.value().value,
{
    owner_value!(wrap_owner(p),[verus_exec_expr!(Tracked(&s.body))])
}

fn retain_raw<T>(p:*mut Allocation<T>,Tracked(s):Tracked<&mut Physical<T>>,seen:usize)
    ->(out:Option<Result<usize,usize>>)
    requires backing(p,old(s)),
    ensures backing(p,final(s)),final(s).body==old(s).body,final(s).free==old(s).free,
        match out {
            None=>(seen==0 || seen==usize::MAX) && final(s).count.value()==old(s).count.value(),
            Some(Err(actual))=>actual!=seen && actual==old(s).count.value()
                && final(s).count.value()==actual,
            Some(Ok(n))=>n==seen && n==old(s).count.value() && final(s).count.value()==n+1,
        },
{
    let header=ptr_ref(p as *const Allocation<T>,Tracked(&s.body));
    let permission=Tracked(&mut s.count);
    owner_cas!(retain header.owners,seen,[permission])
}
}

verus! {
// The callback borrows the allocation's deallocator token. This order
// rules out reclaiming the storage first and then invoking user code.
fn invoke<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,value:T,finish:F,Tracked(free):Tracked<&Dealloc>)
    ->(result:R)
    requires free.addr()==p.addr(),free.provenance()==p@.provenance,
        finish.requires((value,)),
    ensures finish.ensures((value,),result),
{
    finish(value)
}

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
    fn allocation<'a>(&self,Tracked(body):Tracked<&'a PointsTo<Allocation<T>>>)->(out:&'a Allocation<T>)
        requires body.ptr()==self.ptr.as_ptr(),body.is_init(),
        ensures *out==body.value(),
    {
        ptr_ref(self.as_ptr() as *const Allocation<T>,Tracked(body))
    }
}

// The finalizer receives the payload before deallocation. Non-final
// callers retain the exact live allocation and its deallocator token.
fn release_raw<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,Tracked(s):Tracked<Physical<T>>,finish:F)
    ->(out:Result<R,Tracked<Physical<T>>>)
    requires backing(p,&s),finish.requires((s.body.value().value,)),
    ensures match out {
        Ok(v)=>s.count.value()==1 && finish.ensures((s.body.value().value,),v),
        Err(rest)=>backing(p,&rest@) && rest@.count.value()+1==s.count.value()
            && rest@.body==s.body && rest@.free==s.free,
    },
{
    let tracked mut s=s;
    release_owner!(wrap_owner(p),p,[verus_exec_expr!(Tracked(&s.body))],
        [verus_exec_expr!(Tracked(&mut s.count))],previous=>previous,
        verus_exec_expr!({
            assert(s.count.value()==0);
            Ok(finalize_raw(p,Tracked(s),finish))
        }),verus_exec_expr!(Err(Tracked(s))))
}

fn finalize_raw<T,R,F:FnOnce(T)->R>(p:*mut Allocation<T>,Tracked(s):Tracked<Physical<T>>,finish:F)
    ->(out:R)
    requires associated(p,&s),s.count.value()==0,finish.requires((s.body.value().value,)),
    ensures finish.ensures((s.body.value().value,),out),
{
    let tracked mut s=s;
    let allocation=ptr_mut_read(p,Tracked(&mut s.body));
    let result=invoke(p,allocation.value,finish,Tracked(&s.free));
    let size=core::mem::size_of::<Allocation<T>>();
    let align=core::mem::align_of::<Allocation<T>>();
    let tracked bytes=s.body.into_raw();
    deallocate(p as *mut u8,size,align,Tracked(bytes),Tracked(s.free));
    result
}
}

verus! {
fn raw_transfer<T,R,F:FnOnce(T)->R>(value:T,finish:F)->(out:R)
    requires size_of::<Allocation<T>>()>0,finish.requires((value,)),
    ensures finish.ensures((value,),out),
{
    let (ptr,Tracked(mut s))=new_raw(value);
    let retained=retain_raw(ptr,Tracked(&mut s),1).unwrap();
    assert(retained==Ok::<usize,usize>(1));
    let stale=retain_raw(ptr,Tracked(&mut s),1).unwrap();
    assert(stale==Err::<usize,usize>(2));
    let Tracked(rest)=release_raw(ptr,Tracked(s),|_:T| ()).unwrap_err();
    let shared=view_raw(ptr,Tracked(&rest));
    assert(*shared==value);
    release_raw(ptr,Tracked(rest),finish).unwrap()
}
}
