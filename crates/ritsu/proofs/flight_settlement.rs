// Final occupied position in a frozen batch. The owner can exit before
// this observation. Other drivers keep their own reservations throughout.
include!("flight_descriptor.rs");
mod ledger {
    include!("ring_settlement.rs");
    verus! {
    pub(super) fn last<T>(remaining:&Option<T>,exited:bool,slots:usize,available:&mut usize,
        Ghost(other):Ghost<nat>)->(out:Option<usize>)
        requires *old(available)+slots+other<=usize::MAX,
        ensures if exited && remaining.is_none() {
            out.is_none() && *final(available)==*old(available)+slots
        } else {out==Some(slots) && *final(available)==*old(available)},
    {
        let mut charge=Some(slots);
        let mut live=Vec::<Option<&T>>::new();
        let r=remaining.as_ref();
        live.push(if cfg!(early_refund_control) {None} else {r});
        batch(available,&mut charge,exited,live.as_slice(),Ghost(other));
        if remaining.is_some() {
            assert(live@[0].is_some());
            assert(charge==Some(slots));
        }
        charge
    }
    }
}

verus! {
fn final_flight<F,T,W>(file:F,b:Loan<T>,n:usize,pending:usize,id:u64,
    submitted:bool,events:Vec<(u64,i32)>,storage:&mut Vec<Vec<u8>>,
    q:&mut BTreeMap<u128,W>,free:&mut usize,Ghost(s):Ghost<nat>,
    exited:bool,slots:usize,available:&mut usize,Ghost(other):Ghost<nat>)
    ->(out:(Option<FlightRight<Paired<F,T>>>,Option<(F,T,Option<(u128,W)>)>,Option<usize>))
    requires size_of::<Paired<F,T>>() > 0,
        id<u64::MAX,id%256<n<=slots<=256,old(storage).len()<usize::MAX,
        btree_map_wf(old(q)),old(storage)@.len()==*old(free)+s,
        *old(available)+slots+other<=usize::MAX,
    ensures out.1.is_some() <==> (id%256>=consumed_prefix_spec(n,pending) ||
            terminal(events@,id,pending,submitted)),
        out.0.is_some()==out.1.is_none(),
        if exited && out.1.is_some() {
            out.2.is_none() && *final(available)==*old(available)+slots
        } else {out.2==Some(slots) && *final(available)==*old(available)},
        match out.0 {
            Some(r)=>holds(r,r.bytes@.value()) && intact(r.bytes@.value(),file,b)
                && final(storage)@==old(storage)@ && *final(free)==*old(free) && final(q)@==old(q)@,
            None=>out.1.unwrap().0==file && out.1.unwrap().1==b.owner
                && final(storage)@.len()==*final(free)+s+(if out.1.unwrap().2.is_some(){1int}else{0int})
                && final(storage)@.len()==old(storage)@.len()+1
                && final(storage)@.drop_last()==old(storage)@
                && final(storage)@.last().len()==b.data.len()
                && forall|j:int|0<=j<b.data.len() ==> #[trigger] final(storage)@.last()@[j]==0,
        },
{
    let result=retire(file,b,n,pending,id,submitted,events,storage,q,free,Ghost(s));
    let (live,returned)=match result {
        Err(r)=>(Some(r),None),
        Ok(v)=>(None,Some(v)),
    };
    let charge=ledger::last(&live,exited,slots,available,Ghost(other));
    (live,returned,charge)
}
}
