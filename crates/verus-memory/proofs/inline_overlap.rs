// During an operation a worker holds its own token between atomic cuts.
// The physical invariant concerns occupied cells. Ticket and mask changes
// that leave occupancy unchanged need no access to the payload.
include!("inline_queue.rs");
include!("support/slot_ledger.rs");
verus! {
spec fn cell_ok<T>(cells:Seq<AtomicSlot<T>>,m:Map<u8,Phase>,i:u8)->bool {
    &&& cells[i as int].wf()
    &&& cells[i as int].value().is_some()==resident(m[i])
}
spec fn aligned<T>(cells:Seq<AtomicSlot<T>>,l:&Ledger)->bool {
    &&& sound(l) && cells.len()==7
    &&& forall |i:u8|i<7 ==> #[trigger] cell_ok(cells,l.auth@,i)
}
proof fn transfer<T>(cells:Seq<AtomicSlot<T>>,before:&Ledger,after:&Ledger,i:u8,p:Phase)
    requires aligned(cells,before),sound(after),i<7,
        after.auth@==before.auth@.insert(i,p),
        (before.auth@[i]==Phase::Free && p==Phase::Reserved)
        || (before.auth@[i]==Phase::Initialized && (p==Phase::Published || p==Phase::Claimed))
        || (before.auth@[i]==Phase::Published && p==Phase::Claimed)
        || (before.auth@[i]==Phase::Returned && p==Phase::Free),
    ensures aligned(cells,after),
{
    assert forall |k:u8| k<7 implies #[trigger] cell_ok(cells,after.auth@,k) by {
        assert(cell_ok(cells,before.auth@,k));
    }
}

fn stage<T>(cells:&mut Vec<AtomicSlot<T>>,Tracked(l):Tracked<&mut Ledger>,
    id:u8,Tracked(t):Tracked<&mut Lease>,value:T)
    requires aligned(old(cells)@,old(l)),held(old(l),old(t),id,Phase::Reserved),
    ensures aligned(final(cells)@,final(l)),held(final(l),final(t),id,Phase::Initialized),
        final(l).auth.id()==old(l).auth.id(),
        final(l).auth@==old(l).auth@.insert(id,Phase::Initialized),
        debt(final(l).auth@)+1==debt(old(l).auth@),
        final(cells)@[id as int].value()==Some(value),
        forall |k:int|0<=k<7 && k!=id ==> #[trigger] final(cells)@[k]==old(cells)@[k],
{
    proof {
        t.agree(&l.auth);
        assert(cell_ok(cells@,l.auth@,id));
    }
    let result=cells[id as usize].exchange_held(Some(value));
    assert(result==Ok::<Option<T>,Option<T>>(None));
    proof {
        advance(l,t,Phase::Reserved,Phase::Initialized);
        assert forall |i:u8|i<7 implies #[trigger] cell_ok(cells@,l.auth@,i) by {
            assert(cell_ok(old(cells)@,old(l).auth@,i));
        }
    }
}

fn take<T>(cells:&mut Vec<AtomicSlot<T>>,Tracked(l):Tracked<&mut Ledger>,
    id:u8,Tracked(t):Tracked<&mut Lease>)->(value:T)
    requires aligned(old(cells)@,old(l)),held(old(l),old(t),id,Phase::Claimed),
    ensures aligned(final(cells)@,final(l)),held(final(l),final(t),id,Phase::Returned),
        final(l).auth.id()==old(l).auth.id(),
        final(l).auth@==old(l).auth@.insert(id,Phase::Returned),
        debt(final(l).auth@)+1==debt(old(l).auth@),
        old(cells)@[id as int].value()==Some(value), final(cells)@[id as int].value().is_none(),
        forall |k:int|0<=k<7 && k!=id ==> #[trigger] final(cells)@[k]==old(cells)@[k],
{
    proof {
        t.agree(&l.auth);
        assert(cell_ok(cells@,l.auth@,id));
    }
    let Ok(Some(value))=cells[id as usize].exchange_held(None) else {assert(false);unreachable!()};
    proof {
        advance(l,t,Phase::Claimed,Phase::Returned);
        assert forall |i:u8|i<7 implies #[trigger] cell_ok(cells@,l.auth@,i) by {
            assert(cell_ok(old(cells)@,old(l).auth@,i));
        }
    }
    value
}
}

verus! {
proof fn checkout_inline<T>(cells:Seq<AtomicSlot<T>>,tracked l:&mut Ledger,id:u8,to:Phase)
    ->(tracked t:Lease)
    requires aligned(cells,old(l)),id<7,
        (old(l).auth@[id]==Phase::Free && to==Phase::Reserved)
        || (old(l).auth@[id]==Phase::Published && to==Phase::Claimed),
    ensures aligned(cells,final(l)),held(final(l),&t,id,to),
        final(l).auth.id()==old(l).auth.id(),final(l).auth@==old(l).auth@.insert(id,to),
{
    let tracked token=checkout(l,id,to);
    transfer(cells,old(l),l,id,to);
    token
}

proof fn checkin_inline<T>(cells:Seq<AtomicSlot<T>>,tracked l:&mut Ledger,tracked t:Lease,to:Phase)
    requires aligned(cells,old(l)),t.key()<7,t.id()==old(l).auth.id(),
        (t.value()==Phase::Initialized && to==Phase::Published)
        || (t.value()==Phase::Returned && to==Phase::Free),
    ensures aligned(cells,final(l)),final(l).auth.id()==old(l).auth.id(),
        final(l).auth@==old(l).auth@.insert(t.key(),to),
{
    t.agree(&l.auth);
    checkin(l,t,to);
    transfer(cells,old(l),l,t.key(),to);
}

proof fn rollback<T>(cells:Seq<AtomicSlot<T>>,tracked l:&mut Ledger,tracked t:&mut Lease)
    requires aligned(cells,old(l)),held(old(l),old(t),old(t).key(),Phase::Initialized),
    ensures aligned(cells,final(l)),held(final(l),final(t),old(t).key(),Phase::Claimed),
        final(l).auth.id()==old(l).auth.id(),
        final(l).auth@==old(l).auth@.insert(old(t).key(),Phase::Claimed),
{
    t.agree(&l.auth);
    advance(l,t,Phase::Initialized,Phase::Claimed);
    transfer(cells,old(l),l,t.key(),Phase::Claimed);
}

// One producer pauses after staging. A peer publishes and takes its own
// value. Closure can then force rollback of the suspended publication.
#[verifier::spinoff_prover]
fn overlap<T>(cells:&mut Vec<AtomicSlot<T>>,Tracked(l):Tracked<&mut Ledger>,
    i:u8,j:u8,a:T,b:T,closed_during_stage:bool)->(out:(T,T))
    requires aligned(old(cells)@,old(l)),i<7,j<7,i!=j,
        old(l).auth@.dom().contains(i),old(l).auth@.dom().contains(j),
        old(l).auth@[i]==Phase::Free,old(l).auth@[j]==Phase::Free,
    ensures aligned(final(cells)@,final(l)),out==(a,b),
        final(l).auth@==old(l).auth@,final(l).auth.id()==old(l).auth.id(),
        forall|k:int|0<=k<7 ==> #[trigger] final(cells)@[k].value()==old(cells)@[k].value(),
{
    let tracked mut first=checkout_inline(cells@,l,i,Phase::Reserved);
    stage(cells,Tracked(&mut *l),i,Tracked(&mut first),a);
    let tracked mut second=checkout_inline(cells@,l,j,Phase::Reserved);
    stage(cells,Tracked(&mut *l),j,Tracked(&mut second),b);
    proof {checkin_inline(cells@,l,second,Phase::Published);}
    let tracked mut reader=checkout_inline(cells@,l,j,Phase::Claimed);
    let peer=take(cells,Tracked(&mut *l),j,Tracked(&mut reader));
    proof {checkin_inline(cells@,l,reader,Phase::Free);}
    let tracked mut owner;
    proof {
        if closed_during_stage {
            rollback(cells@,l,&mut first);
            owner=first;
        } else {
            checkin_inline(cells@,l,first,Phase::Published);
            owner=checkout_inline(cells@,l,i,Phase::Claimed);
        }
    }
    let original=take(cells,Tracked(&mut *l),i,Tracked(&mut owner));
    proof {
        checkin_inline(cells@,l,owner,Phase::Free);
        assert(l.auth@ =~= old(l).auth@);
        assert(cell_ok(old(cells)@,old(l).auth@,i));
        assert(cell_ok(old(cells)@,old(l).auth@,j));
    }
    (original,peer)
}
}
