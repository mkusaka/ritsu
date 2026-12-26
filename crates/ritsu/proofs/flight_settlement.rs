// Retire one position in a frozen batch under exclusive access. All
// other live positions retain their descriptor and loan permissions.
include!("flight_descriptor.rs");
mod ledger {
    include!("ring_settlement.rs");
    verus! {
    pub(super) fn settle_frame<T>(live:&[Option<T>],exited:bool,slots:usize,available:&mut usize,
        Ghost(other):Ghost<nat>)->(out:Option<usize>)
        requires *old(available)+slots+other<=usize::MAX,
        ensures if exited && (forall|j:int|0<=j<live.len() ==> (#[trigger] live@[j]).is_none()) {
            out.is_none() && *final(available)==*old(available)+slots
        } else {out==Some(slots) && *final(available)==*old(available)},
    {
        let mut charge=Some(slots);
        batch(available,&mut charge,exited,live,Ghost(other));
        charge
    }
    }
}

verus! {
fn framed_flight<F,T,W>(frame:&mut Vec<Option<FlightRight<Paired<F,T>>>>,
    file:F,b:Loan<T>,n:usize,pending:usize,id:u64,
    submitted:bool,events:Vec<(u64,i32)>,storage:&mut Vec<Vec<u8>>,
    q:&mut BTreeMap<u128,W>,free:&mut usize,Ghost(s):Ghost<nat>,
    exited:bool,slots:usize,available:&mut usize,Ghost(other):Ghost<nat>)
    ->(out:(bool,Option<(F,T,Option<(u128,W)>)>,Option<usize>))
    requires size_of::<Paired<F,T>>() > 0,
        old(frame).len()==n, old(frame)@[(id%256) as int].is_none(),
        id<u64::MAX,id%256<n<=slots<=256,old(storage).len()<usize::MAX,
        btree_map_wf(old(q)),old(storage)@.len()==*old(free)+s,
        *old(available)+slots+other<=usize::MAX,
    ensures out.1.is_some() <==> (id%256>=consumed_prefix_spec(n,pending) ||
            terminal(events@,id,pending,submitted)),
        out.0==out.1.is_none(),
        final(frame).len()==n,
        forall|j:int|0<=j<n && j!=id%256 ==> #[trigger] final(frame)@[j]==old(frame)@[j],
        final(frame)@[(id%256) as int].is_some()==out.0,
        if exited && (forall|j:int|0<=j<n ==> (#[trigger] final(frame)@[j]).is_none()) {
            out.2.is_none() && *final(available)==*old(available)+slots
        } else {out.2==Some(slots) && *final(available)==*old(available)},
        match final(frame)@[(id%256) as int] {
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
    let pending_here=live.is_some();
    let index=data_index(id);
    frame.set(index,live);
    let empty=Vec::new();
    let visible=if cfg!(early_refund_control) && !pending_here { empty.as_slice() } else {frame.as_slice()};
    let charge=ledger::settle_frame(visible,exited,slots,available,Ghost(other));
    (pending_here,returned,charge)
}
}
