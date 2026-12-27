// Two registered retirement listeners and a final zero-slot report.
// A true callback result represents a contained panic.
include!("retirement_wait.rs");

verus! {
fn deliver_pair<T,W,F:Fn(W,usize)->bool>(slots:&[Option<T>],a:W,b:W,invoke:F)
    ->(out:(bool,bool))
    requires forall|i:int|0<=i<slots.len() ==> (#[trigger] slots@[i]).is_none(),
        forall|w:W| #[trigger] invoke.requires((w,0usize)),
    ensures invoke.ensures((a,0usize),out.0),invoke.ensures((b,0usize),out.1),
{
    let mut head=None;
    let mut q=BTreeMap::<u128,Option<PPtr<W>>>::new();
    let mut next=0u128;
    let (first,Tracked(pa))=PPtr::new(a);
    let (second,Tracked(pb))=PPtr::new(b);
    assert(fresh(members(head,q@),next));
    let mut x=enroll_monitor(&mut head,&mut q,&mut next);
    let mut y=enroll_monitor(&mut head,&mut q,&mut next);
    let prior=refresh_event(&mut head,&mut q,&mut x,Some(first));
    assert(prior.is_ok());
    let other=refresh_event(&mut head,&mut q,&mut y,Some(second));
    assert(other.is_ok());
    assert(members(head,q@) =~= Map::<u128,Option<PPtr<W>>>::empty()
        .insert(x,Some(first)).insert(y,Some(second)));
    let status=outstanding(slots);
    assert(status==0);
    let skip=empty_event(&head,&q);
    assert(!skip);
    let (mut h,mut t)=detach_event(&mut head,&mut q);
    let (id,p)=select_event(&mut h,&mut t).unwrap();
    assert(id==x);
    let failed=invoke(p.unwrap().into_inner(Tracked(pa)),status);
    // A listener dropped after detach cannot withdraw the second call.
    let stale=cancel_event(&mut head,&mut q,y);
    assert(stale.is_none());
    let retry=pending_report(status,y);
    assert(retry.is_none());
    if cfg!(stop_on_fault_control) && failed {
        return (failed,false);
    }
    let (key,r)=select_event(&mut h,&mut t).unwrap();
    assert(key==y);
    let fault=invoke(r.unwrap().into_inner(Tracked(pb)),status);
    assert(members(h,t@) =~= Map::<u128,Option<PPtr<W>>>::empty());
    let exhausted=empty_event(&h,&t);
    assert(exhausted);
    (failed,fault)
}
}
