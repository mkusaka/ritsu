// Included inside the projected Strong module. The queue proof is in
// the parent module so its atomic permissions cannot be interchanged
// with the count permission.
verus! {
#[verifier::spinoff_prover]
fn queued_owner<T>(value:T,thief:bool,pinned:bool,abort:bool)->(out:(T,bool))
    requires size_of::<Allocation<T>>()>0,
    ensures out==(value,!pinned),
{
    let (original,Tracked(mut pool))=Counted::start(value);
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

verus! {
spec fn credits<T>(r:&super::Rights<Counted<T>>,n:nat)->nat
    decreases n,
{
    if n==0 {0nat} else {
        credits(r,(n-1) as nat)+if super::occupied_value(r,(n-1) as u8).is_some() {1nat} else {0nat}
    }
}

spec fn account<T>(r:&super::Rights<Counted<T>>,i:u8,p:*mut Allocation<T>,s:&Pool<T>)->bool {
    match super::occupied_value(r,i) {
        None=>true,
        Some(h)=>h.ptr.as_ptr()==p && owns(s,&h.ownership@),
    }
}

proof fn prefix_bound<T>(r:&super::Rights<Counted<T>>,n:nat,m:nat)
    requires n<=m<=7,
    ensures credits(r,n)<=credits(r,m),
    decreases m-n,
{
    if n<m {
        prefix_bound(r,n,(m-1) as nat);
        reveal_with_fuel(credits,2);
    }
}

// In exclusive array destruction each successful extraction spends
// its inner handle before the next cell is inspected.
#[verifier::spinoff_prover]
fn dispose_in_order<T>(q:super::Pool<Counted<T>>,Tracked(r):Tracked<super::Rights<Counted<T>>>,
    root:Counted<T>,Tracked(initial):Tracked<Pool<T>>)->(out:T)
    requires super::ready(&q,&r),linked(root.ptr.as_ptr(),&initial),
        owns(&initial,&root.ownership@),initial.count.value()==credits(&r,7)+1,
        forall|j:u8| j<7 ==> #[trigger] account(&r,j,root.ptr.as_ptr(),&initial),
    ensures out==initial.credit.resource().value().value,
{
    let p=root.as_ptr();
    assert forall|id:u8| id<7 implies #[trigger] r.cells.dom().contains(id) by {
        assert(super::correct_cell(&q,&r,id));
    }
    let tracked mut current=initial;
    let tracked mut cells=r.cells;
    let tracked mut pending=r.owned;
    let mut index=0usize;
    while index<7
        invariant index<=7,super::destructible(&q,&r),p==root.ptr.as_ptr(),
            linked(p,&current),owns(&initial,&root.ownership@),
            initial.count.value()==credits(&r,7)+1,
            current.credit.id()==initial.credit.id(),current.credit.resource()==initial.credit.resource(),
            current.count.value()+credits(&r,index as nat)==initial.count.value(),
            forall|j:u8| j<7 ==> #[trigger] account(&r,j,p,&initial),
            forall|j:u8| index<=j<7 ==> #[trigger] cells.dom().contains(j) && cells[j]==r.cells[j],
            forall|j:u8| #[trigger] pending.dom().contains(j)==(index<=j && r.owned.dom().contains(j)),
            forall|j:u8| #[trigger] pending.dom().contains(j) ==> pending[j]==r.owned[j],
        decreases 7-index,
    {
        let id=index as u8;
        assert(super::correct_cell(&q,&r,id));
        assert(cells.dom().contains(id));
        let tracked mut perm=cells.tracked_remove(id);
        PROJECTED_TAKE
        let ghost before=current.count.value();
        proof {
            prefix_bound(&r,index as nat+1,7);
            reveal_with_fuel(credits,2);
            assert(credits(&r,index as nat+1)==credits(&r,index as nat)+
                (if item.is_some() {1nat} else {0nat}));
        }
        if let Some(handle)=item {
            assert(account(&r,id,p,&initial));
            assert(before>=2);
            assert(owns(&current,&handle.ownership@));
            let Tracked(left)=handle.release(Tracked(current),|_:T| ()).unwrap_err();
            assert(left.count.value()+1==before);
            proof {current=left;}
        }
        index+=1;
    }
    assert(pending.dom() =~= Set::<u8>::empty());
    assert(current.count.value()==1);
    root.release(Tracked(current),|v:T|->(x:T) ensures x==v, {v}).unwrap()
}

proof fn empty_after<T>(r:&super::Rights<Counted<T>>,n:nat,j:u8)
    requires n<=j<7,credits(r,n)==credits(r,7),
    ensures !r.owned.dom().contains(j),
{
    prefix_bound(r,n,j as nat);
    prefix_bound(r,j as nat+1,7);
    reveal_with_fuel(credits,2);
    assert(credits(r,j as nat+1)==credits(r,j as nat)+
        (if super::occupied_value(r,j).is_some() {1nat} else {0nat}));
}

#[verifier::spinoff_prover]
fn dispose_without_anchor<T>(q:super::Pool<Counted<T>>,Tracked(r):Tracked<super::Rights<Counted<T>>>,
    root:Counted<T>,Tracked(initial):Tracked<Pool<T>>)->(out:T)
    requires initial.count.value()>1,super::ready(&q,&r),linked(root.ptr.as_ptr(),&initial),
        owns(&initial,&root.ownership@),initial.count.value()==credits(&r,7)+1,
        forall|j:u8| j<7 ==> #[trigger] account(&r,j,root.ptr.as_ptr(),&initial),
    ensures out==initial.credit.resource().value().value,
{
    let p=root.as_ptr();
    assert forall|id:u8| id<7 implies #[trigger] r.cells.dom().contains(id) by {
        assert(super::correct_cell(&q,&r,id));
    }
    let Tracked(mut current)=root.release(Tracked(initial),|_abandoned:T| ()).unwrap_err();
    assert(current.count.value()==credits(&r,7));
    let tracked mut cells=r.cells;
    let tracked mut pending=r.owned;
    let mut index=0usize;
    while index<7
        invariant index<=7,super::destructible(&q,&r),p==root.ptr.as_ptr(),
            linked(p,&current),current.count.value()>0,
            initial.count.value()==credits(&r,7)+1,
            current.credit.id()==initial.credit.id(),current.credit.resource()==initial.credit.resource(),
            current.count.value()+credits(&r,index as nat)==credits(&r,7),
            forall|j:u8| j<7 ==> #[trigger] account(&r,j,p,&initial),
            forall|j:u8| index<=j<7 ==> #[trigger] cells.dom().contains(j) && cells[j]==r.cells[j],
            forall|j:u8| #[trigger] pending.dom().contains(j)==(index<=j && r.owned.dom().contains(j)),
            forall|j:u8| #[trigger] pending.dom().contains(j) ==> pending[j]==r.owned[j],
        decreases 7-index,
    {
        let id=index as u8;
        assert(super::correct_cell(&q,&r,id));
        assert(cells.dom().contains(id));
        let tracked mut perm=cells.tracked_remove(id);
        PROJECTED_TAKE
        let ghost before=current.count.value();
        proof {
            prefix_bound(&r,index as nat+1,7);
            reveal_with_fuel(credits,2);
            assert(credits(&r,index as nat+1)==credits(&r,index as nat)+
                (if item.is_some() {1nat} else {0nat}));
        }
        if let Some(handle)=item {
            assert(account(&r,id,p,&initial));
            assert(owns(&current,&handle.ownership@));
            match handle.release(Tracked(current),|v:T|->(x:T) ensures x==v, {v}) {
                Ok(value)=>{
                    assert(before==1);
                    assert(credits(&r,index as nat+1)==credits(&r,7));
                    assert forall|j:u8| !#[trigger] pending.dom().contains(j) by {
                        if pending.dom().contains(j) {
                            assert(r.owned.dom().contains(j));
                            assert(j!=id);
                            empty_after(&r,index as nat+1,j);
                        }
                    }
                    assert(pending.dom() =~= Set::<u8>::empty());
                    return value;
                },
                Err(remainder)=>{
                    let Tracked(rest)=remainder;
                    assert(rest.count.value()+1==before);
                    proof {current=rest;}
                },
            }
        }
        index+=1;
    }
    assert(false);
    unreachable!()
}

#[verifier::spinoff_prover]
fn dispose_owners<T>(q:super::Pool<Counted<T>>,Tracked(r):Tracked<super::Rights<Counted<T>>>,
    root:Counted<T>,Tracked(initial):Tracked<Pool<T>>,race:Option<bool>)->(out:T)
    requires super::ready(&q,&r),linked(root.ptr.as_ptr(),&initial),
        owns(&initial,&root.ownership@),initial.count.value()==credits(&r,7)+1,
        forall|j:u8| j<7 ==> #[trigger] account(&r,j,root.ptr.as_ptr(),&initial),
    ensures out==initial.credit.resource().value().value,
{
    if race.is_none() {
        return dispose_in_order(q,Tracked(r),root,Tracked(initial));
    }
    let (mut batch,Tracked(mut current))=closing_batch(q,Tracked(r),&root,Tracked(initial),race);
    let p=root.as_ptr();
    let mut index=0usize;
    while index<7
        invariant index<=7,batch.len()==7,linked(p,&current),p==root.ptr.as_ptr(),
            current.credit.id()==initial.credit.id(),current.credit.resource()==initial.credit.resource(),
            initial.count.value()==credits(&r,7)+1,
            current.count.value()+credits(&r,index as nat)==initial.count.value(),
            forall|j:int| index<=j<7 ==> #[trigger] batch@[j]==super::occupied_value(&r,j as u8),
            forall|j:int| 0<=j<index ==> #[trigger] batch@[j]==None,
            forall|j:u8| j<7 ==> #[trigger] account(&r,j,p,&initial),
            owns(&initial,&root.ownership@),
        decreases 7-index,
    {
        let id=index as u8;
        let ghost before=current.count.value();
        assert(account(&r,id,p,&initial));
        assert(batch@[index as int]==super::occupied_value(&r,id));
        let cell=vstd::std_specs::vec::vec_index_mut(&mut batch,index);
        let mut slot=None;
        std::mem::swap(cell,&mut slot);
        assert(slot==super::occupied_value(&r,id));
        proof {
            prefix_bound(&r,index as nat+1,7);
            reveal_with_fuel(credits,2);
            assert(credits(&r,index as nat+1)==credits(&r,index as nat)+
                (if slot.is_some() {1nat} else {0nat}));
        }
        if let Some(owner)=slot {
            assert(before>=2);
            assert(owns(&current,&owner.ownership@));
            let Tracked(rest)=owner.release(Tracked(current),|_:T| ()).unwrap_err();
            assert(rest.count.value()+1==before);
            proof {current=rest;}
        }
        index+=1;
    }
    assert(current.count.value()==1);
    root.release(Tracked(current),|v:T|->(x:T) ensures x==v, {v}).unwrap()
}
}

verus! {
proof fn scan_bound<T>(r:&super::Rights<Counted<T>>,n:nat)
    ensures credits(r,n)<=n,r.owned.dom()==Set::<u8>::empty() ==> credits(r,n)==0,
    decreases n,
{
    if n>0 {
        scan_bound(r,(n-1) as nat);
        assert(!Set::<u8>::empty().contains((n-1) as u8));
    }
}

proof fn scan_change<T>(a:&super::Rights<Counted<T>>,b:&super::Rights<Counted<T>>,n:nat,id:u8)
    requires n<=7,id<=7,
        id==7 ==> b.owned==a.owned,
        id<7 ==> b.owned.remove(id)==a.owned && b.owned.dom().contains(id),
    ensures credits(b,n)==credits(a,n)+(if id<n {1nat} else {0nat}),
    decreases n,
{
    if n>0 {
        scan_change(a,b,(n-1) as nat,id);
        let i=(n-1) as u8;
        assert(i==n-1);
        if i==id {
            assert(!a.owned.dom().contains(id));
            assert(super::occupied_value(a,id).is_none() && super::occupied_value(b,id).is_some());
        } else {
            assert(a.owned.dom().contains(i)==b.owned.dom().contains(i));
            assert(super::occupied_value(a,i).is_some()==super::occupied_value(b,i).is_some());
        }
    }
}

spec fn balanced<T>(r:&super::Rights<Counted<T>>,root:&Counted<T>,s:&Pool<T>)->bool {
    &&& linked(root.ptr.as_ptr(),s) && owns(s,&root.ownership@)
    &&& s.count.value()==credits(r,7)+1
    &&& forall|j:u8| j<7 ==> #[trigger] account(r,j,root.ptr.as_ptr(),s)
}

#[verifier::spinoff_prover]
fn offer_owner<T>(q:&super::Pool<Counted<T>>,Tracked(r):Tracked<&mut super::Rights<Counted<T>>>,
    root:&Counted<T>,Tracked(s):Tracked<Pool<T>>,pinned:bool)->(out:(bool,Tracked<Pool<T>>))
    requires super::ready(q,old(r)),balanced(old(r),root,&s),
    ensures super::ready(q,final(r)),balanced(final(r),root,&out.1@),
        super::closed(final(r).bytes)==super::closed(old(r).bytes),
        super::len(final(r).bytes)==super::len(old(r).bytes)+(if out.0 {1int} else {0int}),
        out.0==(!super::closed(old(r).bytes) && old(r).bits.value()!=0),
        out.1@.credit.resource()==s.credit.resource(),out.1@.free==s.free,
        out.1@.count.value()==s.count.value()+(if out.0 {1nat} else {0nat}),
{
    proof {scan_bound(old(r),7);}
    let tracked mut current=s;
    let fresh=root.clone_once(Tracked(&mut current)).unwrap();
    assert(s.credit.id()==current.credit.id());
    let id=match super::offer_box(q,Tracked(&mut *r),fresh,pinned) {
        Ok(i)=>{
            assert(0<=super::len(old(r).bytes)<=7);
            assert(0<=super::len(r.bytes)<=7);
            assert(super::contents(old(r).bytes).len()==super::len(old(r).bytes));
            assert(super::contents(r.bytes).len()==super::len(r.bytes));
            assert(super::contents(r.bytes).len()==super::contents(old(r).bytes).len()+1);
            i
        },
        Err(back)=>{
            let Tracked(reduced)=back.release(Tracked(current),|_:T| ()).unwrap_err();
            assert(reduced.count.value()==s.count.value());
            proof {current=reduced;}
            7u8
        },
    };
    proof {
        scan_change(old(r),r,7,id);
        assert forall|j:u8| j<7 implies #[trigger] account(r,j,root.ptr.as_ptr(),&current) by {
            if j!=id {
                assert(account(old(r),j,root.ptr.as_ptr(),&s));
                assert(super::occupied_value(r,j)==super::occupied_value(old(r),j));
            } else {
                assert(super::occupied_value(r,j)==Some(fresh));
            }
        }
    }
    (id!=7,Tracked(current))
}
}

verus! {
#[verifier::spinoff_prover]
fn burst<T>(value:T,policies:Vec<(u8,bool)>,flush:bool,orphan:bool,race:Option<bool>)->(out:(T,usize))
    requires size_of::<Allocation<T>>()>0,
    ensures out.0==value,out.1<=policies.len(),out.1<=7,
{
    let (owner,Tracked(mut current))=Counted::start(value);
    let p=owner.as_ptr();
    let (q,Tracked(mut r))=super::pool::<Counted<T>>();
    proof {
        scan_bound(&r,7);
        assert forall|j:u8| j<7 implies #[trigger] account(&r,j,p,&current) by {
            assert(!r.owned.dom().contains(j));
        }
    }
    let mut i=0usize;
    let mut accepted=0usize;
    let mut sealed=false;
    while i<policies.len()
        invariant accepted<=i<=policies.len(),accepted<=7,accepted==super::len(r.bytes),
            super::ready(&q,&r),balanced(&r,&owner,&current),sealed==super::closed(r.bytes),
            current.count.value()==accepted+1,current.credit.resource().value().value==value,
        decreases policies.len()-i,
    {
        let (action,policy)=policies[i];
        let Tracked(next)=if action==0 {
            let (won,updated)=offer_owner(&q,Tracked(&mut r),&owner,Tracked(current),policy);
            if won {
                assert(!sealed);
                accepted+=1;
            }
            updated
        } else if action==3 {
            let first=seal_owners(&q,Tracked(&mut r),&owner,Tracked(&current));
            assert(first==!sealed);
            sealed=true;
            Tracked(current)
        } else {
            let steal=action!=1;
            let (won,updated)=claim_owner(&q,Tracked(&mut r),&owner,Tracked(current),steal,steal && policy);
            if won {
                assert(updated@.count.value()>0);
                assert(accepted>0);
                accepted-=1;
            }
            updated
        };
        proof {
            current=next;
            scan_bound(&r,7);
        }
        assert(accepted<=7);
        i+=1;
    }
    if flush {
        seal_owners(&q,Tracked(&mut r),&owner,Tracked(&current));
        let mut remaining=accepted;
        while remaining>0
            invariant remaining<=accepted<=7,accepted<=policies.len(),
                super::ready(&q,&r),balanced(&r,&owner,&current),super::closed(r.bytes),
                current.count.value()==remaining+1,remaining==super::len(r.bytes),
                current.credit.resource().value().value==value,
            decreases remaining,
        {
            let (won,Tracked(next))=claim_owner(&q,Tracked(&mut r),&owner,Tracked(current),false,false);
            assert(won);
            proof {current=next;}
            remaining-=1;
        }
        assert(current.count.value()==1);
    }
    if orphan && accepted>0 && !flush && race.is_none() {
        let recovered=dispose_without_anchor(q,Tracked(r),owner,Tracked(current));
        return (recovered,accepted);
    }
    let recovered=dispose_owners(q,Tracked(r),owner,Tracked(current),race);
    (recovered,accepted)
}
}

verus! {
#[verifier::spinoff_prover]
fn claim_owner<T>(q:&super::Pool<Counted<T>>,Tracked(r):Tracked<&mut super::Rights<Counted<T>>>,
    root:&Counted<T>,Tracked(s):Tracked<Pool<T>>,steal:bool,oldest:bool)
    ->(out:(bool,Tracked<Pool<T>>))
    requires super::ready(q,old(r)),balanced(old(r),root,&s),
    ensures super::ready(q,final(r)),balanced(final(r),root,&out.1@),
        out.1@.credit.resource()==s.credit.resource(),out.1@.free==s.free,
        out.1@.count.value()+(if out.0 {1nat} else {0nat})==s.count.value(),
        super::closed(final(r).bytes)==super::closed(old(r).bytes),
        super::len(final(r).bytes)+(if out.0 {1int} else {0int})==super::len(old(r).bytes),
        !out.0 ==> if steal || oldest {super::blocked(old(r).bytes)} else {super::len(old(r).bytes)==0},
{
    let tracked mut current=s;
    let outcome=super::extract(q,Tracked(&mut *r),steal,oldest);
    let id=match outcome {
        None=>7u8,
        Some((i,p,receipt))=>{
            assert(account(old(r),i,root.ptr.as_ptr(),&s));
            proof {scan_change(r,old(r),7,i);}
            assert(s.count.value()>=2);
            let owner=super::consume(p,receipt);
            assert(super::occupied_value(old(r),i)==Some(owner));
            let Tracked(rest)=owner.release(Tracked(current),|_item:T| ()).unwrap_err();
            assert(rest.count.value()+1==s.count.value());
            proof {current=rest;}
            i
        },
    };
    proof {
        if id==7 {scan_change(r,old(r),7,7);}
        assert forall|j:u8| j<7 implies #[trigger] account(r,j,root.ptr.as_ptr(),&current) by {
            if j!=id {
                assert(account(old(r),j,root.ptr.as_ptr(),&s));
                assert(super::occupied_value(r,j)==super::occupied_value(old(r),j));
            } else {
                assert(!r.owned.dom().contains(j));
            }
        }
    }
    (id!=7,Tracked(current))
}
}

verus! {
#[verifier::spinoff_prover]
fn seal_owners<T>(q:&super::Pool<Counted<T>>,Tracked(r):Tracked<&mut super::Rights<Counted<T>>>,
    root:&Counted<T>,Tracked(s):Tracked<&Pool<T>>)->(out:bool)
    requires super::ready(q,old(r)),balanced(old(r),root,s),
    ensures super::ready(q,final(r)),balanced(final(r),root,s),
        super::closed(final(r).bytes),out==!super::closed(old(r).bytes),
        super::len(final(r).bytes)==super::len(old(r).bytes),
{
    let before=observe_index(q,Tracked(&*r));
    let first=super::shutdown(q,Tracked(&mut *r));
    let after=observe_index(q,Tracked(&*r));
    proof {
        super::projection(old(r).bytes);
        super::projection(r.bytes);
        assert(first==!before.2 && after.2 && !after.3);
        assert(before.0==after.0 && before.1==after.1);
        scan_change(old(r),r,7,7);
        assert forall|j:u8| j<7 implies #[trigger] account(r,j,root.ptr.as_ptr(),s) by {
            assert(account(old(r),j,root.ptr.as_ptr(),s));
            assert(super::occupied_value(r,j)==super::occupied_value(old(r),j));
        }
    }
    first
}
}

verus! {
#[verifier::spinoff_prover]
fn closing_batch<T>(q:super::Pool<Counted<T>>,Tracked(r):Tracked<super::Rights<Counted<T>>>,
    root:&Counted<T>,Tracked(s):Tracked<Pool<T>>,race:Option<bool>)
    ->(out:(Vec<Option<Counted<T>>>,Tracked<Pool<T>>))
    requires super::ready(&q,&r),balanced(&r,root,&s),
    ensures out.0.len()==7,linked(root.ptr.as_ptr(),&out.1@),
        out.1@.credit.id()==s.credit.id(),out.1@.credit.resource()==s.credit.resource(),
        out.1@.count.value()==s.count.value(),out.1@.free==s.free,
        forall|i:int| 0<=i<7 ==> #[trigger] out.0@[i]==super::occupied_value(&r,i as u8),
{
    if let Some(local)=race {
        let image=super::snapshot(q.fifo.load(Tracked(&r.word)));
        proof {super::injective(image,r.bytes);}
        let available=q.mask.load(Tracked(&r.bits));
        if image[7]<8 && available!=0 {
            proof {scan_bound(&r,7);}
            let tracked mut live=s;
            let provisional=root.clone_once(Tracked(&mut live)).unwrap();
            assert(live.credit.id()==s.credit.id());
            let (back,batch)=super::rollback_and_dispose(q,Tracked(r),provisional,local);
            let Tracked(rest)=back.release(Tracked(live),|_lost:T| ()).unwrap_err();
            assert(rest.count.value()==s.count.value());
            return (batch,Tracked(rest));
        }
    }
    (super::dispose_pool(q,Tracked(r)),Tracked(s))
}
}
