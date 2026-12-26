// The exclusive producer or consumer holds its view until it publishes
// the new tag via the corresponding pooled word.
include!("inline_reserve.rs");
verus! {
proof fn retain_pooled<T>(a:&State<T>,b:&State<T>,id:u8)
    requires unchanged(&a.table,&b.table,id),!pooled(b.table.ledger.auth@[id]),
        a.mask==b.mask,a.fifo==b.fifo,
        shared(&a.table,message(&a.mask),Phase::Free),
        shared(&a.table,message(&a.fifo),Phase::Published),
    ensures shared(&b.table,message(&b.mask),Phase::Free),
        shared(&b.table,message(&b.fifo),Phase::Published),
{
    ThreadView::contains_refl(message(&a.mask));
    ThreadView::contains_refl(message(&a.fifo));
    retain_views(&a.table,&b.table,id,Phase::Free,message(&a.mask),message(&b.mask));
    retain_views(&a.table,&b.table,id,Phase::Published,message(&a.fifo),message(&b.fifo));
}
fn payload<T>(q:&Inline<T>,id:u8,next:Option<T>,Tracked(s):Tracked<&mut State<T>>,
    Tracked(t):Tracked<&mut Lease>,Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<Option<T>,Option<T>>)
    requires coherent(q,old(s)),held(&old(s).table.ledger,old(t),id,source_phase(next.is_some())),
        old(vs)@.contains(old(s).table.seats[id].view),
    ensures coherent(q,final(s)),final(s).mask==old(s).mask,final(s).fifo==old(s).fifo,
        final(s).bits==old(s).bits,final(s).bytes==old(s).bytes,final(vs)@.contains(old(vs)@),
        unchanged(&old(s).table,&final(s).table,id),
        match out {
            Ok(x)=> {
                &&& x==*old(s).table.seats[id].data.value() && x.is_some()!=next.is_some()
                &&& *final(s).table.seats[id].data.value()==next && final(s).table.seats[id].view==final(vs)@
                &&& held(&final(s).table.ledger,final(t),id,target_phase(next.is_some()))
                &&& debt(final(s).table.ledger.auth@)+1==debt(old(s).table.ledger.auth@)
            },
            Err(x)=>x==next && *final(s)==*old(s) && *final(t)==*old(t),
        },
{
    let push=next.is_some();
    proof {t.agree(&s.table.ledger.auth);}
    assert(matches(q.slots@,&s.table,id));
    let result=transfer(&q.slots,id,next,Tracked(&mut s.table),Tracked(t),Tracked(vs));
    proof {
        if result.is_ok() {
            if push {
                packed::initialize(s.bits&127,s.bytes,id,old(s).table.ledger.auth@);
            } else {
                packed::clear(s.bits&127,s.bytes,id,old(s).table.ledger.auth@);
            }
            retain_pooled(old(s),s,id);
        }
    }
    result
}

proof fn abort_private<T>(q:&Inline<T>,id:u8,tracked s:&mut State<T>,tracked t:&mut Lease)
    requires coherent(q,old(s)),old(s).bytes[7]>=8,held(&old(s).table.ledger,old(t),id,Phase::Initialized),
    ensures coherent(q,final(s)),held(&final(s).table.ledger,final(t),id,Phase::Claimed),
        final(s).table.seats==old(s).table.seats,!ticket(id)(spec_u64_from_le_bytes(final(s).bytes@)),
        final(s).mask==old(s).mask,final(s).fifo==old(s).fifo,
        final(s).bits==old(s).bits,final(s).bytes==old(s).bytes,
        debt(final(s).table.ledger.auth@)+1==debt(old(s).table.ledger.auth@),
{
    t.agree(&s.table.ledger.auth);
    packed::abort(s.bits&127,s.bytes,id,s.table.ledger.auth@);
    advance(&mut s.table.ledger,t,Phase::Initialized,Phase::Claimed);
    same_seats(q.slots@,&old(s).table,&s.table,id);
    retain_pooled(old(s),s,id);
}
}
