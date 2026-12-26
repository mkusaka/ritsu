// A worker can suspend between atomic cuts while retaining a linear
// reservation or claim. The central pool keeps only free and published
// slot rights. A repeated index cannot validate a stale worker token.
include!("index_history.rs");
include!("support/slot_ledger.rs");
verus! {
spec fn bound<T>(q:&Pool<T>,r:&Rights<T>,i:u8)->bool {
    &&& r.cells.dom().contains(i)
    &&& r.cells[i].id()==q.cells[i as int].id()
    &&& (r.owned.dom().contains(i)==resident(r.slots[i]))
    &&& if resident(r.slots[i]) {
        allocated(r.cells[i].value(),&r.owned[i])
    } else { r.cells[i].value()==core::ptr::null_mut::<T>() }
}
spec fn shared<T>(q:&Pool<T>,r:&Rights<T>,l:&Ledger)->bool {
    &&& sound(l) && l.auth@==r.slots
    &&& r.word.id()==q.fifo.id() && r.bits.id()==q.mask.id()
    &&& r.word.value()==encoded(r.bytes)
    &&& live_word(r.bits.value(),r.bytes,r.slots)
    &&& q.cells.len()==7
    &&& forall|i:u8| i<7 ==> #[trigger] bound(q,r,i)
    &&& forall|i:u8| #[trigger] r.owned.dom().contains(i) ==> i<7
}
proof fn share<T>(q:&Pool<T>,r:&Rights<T>)->(tracked l:Ledger)
    requires ready(q,r),
    ensures shared(q,r,&l),
{
    assert forall|i:u8| i<7 implies r.slots.dom().contains(i) && pooled(#[trigger] r.slots[i]) by {
        assert(correct_cell(q,r,i));
    }
    assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
        assert(correct_cell(q,r,i));
    }
    begin(r.slots)
}

fn reserve_step<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,seen:u8)
    ->(out:Result<Option<(u8,Tracked<Lease>)>,u8>)
    requires shared(q,old(r),old(l)), seen<128,
    ensures closed(final(r).bytes)==closed(old(r).bytes),
        !(out.is_ok() && out.unwrap().is_some()) && closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)==debt(old(r).slots)+(if out.is_ok() && out.unwrap().is_some() {4nat} else {0nat}),
        shared(q,final(r),final(l)), final(l).auth.id()==old(l).auth.id(),
        final(r).owned==old(r).owned,final(r).bytes==old(r).bytes,
        match out {
            Ok(Some((id,t)))=>held(final(l),&t@,id,Phase::Reserved) && old(r).slots[id]==Phase::Free,
            Ok(None)=>seen==0,
            Err(actual)=>actual!=seen && actual==final(r).bits.value() && actual==old(r).bits.value(),
        },
{
    let res=reserve_attempt(&q.mask,Tracked(&mut r.bits),seen,Ghost(r.bytes),Ghost(r.slots));
    match res {
        Ok(Some(id))=>{
            let tracked token=checkout(l,id,Phase::Reserved);
            proof {
                r.slots=l.auth@;
                assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
                    assert(bound(q,old(r),i));
                }
            }
            Ok(Some((id,Tracked(token))))
        }
        _=>{
            proof {
                assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
                    assert(bound(q,old(r),i));
                }
            }
            match res { Err(actual)=>Err(actual), _=>Ok(None) }
        }
    }
}

fn store_step<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,id:u8,Tracked(t):Tracked<&mut Lease>,
    p:*mut T,Tracked(payload):Tracked<RawBox<T>>)
    requires shared(q,old(r),old(l)),held(old(l),old(t),id,Phase::Reserved),
        allocated(p,&payload),
    ensures closed(final(r).bytes)==closed(old(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)+1==debt(old(r).slots),
        shared(q,final(r),final(l)), final(l).auth.id()==old(l).auth.id(),
        held(final(l),final(t),id,Phase::Initialized),
        final(r).owned==old(r).owned.insert(id,payload),
{
    proof {
        t.agree(&l.auth);
        assert(bound(q,r,id));
    }
    let tracked mut cell=r.cells.tracked_remove(id);
    let empty=box_swap!(put q.cells[id as usize],p,sc verus_exec_expr!(Tracked(&mut cell)));
    assert(empty==core::ptr::null_mut::<T>());
    proof {
        pointer_cut(r.bits.value(),plain(r.bytes),r.slots,id,Phase::Initialized);
        advance(l,t,Phase::Reserved,Phase::Initialized);
        r.slots=l.auth@;
        r.cells.tracked_insert(id,cell);
        r.owned.tracked_insert(id,payload);
        assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
            assert(bound(q,old(r),i));
        }
    }
}
}

verus! {
// Supplies an earlier observation while the publisher held its right.
// CAS loss leaves the initialized token with this caller for retry.
fn publish_step<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,id:u8,Tracked(t):Tracked<Lease>,local:bool,
    seen:[u8;8],Ghost(previous):Ghost<(u8,Map<u8,Phase>)>)
    ->(out:Result<Result<(),Tracked<Lease>>,(u64,Tracked<Lease>)>)
    requires shared(q,old(r),old(l)),held(old(l),&t,id,Phase::Initialized),
        live_word(previous.0,seen,previous.1),previous.1[id]==Phase::Initialized,
        closed(seen) ==> closed(old(r).bytes),
    ensures closed(final(r).bytes)==closed(old(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)+(if out.is_ok() && out.unwrap().is_err() {1nat} else {0nat})==debt(old(r).slots),
        shared(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        final(r).owned==old(r).owned,
        match out {
            Ok(Ok(()))=>seen==old(r).bytes && final(r).slots[id]==Phase::Published &&
                contents(final(r).bytes)==contents(old(r).bytes).push(if local {(id+128) as u8} else {id}),
            Ok(Err(v))=>held(final(l),&v@,id,Phase::Claimed) && final(r).bytes==old(r).bytes
                && closed(final(r).bytes),
            Err((actual,v))=>held(final(l),&v@,id,Phase::Initialized)
                && actual!=encoded(seen) && actual==final(r).word.value(),
        },
{
    let tracked mut token=t;
    proof { token.agree(&l.auth); }
    let res=publish_attempt(&q.fifo,Tracked(&mut r.word),seen,id,local,
        Ghost(previous),Ghost(r.bytes),Ghost(r.bits.value()),Ghost(r.slots));
    let out=match res {
        Ok(true)=>{
            proof {
                checkin(l,token,Phase::Published);
                r.bytes=choose|x:[u8;8]| #[trigger] encoded(x)==r.word.value()
                    && live_word(r.bits.value(),x,l.auth@) && !closed(x)
                    && contents(x)==contents(seen).push(if local {(id+128) as u8} else {id});
                r.slots=l.auth@;
            }
            Ok(Ok(()))
        }
        Ok(false)=>{
            proof {
                preserve(r.bits.value(),plain(r.bytes),r.slots,r.bits.value(),plain(r.bytes),id,Phase::Claimed);
                advance(l,&mut token,Phase::Initialized,Phase::Claimed);
                r.slots=l.auth@;
            }
            Ok(Err(Tracked(token)))
        }
        Err(actual)=>Err((actual,Tracked(token))),
    };
    proof {
        assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
            assert(bound(q,old(r),i));
        }
    }
    out
}

fn claim_step<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,seen:[u8;8],steal:bool)
    ->(out:Result<Option<(u8,Tracked<Lease>)>,u64>)
    requires shared(q,old(r),old(l)),valid(seen),
    ensures closed(final(r).bytes)==closed(old(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)+(if out.is_ok() && out.unwrap().is_some() {1nat} else {0nat})==debt(old(r).slots),
        shared(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        final(r).owned==old(r).owned,
        match out {
            Err(actual)=>actual!=encoded(seen) && actual==final(r).word.value(),
            Ok(None)=>if steal {blocked(seen)} else {len(seen)==0},
            Ok(Some((id,t)))=>held(final(l),&t@,id,Phase::Claimed)
                && seen==old(r).bytes && matched(seen,final(r).bytes,id,steal),
        },
{
    let res=claim_attempt(&q.fifo,Tracked(&mut r.word),seen,steal,Ghost(r.bytes),
        Ghost(r.bits.value()),Ghost(r.slots));
    match res {
        Ok(Some(id))=>{
            let tracked token=checkout(l,id,Phase::Claimed);
            proof {
                let x=choose|x:[u8;8]| #[trigger] encoded(x)==r.word.value()
                    && live_word(r.bits.value(),x,l.auth@) && matched(seen,x,id,steal);
                r.bytes=x;
                r.slots=l.auth@;
                assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
                    assert(bound(q,old(r),i));
                }
            }
            Ok(Some((id,Tracked(token))))
        }
        _=>{
            proof {
                assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
                    assert(bound(q,old(r),i));
                }
            }
            match res {Err(actual)=>Err(actual),_=>Ok(None)}
        }
    }
}
}

verus! {
fn take_step<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,id:u8,Tracked(t):Tracked<&mut Lease>)
    ->(out:(*mut T,Tracked<RawBox<T>>))
    requires shared(q,old(r),old(l)),held(old(l),old(t),id,Phase::Claimed),
    ensures closed(final(r).bytes)==closed(old(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)+1==debt(old(r).slots),
        shared(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        held(final(l),final(t),id,Phase::Returned),
        final(r).slots==old(r).slots.insert(id,Phase::Returned),
        old(r).owned.dom().contains(id), final(r).owned==old(r).owned.remove(id),
        out.1@==old(r).owned[id],allocated(out.0,&out.1@),
{
    proof {
        t.agree(&l.auth);
        assert(bound(q,r,id));
    }
    let tracked mut cell=r.cells.tracked_remove(id);
    let tracked payload=r.owned.tracked_remove(id);
    let p=box_swap!(take q.cells[id as usize],T,sc verus_exec_expr!(Tracked(&mut cell)));
    proof {
        assert(allocated(p,&payload));
        assert(p.addr()!=0);
        pointer_cut(r.bits.value(),plain(r.bytes),r.slots,id,Phase::Returned);
        advance(l,t,Phase::Claimed,Phase::Returned);
        r.slots=l.auth@;
        r.cells.tracked_insert(id,cell);
        assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
            assert(bound(q,old(r),i));
        }
    }
    (p,Tracked(payload))
}

fn release_step<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,id:u8,Tracked(t):Tracked<Lease>)
    requires shared(q,old(r),old(l)),held(old(l),&t,id,Phase::Returned),
    ensures closed(final(r).bytes)==closed(old(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)+1==debt(old(r).slots),
        shared(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        final(r).slots[id]==Phase::Free,final(r).owned==old(r).owned,
        free_bit(final(r).bits.value(),id),final(r).slots==old(r).slots.insert(id,Phase::Free),
{
    proof { t.agree(&l.auth); }
    release_slot(&q.mask,Tracked(&mut r.bits),id,Ghost(r.bytes),Ghost(r.slots));
    proof {
        checkin(l,t,Phase::Free);
        r.slots=l.auth@;
        assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
            assert(bound(q,old(r),i));
        }
    }
}

fn close_step<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,Tracked(l):Tracked<&Ledger>,
    seen:[u8;8],Ghost(previous):Ghost<(u8,Map<u8,Phase>)>)
    ->(out:Result<bool,u64>)
    requires shared(q,old(r),l),live_word(previous.0,seen,previous.1),
        closed(seen) ==> closed(old(r).bytes),
    ensures closed(old(r).bytes) ==> closed(final(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)==debt(old(r).slots),
        shared(q,final(r),l),
        ids(final(r).bytes)==ids(old(r).bytes),final(r).owned==old(r).owned,
        match out {
            Ok(first)=>closed(final(r).bytes) && first==!closed(old(r).bytes),
            Err(actual)=>actual!=encoded(seen) && actual==final(r).word.value(),
        },
{
    let res=close_attempt(&q.fifo,Tracked(&mut r.word),seen,Ghost(previous),Ghost(r.bytes),
        Ghost(r.bits.value()),Ghost(r.slots));
    proof {
        if res==Ok::<bool,u64>(true) {
            r.bytes=choose|x:[u8;8]| #[trigger] encoded(x)==r.word.value()
                && live_word(r.bits.value(),x,r.slots) && closed(x) && ids(x)==ids(seen);
        }
        assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
            assert(bound(q,old(r),i));
        }
    }
    res
}

proof fn exclusive(tracked a:&mut Lease,tracked b:&Lease)
    requires old(a).id()==b.id(),
    ensures final(a).id()==old(a).id(),final(a)@==old(a)@,final(a).key()!=b.key(),
{
    a.disjoint(b);
}
}

verus! {
fn observe<T>(q:&Pool<T>,Tracked(r):Tracked<&Rights<T>>,Tracked(l):Tracked<&Ledger>)
    ->(out:([u8;8],Ghost<(u8,Map<u8,Phase>)>))
    requires shared(q,r,l),
    ensures out.0==r.bytes, out.1@==(r.bits.value(),r.slots),
        live_word(out.1@.0,out.0,out.1@.1),
{
    let b=snapshot(q.fifo.load(Tracked(&r.word)));
    proof { injective(b,r.bytes); }
    (b,Ghost((r.bits.value(),r.slots)))
}

// When all private rights have returned, ownership is again in the
// form used by the FIFO draining theorem.
proof fn quiescent<T>(q:&Pool<T>,r:&Rights<T>,l:&Ledger)
    requires shared(q,r,l), forall|i:u8| i<7 ==> #[trigger] l.central@.dom().contains(i),
    ensures ready(q,r),
{
    assert forall|i:u8| i<7 implies #[trigger] correct_cell(q,r,i) by {
        assert(bound(q,r,i));
        assert(l.central@.dom().contains(i));
    }
}
}

verus! {
// The caller can hold a returned Box after the mask permits reuse.
// With all other slots occupied, the very next reservation necessarily
// chooses the same cell. Destroying the old allocation cannot consume
// the successor's payload or its receipt, even for equal ZST addresses.
fn recycle_cell<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,id:u8,Tracked(t):Tracked<Lease>,value:T)
    ->(out:(T,Tracked<Lease>))
    requires shared(q,old(r),old(l)),held(old(l),&t,id,Phase::Claimed),
        forall|k:u8| k<7 && k!=id ==> #[trigger] old(r).slots[k]!=Phase::Free,
    ensures shared(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        held(final(l),&out.1@,id,Phase::Initialized),
        old(r).owned.dom().contains(id),out.0==old(r).owned[id].body.value(),
        final(r).owned.dom().contains(id),final(r).owned[id].body.value()==value,
        final(r).owned.remove(id)==old(r).owned.remove(id),
        closed(final(r).bytes)==closed(old(r).bytes),
{
    let tracked mut claim=t;
    let (old_ptr,prior)=take_step(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(&mut claim));
    release_step(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(claim));
    let mask=q.mask.load(Tracked(&r.bits));
    assert(mask!=0) by(bit_vector) requires mask & (1u8 << id)!=0u8;
    let (index,Tracked(mut fresh))=reserve_step(q,Tracked(&mut *r),Tracked(&mut *l),mask).unwrap().unwrap();
    if index!=id {
        assert(old(r).slots[index]!=Phase::Free);
        assert(false);
    }
    let (p,token)=pack(value);
    store_step(q,Tracked(&mut *r),Tracked(&mut *l),index,Tracked(&mut fresh),p,token);
    assert(r.owned.remove(id) =~= old(r).owned.remove(id));
    let original=box_extract!(old_ptr,consume(old_ptr,prior)).unwrap();
    (original,Tracked(fresh))
}
}
