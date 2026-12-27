// Resolve a detached callback using the same ticket-indexed book
// as the temporal close client. Never inspect the opposite-side book.
verus! {
spec fn remaining_rights<W>(rights:WakeRights<W>,slot:Option<(u128,PPtr<W>)>)->WakeRights<W> {
    match slot {Some((id,_))=>rights.remove(id),None=>rights}
}
spec fn delivered_value<W>(rights:WakeRights<W>,slot:Option<(u128,PPtr<W>)>)->Option<W> {
    match slot {Some((id,_))=>value_of(right_at(rights,id)),None=>None}
}

fn take_callback<W>(Ghost(before):Ghost<Slots<W>>,Ghost(after):Ghost<Slots<W>>,
    Tracked(rights):Tracked<&mut WakeRights<W>>,slot:Option<(u128,PPtr<W>)>)
    ->(out:Option<W>)
    requires witnesses(before,*old(rights)),removal(before,after,slot),
    ensures witnesses(after,*final(rights)),*final(rights)==remaining_rights(*old(rights),slot),
        out==delivered_value(*old(rights),slot),out.is_some()==slot.is_some(),
{
    let tracked own=forward_right(before,after,rights,slot);
    let entry=match slot {Some((_,ptr))=>Some(ptr),None=>None};
    resolve_observer(entry,Tracked(own))
}

// Admission may install the caller and forward an older peer in the
// same poll. Keep the intermediate map so each move has one owner.
spec fn poll_change<W>(before:Map<u128,W>,after:Map<u128,W>,key:Option<u128>,
    supplied:W,retired:Option<W>,forward:Option<(u128,W)>)->bool {
    match key {
        None=>after==before && retired==Some(supplied) && forward.is_none(),
        Some(id)=>{
            let middle=before.insert(id,supplied);
            &&& watch_change(before,middle,key,Some(supplied),retired,None)
            &&& removal(middle,after,forward)
            &&& forward.is_some() ==> !before.contains_key(id) && forward.unwrap().0<id
        },
    }
}

fn install_after_poll<W>(Ghost(before):Ghost<Slots<W>>,Ghost(after):Ghost<Slots<W>>,
    Tracked(book):Tracked<&mut WakeRights<W>>,Ghost(id):Ghost<u128>,
    ptr:PPtr<W>,Tracked(own):Tracked<PointsTo<W>>,retired:Option<PPtr<W>>,
    forward:Option<(u128,PPtr<W>)>)->(out:(Option<W>,Option<W>))
    requires witnesses(before,*old(book)),own.is_init(),own.pptr()==ptr,
        poll_change(before,after,Some(id),ptr,retired,forward),
    ensures witnesses(after,*final(book)),final(book).contains_key(id),
        final(book)[id].value()==own.value(),
        out.0==value_of(right_at(*old(book),id)),
        out.1==delivered_value(*old(book),forward),out.1.is_some()==forward.is_some(),
        forward.is_some() ==> forward.unwrap().0<id && out.0.is_none(),
        final(book).remove(id)==remaining_rights(*old(book),forward).remove(id),
{
    let ghost chosen=forward;
    let ghost middle=before.insert(id,ptr);
    let (stale,_)=apply_change(Ghost(before),Ghost(middle),Tracked(&mut *book),
        Ghost(Some(id)),Ghost(Some(ptr)),Tracked(Some(own)),retired,None);
    let ghost updated=*book;
    let wake_peer=take_callback(Ghost(middle),Ghost(after),Tracked(&mut *book),forward);
    proof {
        assert(updated.contains_key(id));
        if let Some((k,_))=chosen {
            assert(k<id);
            assert(!old(book).contains_key(id));
            assert(updated.remove(id)==old(book).remove(id));
            assert(updated.remove(id).contains_key(k));
            assert(old(book).remove(id).contains_key(k));
            assert(updated.remove(id)[k]==updated[k]);
            assert(old(book).remove(id)[k]==old(book)[k]);
            assert(updated[k]==old(book)[k]);
            assert(right_at(updated,k)==right_at(*old(book),k));
            assert(*book==updated.remove(k));
            assert(book.remove(id) =~= updated.remove(id).remove(k));
            assert(updated.remove(id).remove(k)==old(book).remove(id).remove(k));
            assert(old(book).remove(id).remove(k) =~= old(book).remove(k).remove(id));
        }
        assert(book.contains_key(id));
        assert(book[id]==updated[id]);
    }
    (stale,wake_peer)
}
}
