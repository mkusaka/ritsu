// The physical mask has a seal bit. Projecting that bit away recovers
// the exact low-seven-bit ownership partition used by both transports.
include!("index_lifetime.rs");
include!("../src/transport_close.rs");

verus! {
spec fn low(m:u8)->u8 {m&127}
proof fn projection_mask(m:u8,id:u8)
    requires id<7,
    ensures low(m|128)==low(m),m|128>=128,
        low(m|(1u8<<id))==low(m)|(1u8<<id),
        (m|(1u8<<id)>=128)==(m>=128),
        m<128 ==> low(m)==m,
{
    assert((m|128u8)&127u8==m&127u8 && m|128u8>=128u8) by(bit_vector);
    assert((m|(1u8<<id))&127u8==(m&127u8)|(1u8<<id)
        && (m|(1u8<<id)>=128u8)==(m>=128u8)) by(bit_vector) requires id<7u8;
    assert(m<128u8 ==> m&127u8==m) by(bit_vector);
}

fn close_both(fifo:&PAtomicU64,mask:&PAtomicU8,Tracked(word):Tracked<&mut PermissionU64>,
    Tracked(bits):Tracked<&mut PermissionU8>,Ghost(now):Ghost<[u8;8]>,Ghost(slots):Ghost<Map<u8,Phase>>)
    ->(first:bool)
    requires old(word).id()==fifo.id(),old(bits).id()==mask.id(),
        old(word).value()==encoded(now),live_word(low(old(bits).value()),now,slots),
    ensures final(word).id()==fifo.id(),final(bits).id()==mask.id(),
        !first ==> final(word).value()==old(word).value(),
        first==!closed(now),final(bits).value()>=128,low(final(bits).value())==low(old(bits).value()),
        exists|after:[u8;8]| #[trigger] encoded(after)==final(word).value() && closed(after)
            && live_word(low(final(bits).value()),after,slots) && ids(now)==ids(after),
{
    let seen=snapshot(fifo.load(Tracked(&*word)));
    proof {injective(now,seen);projection_mask(bits.value(),0);}
    let ghost previous=(low(bits.value()),slots);
    let first=close_attempt(fifo,Tracked(&mut *word),seen,Ghost(previous),Ghost(now),
        Ghost(low(bits.value())),Ghost(slots)).unwrap();
    let permission=Tracked(&mut *bits);
    let result=close_transport!(first,bit,mask.fetch_or(permission,bit));
    proof {if !first {assert(encoded(now)==word.value());}}
    result
}

// A stale open snapshot still has to win CAS. The seal bit forbids
// that success, even after lower bits repeat from another generation.
fn rejected_reservation(mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,seen:u8)
    ->(out:Result<Option<u8>,u8>)
    requires old(bits).id()==mask.id(),old(bits).value()>=128,
    ensures final(bits).id()==mask.id(),final(bits).value()==old(bits).value(),
        out==if seen==0 || seen>=128 {Ok(None)} else {Err(old(bits).value())},
{
    let permission=Tracked(bits);
    index_attempt!(reserve reserve_mask(seen),id,next,mask.compare_exchange(permission,seen,next))
}

// The first failed CAS supplies a sealed word, so no second CAS
// can be attempted. A zero or sealed snapshot exits immediately.
fn sealed_retry(mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,mut seen:u8)
    ->(out:Option<u8>)
    requires old(bits).id()==mask.id(),old(bits).value()>=128,
    ensures final(bits).id()==mask.id(),final(bits).value()==old(bits).value(),out.is_none(),
{
    loop
        invariant bits.id()==mask.id(),bits.value()==old(bits).value(),bits.value()>=128,
        decreases if 0<seen<128 {1int} else {0int},
    {
        let attempt=rejected_reservation(mask,Tracked(&mut *bits),seen);
        if let Some(ticket)=refresh_word!(seen,attempt) {
            return ticket;
        }
        assert(seen==bits.value());
    }
}

fn return_after_close(mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,id:u8,
    Ghost(now):Ghost<[u8;8]>,Ghost(slots):Ghost<Map<u8,Phase>>)
    requires old(bits).id()==mask.id(),old(bits).value()>=128,
        live_word(low(old(bits).value()),now,slots),id<7,slots[id]==Phase::Returned,
    ensures final(bits).id()==mask.id(),final(bits).value()>=128,
        live_word(low(final(bits).value()),now,slots.insert(id,Phase::Free)),
{
    return_credit(mask,Tracked(bits),id,Ghost(now),Ghost(slots));
}

// One unconditional fetch_or for both mask forms. No worker has to
// read the seal separately before returning a credit.
fn return_credit(mask:&PAtomicU8,Tracked(bits):Tracked<&mut PermissionU8>,id:u8,
    Ghost(now):Ghost<[u8;8]>,Ghost(slots):Ghost<Map<u8,Phase>>)
    requires old(bits).id()==mask.id(),live_word(low(old(bits).value()),now,slots),
        id<7,slots[id]==Phase::Returned,
    ensures final(bits).id()==mask.id(),(final(bits).value()>=128)==(old(bits).value()>=128),
        final(bits).value()==old(bits).value()|(1u8<<id),
        live_word(low(final(bits).value()),now,slots.insert(id,Phase::Free)),
{
    let prior=mask.fetch_or(Tracked(bits),released(id));
    proof {projection_mask(prior,id);}
    let returned=prior & 127;
    let _=return_cut(returned,id,Ghost(plain(now)),Ghost(slots));
}
}

verus! {
proof fn sole_return(id:u8)
    requires id<7,
    ensures 0<(1u8<<id)<128,choose_slot(1u8<<id)==(id,0u8),
{
    let bit=1u8<<id;
    assert(0u8<bit && bit<128u8) by(bit_vector)
        requires id<7u8,bit==1u8<<id;
    selection(bit);
    let (k,left)=choose_slot(bit);
    assert(k==id && left==0u8) by(bit_vector)
        requires k<7u8,id<7u8,left|(1u8<<k)==(1u8<<id),left&(1u8<<k)==0u8;
}
}
