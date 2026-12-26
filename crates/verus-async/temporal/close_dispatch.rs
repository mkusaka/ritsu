include!("registered_observers.rs");
include!("../../ritsu/proofs/support/failure.rs");

// An ordered consuming BTreeMap iterator is projected as repeated minimum
// removal. The standard iterator and the Waker vtable remain trusted.
verus! {
type Callbacks<W> = BTreeMap<u128,PPtr<W>>;
fn open_batch<T,W>(pair:&mut Pair<T,PPtr<W>>,kind:CloseKind)
    ->(out:(Callbacks<W>,Callbacks<W>,Option<Vec<T>>,bool))
    requires old(pair).valid(),
    ensures final(pair).valid(),final(pair).channel.closed,
        btree_map_wf(&out.0),btree_map_wf(&out.1),
        out.0@==old(pair).channel.readers@,out.1@==old(pair).channel.writers@,
        out.3==(kind!=CloseKind::Explicit),out.2.is_some() ==> out.3,
        out.2.is_some()==(kind==CloseKind::ConsumersGone),
        out.2.is_some() ==> out.2.unwrap()@==view_values(old(pair).session@.rights.fifo),
{
    let (batch,values,guarded)=pair.close(kind);
    match batch {
        Some((r,w))=>(r,w,values,guarded),
        None=>(BTreeMap::new(),BTreeMap::new(),values,guarded),
    }
}

fn next_slot<W>(q:&mut Callbacks<W>,Tracked(r):Tracked<&mut WakeRights<W>>)
    ->(out:(u128,W))
    requires btree_map_wf(old(q)),!old(q)@.is_empty(),witnesses(old(q)@,*old(r)),
    ensures btree_map_wf(final(q)),witnesses(final(q)@,*final(r)),
        final(q)@==old(q)@.remove(out.0),old(q)@.contains_key(out.0),
        final(q)@.dom().len()+1==old(q)@.dom().len(),
        forall|k:u128| #[trigger] old(q)@.contains_key(k) ==> out.0<=k,
        *final(r)==old(r).remove(out.0),
        old(r).contains_key(out.0),out.1==old(r)[out.0].value(),
{
    let (k,entry)=extract(q).unwrap();
    assert(old(r).remove(k).dom() =~= q@.dom());
    let tracked owner=r.tracked_remove(k);
    (k,entry.into_inner(Tracked(owner)))
}

spec fn dispatch_view<W>(r:&Callbacks<W>,w:&Callbacks<W>,calling:bool,failed:bool,guarded:bool)->Dispatch {
    Dispatch{reads:r@.dom().len(),writes:w@.dom().len(),calling,failed,guarded}
}

spec fn smallest<W>(slots:Map<u128,W>,id:u128)->bool {
    forall|k:u128| #[trigger] slots.contains_key(k) ==> id<=k
}

fn pull<W>(r:&mut Callbacks<W>,w:&mut Callbacks<W>,
    Tracked(rr):Tracked<&mut WakeRights<W>>,Tracked(wr):Tracked<&mut WakeRights<W>>,
    Ghost(failed):Ghost<bool>,Ghost(guarded):Ghost<bool>)->(out:(u128,W))
    requires btree_map_wf(old(r)),btree_map_wf(old(w)),
        witnesses(old(r)@,*old(rr)),witnesses(old(w)@,*old(wr)),
        !old(r)@.is_empty() || !old(w)@.is_empty(),
    ensures btree_map_wf(final(r)),btree_map_wf(final(w)),
        witnesses(final(r)@,*final(rr)),witnesses(final(w)@,*final(wr)),
        dispatch_view(final(r),final(w),true,failed,guarded)
            ==advance_dispatch(dispatch_view(old(r),old(w),false,failed,guarded),false,true),
        ({
            let read=!old(r)@.is_empty();
            let slots=if read {old(r)@}else{old(w)@};
            let source=if read {*old(rr)}else{*old(wr)};
            &&& slots.contains_key(out.0)
            &&& smallest(slots,out.0)
            &&& source.contains_key(out.0)
            &&& out.1==source[out.0].value()
            &&& if read {
                final(r)@==old(r)@.remove(out.0) && final(w)@==old(w)@ &&
                *final(rr)==old(rr).remove(out.0) && *final(wr)==*old(wr)
            } else {
                final(w)@==old(w)@.remove(out.0) && final(r)@==old(r)@ &&
                *final(wr)==old(wr).remove(out.0) && *final(rr)==*old(rr)
            }
        }),
{
    if r.is_empty() {
        next_slot(w,Tracked(wr))
    } else {
        next_slot(r,Tracked(rr))
    }
}

proof fn no_wake_rights<W>(r:&Callbacks<W>,w:&Callbacks<W>,rr:WakeRights<W>,wr:WakeRights<W>,
    calling:bool,failed:bool,guarded:bool)
    requires witnesses(r@,rr),witnesses(w@,wr),work(dispatch_view(r,w,calling,failed,guarded))==0,
    ensures rr.is_empty(),wr.is_empty(),!calling,r@.is_empty(),w@.is_empty(),
{
    assert(rr.dom() =~= Set::<u128>::empty());
    assert(wr.dom() =~= Set::<u128>::empty());
}
}

include!("batch_service.rs");
include!("observer_rights.rs");
