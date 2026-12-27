// Inductive SC composition. Each operation starts and ends at a quiescent
// boundary. Slot permissions are linear, including for equal ZST addresses.
include!("transport_close.rs");
use vstd::atomic::PermissionPtr;
verus! {
struct Pool<T> {
    fifo:PAtomicU64,
    mask:PAtomicU8,
    cells:Vec<PAtomicPtr<T>>,
}
tracked struct Rights<T> {
    tracked word:PermissionU64,
    tracked bits:PermissionU8,
    tracked cells:Map<u8,PermissionPtr<T>>,
    tracked owned:Map<u8,RawBox<T>>,
    ghost bytes:[u8;8],
    ghost slots:Map<u8,Phase>,
}

spec fn correct_cell<T>(q:&Pool<T>,r:&Rights<T>,i:u8)->bool {
    &&& r.cells.dom().contains(i)
    &&& r.cells[i].id()==q.cells[i as int].id()
    &&& (r.owned.dom().contains(i) <==> r.slots[i]==Phase::Published)
    &&& if r.owned.dom().contains(i) {
        allocated(r.cells[i].value(),&r.owned[i])
    } else {
        r.slots[i]==Phase::Free && r.cells[i].value()==core::ptr::null_mut::<T>()
    }
}

spec fn ready<T>(q:&Pool<T>,r:&Rights<T>)->bool {
    &&& r.word.id()==q.fifo.id()
    &&& r.bits.id()==q.mask.id()
    &&& r.word.value()==encoded(r.bytes)
    &&& live_word(r.bits.value(),r.bytes,r.slots)
    &&& q.cells.len()==7
    &&& forall|i:u8| i<7 ==> #[trigger] correct_cell(q,r,i)
    &&& forall|i:u8| #[trigger] r.owned.dom().contains(i) ==> i<7
}

fn pool<T>()->(out:(Pool<T>,Tracked<Rights<T>>))
    ensures ready(&out.0,&out.1@), out.1@.owned.dom()==Set::<u8>::empty(),
        out.1@.bits.value()==127,out.1@.bytes==[0u8,0,0,0,0,0,0,0],
{
    let empty=[0u8;8];
    let (fifo,Tracked(word))=PAtomicU64::new(u64_from_le_bytes(&empty));
    let (mask,Tracked(bits))=PAtomicU8::new(127);
    let mut cells=Vec::<PAtomicPtr<T>>::new();
    let tracked mut tokens=Map::<u8,PermissionPtr<T>>::tracked_empty();
    while cells.len()<7
        invariant cells.len()<=7,
            forall|i:u8| i<cells.len() ==> #[trigger] tokens.dom().contains(i)
                && tokens[i].id()==cells[i as int].id()
                && tokens[i].value()==core::ptr::null_mut::<T>(),
        decreases 7-cells.len(),
    {
        let id=cells.len() as u8;
        let (cell,Tracked(p))=PAtomicPtr::new(core::ptr::null_mut::<T>());
        cells.push(cell);
        proof { tokens.tracked_insert(id,p); }
    }
    let q=Pool{fifo,mask,cells};
    let tracked rights=Rights{
        word,bits,cells:tokens,owned:Map::tracked_empty(),bytes:empty,
        slots:Map::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8],|i:u8|Phase::Free),
    };
    proof {
        partition_initial();
        assert(plain(empty) =~= empty);
        assert forall|i:u8| i<7 implies #[trigger] correct_cell(&q,&rights,i) by {
            assert(tokens.dom().contains(i));
        }
    }
    (q,Tracked(rights))
}
}

verus! {
fn insert<T>(
    q:&Pool<T>, Tracked(r):Tracked<&mut Rights<T>>,
    p:*mut T, Tracked(payload):Tracked<RawBox<T>>, local:bool,
)->(out:Result<u8,Tracked<RawBox<T>>>)
    requires ready(q,old(r)), allocated(p,&payload),
    ensures ready(q,final(r)), closed(final(r).bytes)==closed(old(r).bytes),
        out.is_ok() == (!closed(old(r).bytes) && old(r).bits.value()!=0),
        match out {
            Ok(id) => id<7 && !old(r).owned.dom().contains(id)
                && final(r).owned==old(r).owned.insert(id,payload)
                && id==choose_slot(old(r).bits.value()).0
                && final(r).bits.value()==choose_slot(old(r).bits.value()).1
                && final(r).word.value()==stamp(old(r).word.value(),if local {(id+128) as u8} else {id})
                && contents(final(r).bytes)==contents(old(r).bytes).push(if local {(id+128) as u8} else {id})
                && len(final(r).bytes)==len(old(r).bytes)+1,
            Err(right) => right@==payload && final(r).owned==old(r).owned
                && final(r).bits.value()==old(r).bits.value()
                && final(r).bytes==old(r).bytes,
        },
{
    assert(p.addr()!=0);
    let b=snapshot(q.fifo.load(Tracked(&r.word)));
    proof { injective(b,r.bytes); }
    let bits=q.mask.load(Tracked(&r.bits));
    let reserved=reserve_attempt(&q.mask,Tracked(&mut r.bits),bits,Ghost(b),Ghost(r.slots)).unwrap();
    proof {
        if reserved.is_none() {
            assert forall|i:u8| i<7 implies #[trigger] correct_cell(q,r,i) by {
                assert(correct_cell(q,old(r),i));
            }
        }
    }
    let tracked mut cell;
    push_transport!(verus_exec_expr!(Tracked(payload)),reserved,id,
        verus_exec_expr!({
            let ghost before=r.slots;
            proof { assert(correct_cell(q,old(r),id)); }
            proof {cell=r.cells.tracked_remove(id);}
            let (previous,vacant)=box_install!(box_swap!(put q.cells[id as usize],p,sc verus_exec_expr!(Tracked(&mut cell))));
            assert(vacant);
            assert(previous==core::ptr::null_mut::<T>());
            proof {
                pointer_cut(r.bits.value(),plain(b),before.insert(id,Phase::Reserved),id,Phase::Initialized);
                r.slots=before.insert(id,Phase::Reserved).insert(id,Phase::Initialized);
            }
        }),
        verus_exec_expr!({
            let ghost current=(r.bits.value(),r.slots);
            publish_attempt(&q.fifo,Tracked(&mut r.word),b,id,local,
                Ghost(current),Ghost(b),Ghost(r.bits.value()),Ghost(r.slots)).unwrap()
        }),
        verus_exec_expr!({
            let actual=snapshot(q.fifo.load(Tracked(&r.word)));
            proof {
                let published=r.slots.insert(id,Phase::Published);
                let x=choose|x:[u8;8]| #[trigger] encoded(x)==r.word.value()
                    && live_word(r.bits.value(),x,published)
                    && contents(x)==contents(b).push(if local {(id+128) as u8} else {id})
                    && !closed(x) && (local || !blocked(x)) && len(x)==len(b)+1;
                injective(x,actual);
                r.bytes=actual;
                r.slots=published;
                r.cells.tracked_insert(id,cell);
                r.owned.tracked_insert(id,payload);
                assert forall|i:u8| i<7 implies #[trigger] correct_cell(q,r,i) by {
                    assert(correct_cell(q,old(r),i));
                }
            }
            id
        }),
        verus_exec_expr!({
            proof {selection(bits);}
            let recovered=release_transport!(
                verus_exec_expr!({
                    let reclaimed=box_swap!(take q.cells[id as usize],T,sc verus_exec_expr!(Tracked(&mut cell)));
                    assert(reclaimed==p);
                    proof {r.slots=r.slots.insert(id,Phase::Returned);}
                    box_extract!(reclaimed,verus_exec_expr!(Tracked(payload))).unwrap()
                }),
                verus_exec_expr!(release_slot(&q.mask,Tracked(&mut r.bits),id,Ghost(b),Ghost(r.slots)))
            );
            proof {
                r.slots=r.slots.insert(id,Phase::Free);
                r.cells.tracked_insert(id,cell);
                assert forall|i:u8| i<7 implies #[trigger] correct_cell(q,r,i) by {
                    assert(correct_cell(q,old(r),i));
                }
            }
            recovered
        }),
    )
}
}

verus! {
fn extract<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,steal:bool,oldest:bool)
    ->(out:Option<(u8,*mut T,Tracked<RawBox<T>>)>)
    requires ready(q,old(r)),
    ensures ready(q,final(r)), closed(final(r).bytes)==closed(old(r).bytes),
        match out {
            None => final(r).bytes==old(r).bytes && final(r).owned==old(r).owned
                && final(r).bits.value()==old(r).bits.value()
                && (if steal || oldest {blocked(old(r).bytes)} else {len(old(r).bytes)==0}),
            Some((id,p,right)) => old(r).owned.dom().contains(id)
                && id<7 && final(r).bits.value()==old(r).bits.value()|(1u8<<id)
                && right@==old(r).owned[id] && allocated(p,&right@)
                && final(r).owned==old(r).owned.remove(id)
                && (if oldest {matched_oldest(old(r).bytes,final(r).bytes,id)}
                    else {matched(old(r).bytes,final(r).bytes,id,steal)})
                && (oldest || steal || final(r).word.value()==shift(old(r).word.value()))
                && len(final(r).bytes)+1==len(old(r).bytes),
        },
{
    let b=snapshot(q.fifo.load(Tracked(&r.word)));
    proof { injective(b,r.bytes); }
    let result=if oldest {
        oldest_attempt(&q.fifo,Tracked(&mut r.word),b,Ghost(b),
            Ghost(r.bits.value()),Ghost(r.slots)).unwrap()
    } else {
        claim_attempt(&q.fifo,Tracked(&mut r.word),b,steal,Ghost(b),
            Ghost(r.bits.value()),Ghost(r.slots)).unwrap()
    };
    let id=match result {
        None => {
            proof {
                assert forall|i:u8| i<7 implies #[trigger] correct_cell(q,r,i) by {
                    assert(correct_cell(q,old(r),i));
                }
            }
            return None;
        }
        Some(v)=>v,
    };
    let actual=snapshot(q.fifo.load(Tracked(&r.word)));
    proof {
        assert(correct_cell(q,old(r),id));
        let claimed=r.slots.insert(id,Phase::Claimed);
        let x=choose|x:[u8;8]| #[trigger] encoded(x)==r.word.value()
            && live_word(r.bits.value(),x,claimed)
            && (if oldest {matched_oldest(b,x,id)} else {matched(b,x,id,steal)})
            && len(x)+1==len(b);
        injective(x,actual);
        r.slots=claimed;
        r.bytes=actual;
    }
    let tracked mut cell=r.cells.tracked_remove(id);
    let tracked payload=r.owned.tracked_remove(id);
    let (p,receipt)=release_transport!(
        verus_exec_expr!({
            let p=box_swap!(take q.cells[id as usize],T,sc verus_exec_expr!(Tracked(&mut cell)));
            proof {
                assert(allocated(p,&payload));
                assert(payload.body.ptr()==p && p.addr()!=0);
                r.cells.tracked_insert(id,cell);
                pointer_cut(r.bits.value(),plain(actual),r.slots,id,Phase::Returned);
                r.slots=r.slots.insert(id,Phase::Returned);
            }
            (p,box_extract!(p,verus_exec_expr!(Tracked(payload))).unwrap())
        }),
        verus_exec_expr!(release_slot(&q.mask,Tracked(&mut r.bits),id,Ghost(actual),Ghost(r.slots)))
    );
    proof {
        r.slots=r.slots.insert(id,Phase::Free);
        assert forall|i:u8| i<7 implies #[trigger] correct_cell(q,r,i) by {
            assert(correct_cell(q,old(r),i));
        }
    }
    Some((id,p,receipt))
}

fn shutdown<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>)->(out:bool)
    requires ready(q,old(r)),
    ensures ready(q,final(r)), closed(final(r).bytes), out==!closed(old(r).bytes),
        ids(old(r).bytes)==ids(final(r).bytes), final(r).owned==old(r).owned,
{
    let b=snapshot(q.fifo.load(Tracked(&r.word)));
    proof { injective(b,r.bytes); }
    let state=Ghost((r.bits.value(),r.slots));
    let result=close_attempt(&q.fifo,Tracked(&mut r.word),b,state,Ghost(b),
        Ghost(r.bits.value()),Ghost(r.slots)).unwrap();
    let actual=snapshot(q.fifo.load(Tracked(&r.word)));
    proof {
        if result {
            let x=choose|x:[u8;8]| #[trigger] encoded(x)==r.word.value()
                && live_word(r.bits.value(),x,r.slots) && closed(x) && ids(x)==ids(b);
            injective(x,actual);
        } else {
            injective(actual,b);
        }
        r.bytes=actual;
        assert forall|i:u8| i<7 implies #[trigger] correct_cell(q,r,i) by {
            assert(correct_cell(q,old(r),i));
        }
    }
    result
}
}

verus! {
spec fn delivered<T>(start:&Rights<T>,out:Seq<(u8,*mut T,Tracked<RawBox<T>>)>,i:int)->bool {
    let id=out[i].0;
    &&& ids(start.bytes)[i]==id
    &&& start.owned.dom().contains(id)
    &&& out[i].2@==start.owned[id]
    &&& allocated(out[i].1,&out[i].2@)
}

fn drain<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>)
    -> (out:Vec<(u8,*mut T,Tracked<RawBox<T>>)>)
    requires ready(q,old(r)),
    ensures ready(q,final(r)), closed(final(r).bytes),len(final(r).bytes)==0,
        final(r).owned.dom()==Set::<u8>::empty(),
        out.len()==len(old(r).bytes),
        forall|i:int| 0<=i<out.len() ==> #[trigger] delivered(old(r),out@,i),
{
    shutdown(q,Tracked(&mut *r));
    let mut out=Vec::new();
    proof {
        projection(old(r).bytes);
        projection(r.bytes);
        assert(ids(old(r).bytes).no_duplicates());
    }
    loop
        invariant
            ready(q,r),closed(r.bytes),ready(q,old(r)),
            out.len()+len(r.bytes)==len(old(r).bytes),
            ids(old(r).bytes).len()==len(old(r).bytes),
            ids(r.bytes)==ids(old(r).bytes).skip(out.len() as int),
            forall|i:int| 0<=i<out.len() ==> #[trigger] delivered(old(r),out@,i),
            forall|id:u8| #[trigger] r.owned.dom().contains(id) ==>
                old(r).owned.dom().contains(id) && r.owned[id]==old(r).owned[id],
        decreases len(r.bytes),
    {
        let ghost before=r.bytes;
        let item=extract(q,Tracked(&mut *r),false,false);
        match item {
            Some((id,p,right))=>{
                let ghost earlier=out@;
                out.push((id,p,right));
                proof {
                    head_tail(before,r.bytes,id);
                    assert(ids(before)[0]==id);
                    vstd::seq_lib::lemma_seq_skip_index(ids(old(r).bytes),earlier.len() as int,0);
                    ids(old(r).bytes).lemma_seq_skip_skip(earlier.len() as int);
                    assert(ids(before).skip(1) =~= ids(r.bytes));
                    assert(ids(old(r).bytes)[earlier.len() as int]==id);
                    assert(ids(r.bytes) =~= ids(old(r).bytes).skip(out.len() as int));
                    assert forall|i:int| 0<=i<out.len() implies #[trigger] delivered(old(r),out@,i) by {
                        if i<earlier.len() { assert(delivered(old(r),earlier,i)); }
                    }
                }
            }
            None=>{
                proof {
                    projection(r.bytes);
                    assert(ids(r.bytes) =~= Seq::<u8>::empty());
                    assert(r.owned.dom() =~= Set::<u8>::empty()) by {
                        assert forall|id:u8| !#[trigger] r.owned.dom().contains(id) by {
                            if id<7 {
                                assert(correct_cell(q,r,id));
                                assert(!ids(r.bytes).to_set().contains(id));
                                assert(r.slots[id]!=Phase::Published);
                            }
                        }
                    }
                }
                return out;
            }
        }
    }
}
}

// The owner drains FIFO, then consumes the returned vector from its
// tail. Each element carries a distinct permission even when two
// zero-sized boxes have identical addresses.
verus! {
spec fn original<T>(r:&Rights<T>,j:int)->T {
    r.owned[ids(r.bytes)[j]].body.value()
}
fn reclaim<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>)->(out:Vec<T>)
    requires ready(q,old(r)),
    ensures ready(q,final(r)),closed(final(r).bytes),len(final(r).bytes)==0,
        final(r).owned.dom()==Set::<u8>::empty(),out.len()==len(old(r).bytes),
        forall|i:int| 0<=i<out.len() ==> #[trigger] out@[i]==original(old(r),out.len()-1-i),
{
    let mut batch=drain(q,Tracked(&mut *r));
    let mut out=Vec::<T>::new();
    while batch.len()>0
        invariant
            batch.len()+out.len()==len(old(r).bytes),
            forall|i:int| 0<=i<batch.len() ==> #[trigger] delivered(old(r),batch@,i),
            forall|i:int| 0<=i<out.len() ==> #[trigger] out@[i]==original(old(r),len(old(r).bytes)-1-i),
        decreases batch.len(),
    {
        let ghost before=batch@;
        let (_,p,right)=batch.pop().unwrap();
        assert(delivered(old(r),before,batch.len() as int));
        let value=box_extract!(p,consume(p,right)).unwrap();
        assert(value==original(old(r),batch.len() as int));
        out.push(value);
        assert forall|i:int| 0<=i<batch.len() implies #[trigger] delivered(old(r),batch@,i) by {
            assert(delivered(old(r),before,i));
        }
    }
    out
}
}

verus! {
// The caller supplies a value, not a pointer witness. Ownership of both
// the initialized memory and the receipt crosses the same acceptance cut.
fn offer_box<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,value:T,local:bool)
    ->(out:Result<u8,T>)
    requires ready(q,old(r)),
    ensures ready(q,final(r)),closed(final(r).bytes)==closed(old(r).bytes),
        out.is_ok()==(!closed(old(r).bytes) && old(r).bits.value()!=0),
        match out {
            Ok(id)=>id<7 && !old(r).owned.dom().contains(id)
                && final(r).owned.dom().contains(id) && final(r).owned[id].body.value()==value
                && final(r).owned.remove(id)==old(r).owned
                && id==choose_slot(old(r).bits.value()).0
                && final(r).bits.value()==choose_slot(old(r).bits.value()).1
                && final(r).word.value()==stamp(old(r).word.value(),if local {(id+128) as u8} else {id})
                && contents(final(r).bytes)==contents(old(r).bytes).push(if local {(id+128) as u8} else {id}),
            Err(v)=>v==value && final(r).owned==old(r).owned && final(r).bytes==old(r).bytes
                && final(r).bits.value()==old(r).bits.value(),
        },
{
    let (p,token)=pack(value);
    match insert(q,Tracked(&mut *r),p,token,local) {
        Ok(id)=>{
            assert(r.owned.remove(id) =~= old(r).owned);
            Ok(id)
        },
        Err(right)=>Err(consume(p,right)),
    }
}
}

verus! {
spec fn occupied_value<T>(r:&Rights<T>,id:u8)->Option<T> {
    if r.owned.dom().contains(id) {Some(r.owned[id].body.value())} else {None}
}

// No mask value or FIFO state is needed once the caller owns every
// physical cell and there are no outstanding reservations or claims.
spec fn destructible<T>(q:&Pool<T>,r:&Rights<T>)->bool {
    &&& q.cells.len()==7
    &&& forall|i:u8| i<7 ==> #[trigger] correct_cell(q,r,i)
    &&& forall|i:u8| #[trigger] r.owned.dom().contains(i) ==> i<7
}

// Exclusive drop traverses physical cells in array order, even if
// queue closure and FIFO drain were never requested. No pointer or
// weak event is supplied to the SC exchange.
fn dispose_pool<T>(q:Pool<T>,Tracked(r):Tracked<Rights<T>>)->(out:Vec<Option<T>>)
    requires destructible(&q,&r),
    ensures out.len()==7,
        forall|i:int| 0<=i<7 ==> #[trigger] out@[i]==occupied_value(&r,i as u8),
{
    assert forall|id:u8| id<7 implies #[trigger] r.cells.dom().contains(id) by {
        assert(correct_cell(&q,&r,id));
    }
    let tracked mut cells=r.cells;
    let tracked mut pending=r.owned;
    let mut values=Vec::new();
    while values.len()<7
        invariant destructible(&q,&r),values.len()<=7,
            forall|i:int| 0<=i<values.len() ==> #[trigger] values@[i]==occupied_value(&r,i as u8),
            forall|id:u8| values.len()<=id<7 ==> #[trigger] cells.dom().contains(id) && cells[id]==r.cells[id],
            forall|id:u8| #[trigger] pending.dom().contains(id)==(values.len()<=id && r.owned.dom().contains(id)),
            forall|id:u8| #[trigger] pending.dom().contains(id) ==> pending[id]==r.owned[id],
        decreases 7-values.len(),
    {
        let id=values.len() as u8;
        assert(correct_cell(&q,&r,id));
        assert(cells.dom().contains(id));
        let tracked mut perm=cells.tracked_remove(id);
        let claimed=box_swap!(take q.cells[id as usize],T,sc verus_exec_expr!(Tracked(&mut perm)));
        assert(claimed==r.cells[id].value());
        assert(perm.value()==core::ptr::null_mut::<T>());
        assert((claimed.addr()!=0)==pending.dom().contains(id));
        let item=box_extract!(claimed,verus_exec_expr!({
            let tracked raw=pending.tracked_remove(id);
            consume(claimed,Tracked(raw))
        }));
        assert(item==occupied_value(&r,id));
        values.push(item);
    }
    assert(pending.dom() =~= Set::<u8>::empty());
    values
}
}

verus! {
// The successful thief owns the transferred allocation. Reclaim it
// immediately with the receipt returned by the selected slot exchange.
fn thief_reclaim<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,oldest:bool)
    ->(out:Option<(u8,T)>)
    requires ready(q,old(r)),
    ensures ready(q,final(r)),closed(final(r).bytes)==closed(old(r).bytes),
        match out {
            None=>blocked(old(r).bytes) && final(r).bytes==old(r).bytes && final(r).owned==old(r).owned,
            Some((id,v))=>occupied_value(old(r),id)==Some(v)
                && final(r).owned==old(r).owned.remove(id)
                && (if oldest {matched_oldest(old(r).bytes,final(r).bytes,id)}
                    else {matched(old(r).bytes,final(r).bytes,id,true)})
                && len(final(r).bytes)+1==len(old(r).bytes),
        },
{
    match extract(q,Tracked(&mut *r),true,oldest) {
        None=>None,
        Some((id,p,receipt))=>{
            let value=box_extract!(p,consume(p,receipt)).unwrap();
            Some((id,value))
        }
    }
}
}

verus! {
fn retry_box<T>(q:&Pool<T>,Tracked(r):Tracked<&mut Rights<T>>,value:T,local:bool)
    ->(out:(u8,T))
    requires ready(q,old(r)),old(r).bits.value()==0,len(old(r).bytes)==7,!closed(old(r).bytes),
    ensures ready(q,final(r)),final(r).bits.value()==0,len(final(r).bytes)==7,
        out.0<7,out.0==ids(old(r).bytes)[0],occupied_value(old(r),out.0)==Some(out.1),
        occupied_value(final(r),out.0)==Some(value),
        final(r).owned.remove(out.0)==old(r).owned.remove(out.0),
        contents(final(r).bytes)==contents(old(r).bytes).remove(0).push(
            if local {(out.0+128) as u8} else {out.0}),
{
    let (p,token)=pack(value);
    let Err(returned)=insert(q,Tracked(&mut *r),p,token,local) else {assert(false);unreachable!()};
    let (id,prior,receipt)=extract(q,Tracked(&mut *r),false,false).unwrap();
    proof {
        projection(old(r).bytes);
        assert(contents(old(r).bytes)[0]==old(r).bytes[0]);
        assert(id==ids(old(r).bytes)[0]);
        assert(receipt@==old(r).owned[id]);
        sole_return(id);
        assert((0u8|(1u8<<id))==(1u8<<id)) by(bit_vector);
        assert(r.bits.value()==1u8<<id);
    }
    let Ok(selected)=insert(q,Tracked(&mut *r),p,returned,local) else {assert(false);unreachable!()};
    assert(selected==id);
    assert(r.owned.remove(id) =~= old(r).owned.remove(id));
    assert(r.owned[id]==token@);
    let old_value=box_extract!(prior,consume(prior,receipt)).unwrap();
    (id,old_value)
}
}
