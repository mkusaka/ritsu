// A quiescent operation owns the array of slot permissions. Claims and
// publication call the packed CAS proof. Each individual transfer calls
// the exclusive AtomicSlot proof, including the close rollback path.
include!("transport_close.rs");
include!("../src/transport_api.rs");
mod slot {include!("exclusive_slot.rs");}
use slot::AtomicSlot;

verus! {
struct Inline<T> {
    fifo:PAtomicU64,
    mask:PAtomicU8,
    cells:Vec<AtomicSlot<T>>,
    word:Tracked<PermissionU64>,
    bits:Tracked<PermissionU8>,
    bytes:Ghost<[u8;8]>,
    phases:Ghost<Map<u8,Phase>>,
}
spec fn matches_slot<T>(q:&Inline<T>,i:u8)->bool {
    let cell=q.cells@[i as int];
    &&& cell.wf()
    &&& q.phases@[i]==if cell.value().is_some() {Phase::Published} else {Phase::Free}
}
spec fn ready<T>(q:&Inline<T>)->bool {
    ready_mask(q,q.bits@.value())
}
spec fn sealed_inline<T>(q:&Inline<T>)->bool {
    q.bits@.value()>=128 && closed(q.bytes@) && ready_mask(q,low(q.bits@.value()))
}
spec fn ready_mask<T>(q:&Inline<T>,mask:u8)->bool {
    &&& q.word@.id()==q.fifo.id()
    &&& q.bits@.id()==q.mask.id()
    &&& q.word@.value()==encoded(q.bytes@)
    &&& q.cells.len()==7
    &&& live_word(mask,q.bytes@,q.phases@)
    &&& forall |i:u8|i<7 ==> #[trigger] matches_slot(q,i)
}

fn new_inline<T>()->(q:Inline<T>)
    ensures ready(&q),q.bytes@[7]==0,q.bits@.value()==127,
{
    let mut cells=Vec::<AtomicSlot<T>>::new();
    while cells.len()<7
        invariant cells.len()<=7,forall|i:int|0<=i<cells.len()==>
            #[trigger] cells@[i].wf() && cells@[i].value().is_none(),
        decreases 7-cells.len(),
    {cells.push(AtomicSlot::new());}
    let bytes=[0u8;8];
    let (fifo,word)=PAtomicU64::new(u64_from_le_bytes(&bytes));
    let (mask,bits)=PAtomicU8::new(127);
    let ghost initial=Map::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8],|i:u8|Phase::Free);
    let q=Inline{fifo,mask,cells,word,bits,bytes:Ghost(bytes),phases:Ghost(initial)};
    proof {
        partition_initial();
        assert(plain(bytes) =~= bytes);
        assert forall|i:u8|i<7 implies #[trigger] matches_slot(&q,i) by {
            assert(i==0 || i==1 || i==2 || i==3 || i==4 || i==5 || i==6);
            assert(initial.dom().contains(i));
            assert(initial[i]==Phase::Free);
            assert(q.cells@[i as int].wf());
            assert(q.cells@[i as int].value().is_none());
        }
    }
    q
}

fn insert<T>(q:&mut Inline<T>,value:T,local:bool)->(out:Result<u8,T>)
    requires ready(old(q)) || sealed_inline(old(q)),
    ensures ready(old(q)) ==> ready(final(q)),
        sealed_inline(old(q)) ==> sealed_inline(final(q)) && final(q).cells@==old(q).cells@
            && final(q).bits@.value()==old(q).bits@.value() && out==Err(value),
        closed(final(q).bytes@)==closed(old(q).bytes@),
        out.is_ok()==(!closed(old(q).bytes@) && 0<old(q).bits@.value()<128),
        match out {
            Err(v)=>v==value && final(q).bytes@==old(q).bytes@
                && final(q).bits@.value()==old(q).bits@.value() &&
                (forall|i:int|0<=i<7 ==> #[trigger] final(q).cells@[i].value()==old(q).cells@[i].value()),
            Ok(id)=>id<7 && len(final(q).bytes@)==len(old(q).bytes@)+1
                && id==choose_slot(old(q).bits@.value()).0
                && final(q).bits@.value()==choose_slot(old(q).bits@.value()).1
                && old(q).cells@[id as int].value().is_none()
                && final(q).cells@[id as int].value()==Some(value)
                && contents(final(q).bytes@)==contents(old(q).bytes@).push(if local {(id+128) as u8} else {id})
                && (forall|i:int|0<=i<7 && i!=id ==> #[trigger] final(q).cells@[i].value()==old(q).cells@[i].value()),
        },
{
    let bits=q.mask.load(Tracked(q.bits.borrow()));
    if bits>=128 {
        let selected=sealed_retry(&q.mask,Tracked(q.bits.borrow_mut()),bits);
        assert(selected.is_none());
        proof {
            assert forall|i:u8|i<7 implies #[trigger] matches_slot(q,i) by {
                assert(matches_slot(old(q),i));
            }
            assert(sealed_inline(q));
        }
        return Err(value);
    }
    assert(ready(q));
    let b=snapshot(q.fifo.load(Tracked(q.word.borrow())));
    proof {injective(b,q.bytes@);}
    let ticket=reserve_attempt(&q.mask,Tracked(q.bits.borrow_mut()),bits,Ghost(b),Ghost(q.phases@)).unwrap();
    proof {
        if ticket.is_none() {
            assert forall|i:u8|i<7 implies #[trigger] matches_slot(q,i) by {
                assert(matches_slot(old(q),i));
            }
        }
    }
    push_transport!(value,ticket,id,
        verus_exec_expr!({
            proof {assert(matches_slot(old(q),id));}
            let placed=q.cells[id as usize].exchange_held(Some(value));
            let vacant=leased_transfer!(place placed);
            assert(vacant);
        }),
        verus_exec_expr!({
            let ghost reserved=q.phases@.insert(id,Phase::Reserved);
            let ghost staged=reserved.insert(id,Phase::Initialized);
            proof {pointer_cut(q.bits@.value(),plain(b),reserved,id,Phase::Initialized);}
            let ghost context=(q.bits@.value(),staged);
            publish_attempt(&q.fifo,Tracked(q.word.borrow_mut()),b,id,local,Ghost(context),Ghost(b),
                Ghost(q.bits@.value()),Ghost(staged)).unwrap()
        }),
        verus_exec_expr!({
            let ghost staged=q.phases@.insert(id,Phase::Reserved).insert(id,Phase::Initialized);
            let actual=snapshot(q.fifo.load(Tracked(q.word.borrow())));
            proof {
                let published=staged.insert(id,Phase::Published);
                let x=choose|x:[u8;8]| #[trigger] encoded(x)==q.word@.value()
                    && live_word(q.bits@.value(),x,published)
                    && contents(x)==contents(b).push(if local {(id+128) as u8} else {id})
                    && !closed(x) && (local || !blocked(x)) && len(x)==len(b)+1;
                injective(x,actual);
                q.bytes=Ghost(actual);
                q.phases=Ghost(published);
                assert forall|i:u8|i<7 implies #[trigger] matches_slot(q,i) by {
                    assert(matches_slot(old(q),i));
                }
            }
            id
        }),
        verus_exec_expr!({
            let ghost staged=q.phases@.insert(id,Phase::Reserved).insert(id,Phase::Initialized);
            proof {selection(bits);}
            let ghost returned=staged.insert(id,Phase::Returned);
            let original=release_transport!(
                verus_exec_expr!(remove_held(&mut q.cells[id as usize])),
                verus_exec_expr!({
                    release_slot(&q.mask,Tracked(q.bits.borrow_mut()),id,Ghost(b),Ghost(returned));
                })
            );
            proof {
                assert(returned.insert(id,Phase::Free) =~= q.phases@);
                assert forall|i:u8|i<7 implies #[trigger] matches_slot(q,i) by {
                    assert(matches_slot(old(q),i));
                }
            }
            original
        }),
    )
}
}

verus! {
fn remove_held<T>(slot:&mut AtomicSlot<T>)->(out:T)
    requires old(slot).wf(),old(slot).value().is_some(),
    ensures final(slot).wf(),final(slot).value().is_none(),old(slot).value()==Some(out),
{
    let removed=slot.exchange_held(None);
    leased_transfer!(take removed).unwrap()
}

fn extract<T>(q:&mut Inline<T>,steal:bool,oldest:bool)->(out:Option<(u8,T)>)
    requires ready(old(q)) || sealed_inline(old(q)),
    ensures ready(old(q)) ==> ready(final(q)),
        sealed_inline(old(q)) ==> sealed_inline(final(q)),
        closed(final(q).bytes@)==closed(old(q).bytes@),
        match out {
            None=>final(q).bytes@==old(q).bytes@ && final(q).cells@==old(q).cells@
                && final(q).bits@.value()==old(q).bits@.value()
                && (if steal || oldest {blocked(old(q).bytes@)} else {len(old(q).bytes@)==0}),
            Some((id,v))=>id<7 && old(q).cells@[id as int].value()==Some(v)
                && final(q).bits@.value()==old(q).bits@.value()|(1u8<<id)
                && final(q).cells@[id as int].value().is_none()
                && (if oldest {matched_oldest(old(q).bytes@,final(q).bytes@,id)}
                    else {matched(old(q).bytes@,final(q).bytes@,id,steal)})
                && len(final(q).bytes@)+1==len(old(q).bytes@)
                && (forall|i:int|0<=i<7 && i!=id ==> #[trigger] final(q).cells@[i].value()==old(q).cells@[i].value()),
        },
{
    let b=snapshot(q.fifo.load(Tracked(q.word.borrow())));
    proof {injective(b,q.bytes@);}
    proof {projection_mask(q.bits@.value(),0);}
    let ghost bits=low(q.bits@.value());
    let ghost phases=q.phases@;
    let ticket=if oldest {
        oldest_attempt(&q.fifo,Tracked(q.word.borrow_mut()),b,Ghost(b),Ghost(bits),Ghost(phases)).unwrap()
    } else {
        claim_attempt(&q.fifo,Tracked(q.word.borrow_mut()),b,steal,Ghost(b),Ghost(bits),Ghost(phases)).unwrap()
    };
    let id=match ticket {
        Some(k)=>k,
        None=>{
            proof {
                assert forall|i:u8|i<7 implies #[trigger] matches_slot(q,i) by {
                    assert(matches_slot(old(q),i));
                }
            }
            return None;
        }
    };
    let actual=snapshot(q.fifo.load(Tracked(q.word.borrow())));
    let ghost claimed=phases.insert(id,Phase::Claimed);
    proof {
        assert(matches_slot(old(q),id));
        let x=choose|x:[u8;8]| #[trigger] encoded(x)==q.word@.value()
            && live_word(bits,x,claimed)
            && (if oldest {matched_oldest(b,x,id)} else {matched(b,x,id,steal)})
            && len(x)+1==len(b);
        injective(x,actual);
    }
    let ghost returned=claimed.insert(id,Phase::Returned);
    proof {pointer_cut(bits,plain(actual),claimed,id,Phase::Returned);}
    let value=release_transport!(
        verus_exec_expr!(remove_held(&mut q.cells[id as usize])),
        verus_exec_expr!(return_credit(&q.mask,Tracked(q.bits.borrow_mut()),id,Ghost(actual),Ghost(returned)))
    );
    proof {
        projection_mask(q.bits@.value(),id);
        q.bytes=Ghost(actual);
        q.phases=Ghost(returned.insert(id,Phase::Free));
        assert forall |i:u8|i<7 implies #[trigger] matches_slot(q,i) by {
            assert(matches_slot(old(q),i));
        }
    }
    Some((id,value))
}
}

verus! {
// The two-word close handles both a new closure and a suspended peer
// that sealed only the FIFO. Repeated helper calls leave admission shut.
fn close_inline<T>(q:&mut Inline<T>)->(first:bool)
    requires ready(old(q)) || sealed_inline(old(q)),
    ensures sealed_inline(final(q)),first==!closed(old(q).bytes@),
        final(q).cells@==old(q).cells@,ids(final(q).bytes@)==ids(old(q).bytes@),
        low(final(q).bits@.value())==low(old(q).bits@.value()),
{
    proof {projection_mask(q.bits@.value(),0);}
    let ghost now=q.bytes@;
    let ghost phases=q.phases@;
    let first=close_both(&q.fifo,&q.mask,Tracked(q.word.borrow_mut()),Tracked(q.bits.borrow_mut()),
        Ghost(now),Ghost(phases));
    proof {
        let b=choose|after:[u8;8]| #[trigger] encoded(after)==q.word@.value() && closed(after)
            && live_word(low(q.bits@.value()),after,phases) && ids(now)==ids(after);
        q.bytes=Ghost(b);
        assert forall|i:u8|i<7 implies #[trigger] matches_slot(q,i) by {
            assert(matches_slot(old(q),i));
        }
    }
    first
}
}
