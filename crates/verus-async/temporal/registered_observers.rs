// RegisteredTickets are populated only during a poll. The permission
// domain therefore matches every ticket, including the detached batch.
verus! {
type WakeRights<W>=Map<u128,PointsTo<W>>;
type Slots<W>=Map<u128,PPtr<W>>;
type Observer<W>=Option<PointsTo<W>>;

spec fn witnesses<W>(m:Slots<W>,r:WakeRights<W>)->bool {
    &&& r.dom()==m.dom()
    &&& forall|k:u128| #[trigger] r.contains_key(k) ==> r[k].is_init() && r[k].pptr()==m[k]
}
spec fn backed_observer<W>(slot:Option<PPtr<W>>,right:Observer<W>)->bool {
    match right {
        Some(r)=>r.is_init() && slot==Some(r.pptr()),
        None=>slot.is_none(),
    }
}
spec fn right_at<W>(r:WakeRights<W>,k:u128)->Observer<W> {
    if r.contains_key(k) {Some(r[k])} else {None}
}
spec fn selected_slot<W>(choice:Option<(u128,PPtr<W>)>)->Option<PPtr<W>> {
    match choice {Some((_,slot))=>Some(slot),None=>None}
}
spec fn value_of<W>(owner:Observer<W>)->Option<W> {
    match owner {Some(r)=>Some(r.value()),None=>None}
}

proof fn take_right<W>(before:Slots<W>,tracked r:&mut WakeRights<W>,k:u128)
    ->(tracked out:Observer<W>)
    requires witnesses(before,*old(r)),
    ensures witnesses(before.remove(k),*final(r)),
        *final(r)==old(r).remove(k),out==right_at(*old(r),k),
        backed_observer(if before.contains_key(k) {Some(before[k])} else {None},out),
{
    assert(old(r).remove(k).dom() =~= before.remove(k).dom());
    if r.contains_key(k) {Some(r.tracked_remove(k))}
    else {assert(*r =~= old(r).remove(k));None}
}

proof fn install_right<W>(before:Slots<W>,tracked r:&mut WakeRights<W>,k:u128,
    slot:PPtr<W>,tracked gift:Observer<W>)
    requires witnesses(before,*old(r)),!before.contains_key(k),backed_observer(Some(slot),gift),
    ensures witnesses(before.insert(k,slot),*final(r)),right_at(*final(r),k)==gift,
        final(r).remove(k)==*old(r),
{
    r.tracked_insert(k,gift.tracked_unwrap());
    assert(r.dom() =~= before.insert(k,slot).dom());
    assert(r.remove(k) =~= *old(r));
}

fn resolve_observer<W>(entry:Option<PPtr<W>>,Tracked(owner):Tracked<Observer<W>>)
    ->(out:Option<W>)
    requires backed_observer(entry,owner),
    ensures out.is_some()==owner.is_some(),out.is_some() ==> out.unwrap()==owner.unwrap().value(),
{
    if let Some(p)=entry {Some(p.into_inner(Tracked(owner.tracked_unwrap())))}
    else {None}
}
}
