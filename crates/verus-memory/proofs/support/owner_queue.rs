// Included inside the projected Strong module. The queue proof is in
// the parent module so its atomic permissions cannot be interchanged
// with the count permission.
verus! {
#[verifier::spinoff_prover]
fn queued_owner<T>(value:T,thief:bool,pinned:bool,abort:bool)->(out:(T,bool))
    requires size_of::<Allocation<T>>()>0,
    ensures out==(value,!pinned),
{
    let (p,Tracked(mut pool),credit)=first(value);
    let original=Counted{ptr:owner_pointer!(new p),ownership:credit};
    let peer=original.clone_once(Tracked(&mut pool)).unwrap();
    let (first,second,immediate)=super::same_word(original,peer,thief,pinned);
    let survivor=if abort {
        let (q,rights)=super::pool::<Counted<T>>();
        let ghost initial=rights@;
        let (recovered,batch)=super::rollback_and_dispose(q,rights,second,pinned);
        assert forall|i:int| 0<=i<7 implies #[trigger] batch@[i]==None by {
            assert(batch@[i]==super::occupied_value(&initial,i as u8));
        }
        recovered
    } else {second};
    assert(first.ptr.as_ptr()==survivor.ptr.as_ptr());
    proof {survivor.ownership.borrow().agree(&pool.credit);}
    let loan=survivor.deref();
    let Tracked(rest)=first.release(Tracked(pool),|_:T| ()).unwrap_err();
    assert(rest.count.value()==1);
    let retained=use_ref(loan);
    assert(*retained==value);
    let result=survivor.release(Tracked(rest),|v:T|->(x:T) ensures x==v, {v}).unwrap();
    (result,immediate)
}
}
