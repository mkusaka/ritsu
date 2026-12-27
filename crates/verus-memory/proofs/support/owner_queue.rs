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

verus! {
#[verifier::spinoff_prover]
fn rollback_pair<T>(owner:Counted<T>,anchor:Counted<Slot<T>>,pinned:bool)
    ->(out:(Counted<T>,Counted<Slot<T>>))
    ensures out==(owner,anchor),
{
    let (queue,rights)=super::pool::<(Counted<T>,Counted<Slot<T>>)>();
    let ghost initial=rights@;
    let (returned,batch)=super::rollback_and_dispose(queue,rights,(owner,anchor),pinned);
    assert forall|i:int| 0<=i<7 implies #[trigger] batch@[i]==None by {
        assert(batch@[i]==super::occupied_value(&initial,i as u8));
    }
    returned
}
}

verus! {
type Parked<T>=(super::Pool<T>,Tracked<super::Rights<T>>,u8);
spec fn parked<T>(s:&Parked<T>)->bool {
    &&& super::ready(&s.0,&s.1@)
    &&& super::closed(s.1@.bytes)
    &&& s.2<7 && s.1@.owned.dom()==Set::<u8>::empty().insert(s.2)
}

#[verifier::spinoff_prover]
fn park_owner<T>(value:T,pinned:bool)->(out:Parked<T>)
    ensures parked(&out),super::occupied_value(&out.1@,out.2)==Some(value),
{
    let (queue,Tracked(mut rights))=super::pool::<T>();
    let Ok(id)=super::offer_box(&queue,Tracked(&mut rights),value,pinned)
        else {assert(false);unreachable!()};
    assert(rights.owned.dom() =~= Set::<u8>::empty().insert(id));
    let first=super::shutdown(&queue,Tracked(&mut rights));
    assert(first);
    (queue,Tracked(rights),id)
}

#[verifier::spinoff_prover]
fn unpark_owner<T>(s:Parked<T>)->(out:T)
    requires parked(&s),
    ensures super::occupied_value(&s.1@,s.2)==Some(out),
{
    let (queue,rights,id)=s;
    let mut batch=super::dispose_pool(queue,rights);
    assert forall|i:int| 0<=i<7 && i!=id implies #[trigger] batch@[i]==None by {
        assert(batch@[i]==super::occupied_value(&rights@,i as u8));
        assert((i as u8)!=id);
    }
    assert(batch@[id as int]==super::occupied_value(&rights@,id));
    let cell=vstd::std_specs::vec::vec_index_mut(&mut batch,id as usize);
    let mut removed=None;
    std::mem::swap(cell,&mut removed);
    removed.unwrap()
}
}
