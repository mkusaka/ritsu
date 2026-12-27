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
}

include!("batch_observers.rs");
include!("batch_service.rs");
include!("observer_rights.rs");
