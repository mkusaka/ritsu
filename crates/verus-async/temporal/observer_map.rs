// Linear ownership for nonempty observer slots. The outer Option is
// membership of the ticket, the inner one presence of a Waker.
verus! {
type WakeRights<W> = Map<u128,PointsTo<W>>;

spec fn witnesses<W>(m:Map<u128,Option<PPtr<W>>>,r:WakeRights<W>)->bool {
    &&& r.dom()==m.dom().filter(|k:u128|m[k].is_some())
    &&& forall|k:u128| #[trigger] r.contains_key(k) ==>
        r[k].is_init() && Some(r[k].pptr())==m[k]
}

type Slots<W>=Map<u128,Option<PPtr<W>>>;
type Observer<W>=Option<PointsTo<W>>;

spec fn backed_observer<W>(slot:Option<Option<PPtr<W>>>,right:Observer<W>)->bool {
    match right {
        Some(r)=>r.is_init() && slot==Some(Some(r.pptr())),
        None=>slot.is_none() || slot==Some(None::<PPtr<W>>),
    }
}

spec fn right_at<W>(r:WakeRights<W>,k:u128)->Observer<W> {
    if r.contains_key(k) {Some(r[k])} else {None}
}

spec fn selected_slot<W>(choice:Option<(u128,Option<PPtr<W>>)>)->Option<Option<PPtr<W>>> {
    match choice {Some((_,slot))=>Some(slot),None=>None}
}

proof fn take_right<W>(before:Slots<W>,tracked r:&mut WakeRights<W>,k:u128)
    ->(tracked out:Observer<W>)
    requires witnesses(before,*old(r)),
    ensures witnesses(before.remove(k),*final(r)),
        *final(r)==old(r).remove(k),out==right_at(*old(r),k),
        backed_observer(if before.contains_key(k) {Some(before[k])} else {None},out),
{
    assert(old(r).remove(k).dom() =~= before.remove(k).dom().filter(|i:u128|before.remove(k)[i].is_some()));
    if r.contains_key(k) {
        Some(r.tracked_remove(k))
    } else {
        assert(*r =~= old(r).remove(k));
        None
    }
}

proof fn install_right<W>(before:Slots<W>,tracked r:&mut WakeRights<W>,k:u128,
    slot:Option<PPtr<W>>,tracked gift:Observer<W>)
    requires witnesses(before,*old(r)),!before.contains_key(k),backed_observer(Some(slot),gift),
    ensures witnesses(before.insert(k,slot),*final(r)),right_at(*final(r),k)==gift,
        final(r).remove(k)==*old(r),
{
    assert(!r.contains_key(k));
    if let Some(owner)=gift { r.tracked_insert(k,owner); }
    let after=before.insert(k,slot);
    assert(r.dom() =~= after.dom().filter(|i:u128|after[i].is_some()));
    assert(r.remove(k) =~= *old(r));
}

fn resolve_observer<W>(entry:Option<Option<PPtr<W>>>,Tracked(owner):Tracked<Observer<W>>)
    ->(out:Option<W>)
    requires backed_observer(entry,owner),
    ensures out.is_some()==owner.is_some(),out.is_some() ==> out.unwrap()==owner.unwrap().value(),
{
    if let Some(Some(p))=entry {
        let tracked token=owner.tracked_unwrap();
        Some(p.into_inner(Tracked(token)))
    } else {None}
}
}

verus! {
spec fn value_of<W>(owner:Observer<W>)->Option<W> {
    match owner {Some(r)=>Some(r.value()),None=>None}
}

}
