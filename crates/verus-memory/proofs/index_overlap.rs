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
    shared_mask(q,r,l,r.bits.value())
}
spec fn sealed_pool<T>(q:&Pool<T>,r:&Rights<T>,l:&Ledger)->bool {
    r.bits.value()>=128 && closed(r.bytes) && shared_mask(q,r,l,low(r.bits.value()))
}
spec fn shared_mask<T>(q:&Pool<T>,r:&Rights<T>,l:&Ledger,mask:u8)->bool {
    &&& sound(l) && l.auth@==r.slots
    &&& r.word.id()==q.fifo.id() && r.bits.id()==q.mask.id()
    &&& r.word.value()==encoded(r.bytes)
    &&& live_word(mask,r.bytes,r.slots)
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
            Ok(Some((id,t)))=>held(final(l),&t@,id,Phase::Reserved) && old(r).slots[id]==Phase::Free
                && final(r).slots==old(r).slots.insert(id,Phase::Reserved),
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
    ensures final(r).bytes==old(r).bytes,
        closed(final(r).bytes)==closed(old(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)+1==debt(old(r).slots),
        shared(q,final(r),final(l)), final(l).auth.id()==old(l).auth.id(),
        held(final(l),final(t),id,Phase::Initialized),
        final(r).owned==old(r).owned.insert(id,payload),
        final(r).slots==old(r).slots.insert(id,Phase::Initialized),
{
    proof {
        t.agree(&l.auth);
        assert(bound(q,r,id));
    }
    let tracked mut cell=r.cells.tracked_remove(id);
    let (empty,vacant)=box_install!(box_swap!(put q.cells[id as usize],p,sc verus_exec_expr!(Tracked(&mut cell))));
    assert(vacant);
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
                && closed(seen) && closed(final(r).bytes) && final(r).slots==old(r).slots.insert(id,Phase::Claimed),
            Err((actual,v))=>held(final(l),&v@,id,Phase::Initialized)
                && actual!=encoded(seen) && actual==final(r).word.value() && final(r).bytes==old(r).bytes
                && final(r).slots==old(r).slots,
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
    Tracked(l):Tracked<&mut Ledger>,oldest:bool,seen:[u8;8],steal:bool)
    ->(out:Result<Option<(u8,Tracked<Lease>)>,u64>)
    requires shared(q,old(r),old(l)) || sealed_pool(q,old(r),old(l)),valid(seen),
    ensures closed(final(r).bytes)==closed(old(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)+(if out.is_ok() && out.unwrap().is_some() {1nat} else {0nat})==debt(old(r).slots),
        shared(q,old(r),old(l)) ==> shared(q,final(r),final(l)),
        sealed_pool(q,old(r),old(l)) ==> sealed_pool(q,final(r),final(l)),
        final(l).auth.id()==old(l).auth.id(),
        final(r).owned==old(r).owned,
        match out {
            Err(actual)=>final(r).slots==old(r).slots && actual!=encoded(seen) && actual==final(r).word.value() && actual==old(r).word.value() && final(r).bytes==old(r).bytes,
            Ok(None)=>final(r).bytes==old(r).bytes && (if oldest || steal {blocked(seen)} else {len(seen)==0}),
            Ok(Some((id,t)))=>held(final(l),&t@,id,Phase::Claimed)
                && final(r).slots==old(r).slots.insert(id,Phase::Claimed)
                && seen==old(r).bytes && len(final(r).bytes)+1==len(seen)
                && (if oldest {matched_oldest(seen,final(r).bytes,id)}
                    else {matched(seen,final(r).bytes,id,steal)}),
        },
{
    proof {projection_mask(r.bits.value(),0);}
    let res=if oldest {
        oldest_attempt(&q.fifo,Tracked(&mut r.word),seen,Ghost(r.bytes),
            Ghost(low(r.bits.value())),Ghost(r.slots))
    } else {
        claim_attempt(&q.fifo,Tracked(&mut r.word),seen,steal,Ghost(r.bytes),
            Ghost(low(r.bits.value())),Ghost(r.slots))
    };
    match res {
        Ok(Some(id))=>{
            let tracked token=checkout(l,id,Phase::Claimed);
            proof {
                let x=choose|x:[u8;8]| #[trigger] encoded(x)==r.word.value()
                    && live_word(low(r.bits.value()),x,l.auth@)
                    && (if oldest {matched_oldest(seen,x,id)} else {matched(seen,x,id,steal)})
                    && len(x)+1==len(seen);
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
    requires shared(q,old(r),old(l)) || sealed_pool(q,old(r),old(l)),held(old(l),old(t),id,Phase::Claimed),
    ensures final(r).bytes==old(r).bytes,
        closed(final(r).bytes)==closed(old(r).bytes),
        closed(old(r).bytes) ==> shutdown_cut(old(r).slots,final(r).slots),
        debt(final(r).slots)+1==debt(old(r).slots),
        shared(q,old(r),old(l)) ==> shared(q,final(r),final(l)),
        sealed_pool(q,old(r),old(l)) ==> sealed_pool(q,final(r),final(l)),
        final(l).auth.id()==old(l).auth.id(),
        held(final(l),final(t),id,Phase::Returned),
        final(r).slots==old(r).slots.insert(id,Phase::Returned),
        old(r).owned.dom().contains(id), final(r).owned==old(r).owned.remove(id),
        out.1@==old(r).owned[id],allocated(out.0,&out.1@),
{
    proof {
        projection_mask(r.bits.value(),0);
        t.agree(&l.auth);
        assert(bound(q,r,id));
    }
    let tracked mut cell=r.cells.tracked_remove(id);
    let tracked payload=r.owned.tracked_remove(id);
    let p=box_swap!(take q.cells[id as usize],T,sc verus_exec_expr!(Tracked(&mut cell)));
    proof {
        assert(allocated(p,&payload));
        assert(p.addr()!=0);
        pointer_cut(low(r.bits.value()),plain(r.bytes),r.slots,id,Phase::Returned);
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
    ensures final(r).bytes==old(r).bytes,
        closed(final(r).bytes)==closed(old(r).bytes),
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
        contents(final(r).bytes)==contents(old(r).bytes),
        ids(final(r).bytes)==ids(old(r).bytes),final(r).owned==old(r).owned,
        match out {
            Ok(first)=>closed(final(r).bytes) && first==!closed(old(r).bytes),
            Err(actual)=>actual!=encoded(seen) && actual==final(r).word.value() && actual==old(r).word.value() && final(r).bytes==old(r).bytes,
        },
{
    let res=close_attempt(&q.fifo,Tracked(&mut r.word),seen,Ghost(previous),Ghost(r.bytes),
        Ghost(r.bits.value()),Ghost(r.slots));
    proof {
        if res==Ok::<bool,u64>(true) {
            r.bytes=choose|x:[u8;8]| #[trigger] encoded(x)==r.word.value()
                && live_word(r.bits.value(),x,r.slots) && closed(x) && ids(x)==ids(seen) && contents(x)==contents(seen);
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

verus! {
proof fn restored_mask<T>(q:&Pool<T>,r:&Rights<T>)
    requires ready(q,r),r.owned.dom()==Set::<u8>::empty(),
    ensures r.bits.value()==127,
{
    let b=r.bits.value();
    assert forall|i:u8| i<7 implies #[trigger] free_bit(b,i) by {
        assert(correct_cell(q,r,i));
        assert(r.slots[i]==Phase::Free);
    }
    all_free_bits(b);
}

proof fn all_free_bits(b:u8)
    requires b<128,forall|i:u8| i<7 ==> #[trigger] free_bit(b,i),
    ensures b==127,
{
    assert(free_bit(b,0));
    assert(free_bit(b,1));
    assert(free_bit(b,2));
    assert(free_bit(b,3));
    assert(free_bit(b,4));
    assert(free_bit(b,5));
    assert(free_bit(b,6));
    assert(b==127u8) by(bit_vector)
        requires b<128u8,b & (1u8<<0u8)!=0u8,b & (1u8<<1u8)!=0u8,b & (1u8<<2u8)!=0u8,b & (1u8<<3u8)!=0u8,
            b & (1u8<<4u8)!=0u8,b & (1u8<<5u8)!=0u8,b & (1u8<<6u8)!=0u8;
}

proof fn packed_roundtrip(id:u8)
    ensures shift(stamp(0,id))==0,
{
    let w=stamp(0,id);
    assert((0u64>>56)==0u64) by(bit_vector);
    assert(w==((id as u64)|(1u64<<56))) by(bit_vector)
        requires w==((0u64 & 0x00ff_ffff_ffff_ffff & !(255u64<<0u64)) |
            ((id as u64)<<0u64) | (1u64<<56));
    assert(w>>56==1 && (w>>8)&0x0000_ffff_ffff_ffffu64==0) by(bit_vector)
        requires w==((id as u64)|(1u64<<56));
    assert((0u64 | (0u64<<56))==0u64) by(bit_vector);
}

// Suspend after reading a one-element queue. Another caller removes the
// old box and publishes a different box in that same cell. The stale
// compare succeeds only if affinity is unchanged. A pinned replacement
// forces a refresh and can only be claimed by an owner.
fn same_word<T>(first:T,second:T,thief:bool,pinned:bool)->(out:(T,T,bool))
    ensures out==(first,second,!pinned),
{
    let (q,Tracked(mut r))=pool::<T>();
    proof {
        let b=r.bytes;
        word_roundtrip(0,b);
        spec_u64_to_le_bytes_to_open(0);
        assert forall|i:int| 0<=i<8 implies #[trigger] spec_u64_to_le_bytes(0)[i]==b[i] by {
            unpack(0,i as u64);
            let shift=(i*8) as u64;
            assert(((0u64>>shift) & 255u64) as u8==0u8) by(bit_vector);
            assert(i==0 || i==1 || i==2 || i==3 || i==4 || i==5 || i==6 || i==7);
        }
        assert(spec_u64_to_le_bytes(0) =~= b@);
        assert(encoded(b)==0);
    }
    assert(contents(r.bytes).len()==0);
    let Ok(id)=offer_box(&q,Tracked(&mut r),first,false) else {assert(false);unreachable!()};
    let mut observed=q.fifo.load(Tracked(&r.word));
    let seen=snapshot(observed);
    proof {injective(seen,r.bytes);}
    assert(contents(seen).len()==len(seen));
    assert(len(seen)==1);
    assert(contents(seen)[0]==id);
    assert(seen[0]==id);
    assert(!blocked(seen));
    let (old_id,prior,receipt)=extract(&q,Tracked(&mut r),false,false).unwrap();
    proof {
        assert(old_id==id);
        packed_roundtrip(id);
        assert(r.word.value()==0);
        assert(r.owned.dom() =~= Set::<u8>::empty());
        restored_mask(&q,&r);
    }
    assert(contents(r.bytes).len()==0);
    let Ok(new_id)=offer_box(&q,Tracked(&mut r),second,pinned) else {assert(false);unreachable!()};
    assert(id==new_id);
    if pinned {
        assert(contents(r.bytes).len()==len(r.bytes));
        assert(len(r.bytes)==1);
        assert(contents(r.bytes)[0]==id+128);
        assert(r.bytes[0]==id+128);
        assert(blocked(r.bytes)) by {
            assert forall|j:int| 0<=j<len(r.bytes) implies #[trigger] r.bytes[j]>=128 by {assert(j==0);}
        }
        proof { if encoded(seen)==r.word.value() { injective(seen,r.bytes); assert(false); } }
    } else {
        assert(encoded(seen)==r.word.value());
    }
    let tracked mut ledger=share(&q,&r);
    let attempt=claim_step(&q,Tracked(&mut r),Tracked(&mut ledger),false,seen,thief);
    let reply=refresh_word!(observed,attempt);
    let immediate=reply.is_some();
    assert(immediate==!pinned);
    let picked=match reply {
        Some(slot)=>slot.unwrap(),
        None=>{
            assert(observed==r.word.value());
            let latest=snapshot(observed);
            proof {injective(latest,r.bytes);}
            assert(blocked(latest));
            if thief {
                let rejected=claim_step(&q,Tracked(&mut r),Tracked(&mut ledger),false,latest,true).unwrap();
                assert(rejected.is_none()) by {
                    if let Some((v,_))=rejected {
                        let i=choose|i:usize| #[trigger] chosen(latest,i) && latest[i as int]==v
                            && contents(r.bytes)==contents(latest).remove(i as int);
                        assert(latest[i as int]>=128);
                    }
                }
            }
            claim_step(&q,Tracked(&mut r),Tracked(&mut ledger),false,latest,false).unwrap().unwrap()
        }
    };
    let (selected,Tracked(mut claim))=picked;
    let (current,fresh)=take_step(&q,Tracked(&mut r),Tracked(&mut ledger),selected,Tracked(&mut claim));
    assert(selected==new_id);
    release_step(&q,Tracked(&mut r),Tracked(&mut ledger),selected,Tracked(claim));
    let old=consume(prior,receipt);
    let new=consume(current,fresh);
    (old,new,immediate)
}
}

verus! {
// Resume a closer (or a helper) after the pointer exchange. Restore
// the low credit while retaining the high bit, then try the original
// open reservation snapshot against the restored low bits.
fn seal_and_return<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,id:u8,Tracked(t):Tracked<Lease>,seen:u8)
    requires shared(q,old(r),old(l)),closed(old(r).bytes),held(old(l),&t,id,Phase::Returned),
        0<seen<128,
    ensures sealed_pool(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        final(r).bytes==old(r).bytes,final(r).owned==old(r).owned,
        final(r).slots==old(r).slots.insert(id,Phase::Free),
        debt(final(r).slots)+1==debt(old(r).slots),
{
    proof {t.agree(&l.auth);projection_mask(r.bits.value(),id);}
    let ghost now=r.bytes;
    let ghost prior=r.slots;
    let again=close_both(&q.fifo,&q.mask,Tracked(&mut r.word),Tracked(&mut r.bits),Ghost(now),Ghost(prior));
    assert(!again);
    proof {
        let after=choose|after:[u8;8]| #[trigger] encoded(after)==r.word.value() && closed(after)
            && live_word(low(r.bits.value()),after,prior) && ids(now)==ids(after);
        injective(after,now);
    }
    return_after_close(&q.mask,Tracked(&mut r.bits),id,Ghost(now),Ghost(prior));
    let mut bits=seen;
    let stale=rejected_reservation(&q.mask,Tracked(&mut r.bits),bits);
    let answer=refresh_word!(bits,stale);
    assert(answer.is_none());
    assert(bits==r.bits.value());
    let second=reserve_mask(bits);
    assert(second.is_none());
    proof {
        checkin(l,t,Phase::Free);
        r.slots=l.auth@;
        assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
            assert(bound(q,old(r),i));
        }
    }
}

proof fn unique_mask(a:u8,b:u8,m:Map<u8,Phase>,x:[u8;8],y:[u8;8])
    requires live_word(a,x,m),live_word(b,y,m),
    ensures a==b,
{
    assert forall|i:u8| i<7 implies #[trigger] free_bit(a,i)==free_bit(b,i) by {
        assert(m.dom().contains(i));
        assert((m[i]==Phase::Free)==free_bit(a,i));
    }
    assert(free_bit(a,0)==free_bit(b,0));
    assert(free_bit(a,1)==free_bit(b,1));
    assert(free_bit(a,2)==free_bit(b,2));
    assert(free_bit(a,3)==free_bit(b,3));
    assert(free_bit(a,4)==free_bit(b,4));
    assert(free_bit(a,5)==free_bit(b,5));
    assert(free_bit(a,6)==free_bit(b,6));
    assert(a==b) by(bit_vector)
        requires a<128u8,b<128u8,
        (a&(1u8<<0u8)!=0u8)==(b&(1u8<<0u8)!=0u8),
        (a&(1u8<<1u8)!=0u8)==(b&(1u8<<1u8)!=0u8),
        (a&(1u8<<2u8)!=0u8)==(b&(1u8<<2u8)!=0u8),
        (a&(1u8<<3u8)!=0u8)==(b&(1u8<<3u8)!=0u8),
        (a&(1u8<<4u8)!=0u8)==(b&(1u8<<4u8)!=0u8),
        (a&(1u8<<5u8)!=0u8)==(b&(1u8<<5u8)!=0u8),
        (a&(1u8<<6u8)!=0u8)==(b&(1u8<<6u8)!=0u8);
}

// The closer suspends after sealing the FIFO, before setting the high
// mask bit. The producer loses the CAS, refreshes, and rolls back its
// private cell without disturbing any prior publications or claims.
fn stale_publish<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,value:T,local:bool,seal:bool)->(out:T)
    requires shared(q,old(r),old(l)),!closed(old(r).bytes),old(r).bits.value()!=0,
    ensures (if seal {sealed_pool(q,final(r),final(l))} else {shared(q,final(r),final(l))}),final(l).auth.id()==old(l).auth.id(),
        closed(final(r).bytes),ids(final(r).bytes)==ids(old(r).bytes),
        contents(final(r).bytes)==contents(old(r).bytes),final(r).slots==old(r).slots,
        final(r).owned==old(r).owned,debt(final(r).slots)==debt(old(r).slots),
        low(final(r).bits.value())==old(r).bits.value(),out==value,
{
    let mask=q.mask.load(Tracked(&r.bits));
    let (id,Tracked(mut lease))=reserve_step(q,Tracked(&mut *r),Tracked(&mut *l),mask).unwrap().unwrap();
    assert(bound(q,old(r),id));
    let (p,token)=pack(value);
    store_step(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(&mut lease),p,token);
    proof {lease.agree(&l.auth);}
    let (seen,previous)=observe(q,Tracked(&*r),Tracked(&*l));
    let first=close_step(q,Tracked(&mut *r),Tracked(&*l),seen,previous).unwrap();
    assert(first);
    let Err((winner,Tracked(mut retry)))=publish_step(q,Tracked(&mut *r),Tracked(&mut *l),id,
        Tracked(lease),local,seen,previous) else {assert(false);unreachable!()};
    let latest=snapshot(winner);
    proof {injective(latest,r.bytes);retry.agree(&l.auth);}
    let ghost view=(r.bits.value(),r.slots);
    let Ok(Err(Tracked(mut claim)))=publish_step(q,Tracked(&mut *r),Tracked(&mut *l),id,
        Tracked(retry),local,latest,Ghost(view)) else {assert(false);unreachable!()};
    let (ptr,receipt)=take_step(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(&mut claim));
    if seal {
        seal_and_return(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(claim),mask);
    } else {
        release_step(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(claim));
    }
    assert(r.owned =~= old(r).owned);
    assert(r.slots =~= old(r).slots);
    proof {
        projection_mask(r.bits.value(),id);
        unique_mask(mask,low(r.bits.value()),r.slots,old(r).bytes,r.bytes);
    }
    box_extract!(ptr,consume(ptr,receipt)).unwrap()
}
}

verus! {
// The helper can seal the mask while a producer is rolling back. Once
// its low credit returns, preexisting publications can be destroyed in
// array order. No FIFO service by another worker is required.
fn rollback_and_dispose<T>(q:Pool<T>,Tracked(r):Tracked<Rights<T>>,value:T,local:bool)
    ->(out:(T,Vec<Option<T>>))
    requires ready(&q,&r),!closed(r.bytes),r.bits.value()!=0,
    ensures out.0==value,out.1.len()==7,
        forall|i:int| 0<=i<7 ==> #[trigger] out.1@[i]==occupied_value(&r,i as u8),
{
    let tracked mut state=r;
    let tracked mut ledger=share(&q,&state);
    let rejected=stale_publish(&q,Tracked(&mut state),Tracked(&mut ledger),value,local,true);
    proof {
        assert forall|i:u8| i<7 implies #[trigger] correct_cell(&q,&state,i) by {
            assert(bound(&q,&state,i));
            assert(correct_cell(&q,&r,i));
        }
    }
    let batch=dispose_pool(q,Tracked(state));
    assert forall|i:int| 0<=i<7 implies #[trigger] batch@[i]==occupied_value(&r,i as u8) by {
        assert(batch@[i]==occupied_value(&state,i as u8));
    }
    (rejected,batch)
}
}

verus! {
// After mask closure the owner may still drain published cells.
// A raw receipt is removed before its low credit becomes visible.
fn sealed_release<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,id:u8,Tracked(t):Tracked<Lease>)
    requires sealed_pool(q,old(r),old(l)),held(old(l),&t,id,Phase::Returned),
    ensures sealed_pool(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        final(r).bytes==old(r).bytes,final(r).owned==old(r).owned,
        final(r).slots==old(r).slots.insert(id,Phase::Free),
        debt(final(r).slots)+1==debt(old(r).slots),
{
    proof { t.agree(&l.auth); }
    return_after_close(&q.mask,Tracked(&mut r.bits),id,Ghost(r.bytes),Ghost(r.slots));
    proof {
        checkin(l,t,Phase::Free);
        r.slots=l.auth@;
        assert forall|i:u8| i<7 implies #[trigger] bound(q,r,i) by {
            assert(bound(q,old(r),i));
        }
    }
}

fn sealed_pop<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,Tracked(l):Tracked<&mut Ledger>)
    ->(out:T)
    requires sealed_pool(q,old(r),old(l)),len(old(r).bytes)>0,
    ensures sealed_pool(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        final(r).slots==old(r).slots.insert(ids(old(r).bytes)[0],Phase::Free),
        final(r).owned==old(r).owned.remove(ids(old(r).bytes)[0]),
        contents(final(r).bytes)==contents(old(r).bytes).remove(0),
        ids(final(r).bytes)==ids(old(r).bytes).remove(0),
        len(final(r).bytes)+1==len(old(r).bytes),
        debt(final(r).slots)+3==debt(old(r).slots),out==original(old(r),0),
{
    let seen=snapshot(q.fifo.load(Tracked(&r.word)));
    proof {injective(seen,r.bytes);projection(seen);}
    let (id,Tracked(mut claim))=claim_step(q,Tracked(&mut *r),Tracked(&mut *l),false,seen,false).unwrap().unwrap();
    proof {
        assert(id==ids(seen)[0]);
        projection(r.bytes);
        assert(len(r.bytes)+1==len(seen));
        assert(ids(r.bytes) =~= ids(seen).remove(0)) by {
            assert forall|i:int| 0<=i<len(r.bytes) implies #[trigger] ids(r.bytes)[i]==ids(seen)[i+1] by {
                assert(contents(r.bytes)[i]==contents(seen)[i+1]);
            }
        }
    }
    let (ptr,token)=take_step(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(&mut claim));
    sealed_release(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(claim));
    assert(r.slots =~= old(r).slots.insert(id,Phase::Free));
    box_extract!(ptr,consume(ptr,token)).unwrap()
}
}

verus! {
// Two thieves snapshot the same open word. Suspend the winner after
// checkout, before reading its cell. Even the opposite policy must
// refresh before acquiring another lease from this shorter backlog.
fn competing_thieves<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,
    Tracked(l):Tracked<&mut Ledger>,oldest:bool)->(out:(u8,T,u64))
    requires shared(q,old(r),old(l)),!blocked(old(r).bytes),
    ensures shared(q,final(r),final(l)),final(l).auth.id()==old(l).auth.id(),
        final(r).owned==old(r).owned.remove(out.0),occupied_value(old(r),out.0)==Some(out.1),
        final(r).slots==old(r).slots.insert(out.0,Phase::Free),
        out.2==final(r).word.value(),out.2!=old(r).word.value(),
        if oldest {matched_oldest(old(r).bytes,final(r).bytes,out.0)}
        else {matched(old(r).bytes,final(r).bytes,out.0,true)},
{
    let (seen,_)=observe(q,Tracked(&*r),Tracked(&*l));
    let (id,Tracked(mut lease))=claim_step(q,Tracked(&mut *r),Tracked(&mut *l),oldest,seen,true).unwrap().unwrap();
    proof {
        assert(len(r.bytes)+1==len(seen));
        if encoded(seen)==r.word.value() {injective(seen,r.bytes);assert(false);}
    }
    let other=claim_step(q,Tracked(&mut *r),Tracked(&mut *l),!oldest,seen,true);
    assert(other.is_err());
    let Err(actual)=other else {assert(false);unreachable!()};
    let (p,receipt)=release_transport!(
        verus_exec_expr!(take_step(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(&mut lease))),
        verus_exec_expr!(release_step(q,Tracked(&mut *r),Tracked(&mut *l),id,Tracked(lease)))
    );
    assert(r.slots =~= old(r).slots.insert(id,Phase::Free));
    let value=box_extract!(p,consume(p,receipt)).unwrap();
    (id,value,actual)
}
}
