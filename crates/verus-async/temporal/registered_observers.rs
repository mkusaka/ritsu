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

verus! {
// Executable cuts return the ticket of the selected callback. Reconstruct
// its permission using this ticket only, independently of the other map.
proof fn forward_right<W>(before:Slots<W>,after:Slots<W>,tracked r:&mut WakeRights<W>,
    selected:Option<(u128,PPtr<W>)>)->(tracked out:Observer<W>)
    requires witnesses(before,*old(r)),removal(before,after,selected),
    ensures witnesses(after,*final(r)),backed_observer(selected_slot(selected),out),
        match selected {
            Some((k,_))=>out==right_at(*old(r),k) && *final(r)==old(r).remove(k),
            None=>out.is_none() && *final(r)==*old(r),
        },
{
    match selected {
        Some((k,_))=>take_right(before,r,k),
        None=>None,
    }
}

proof fn exchange_right<W>(before:Slots<W>,after:Slots<W>,tracked r:&mut WakeRights<W>,
    key:Option<u128>,incoming:Option<PPtr<W>>,tracked gift:Observer<W>,
    retired:Option<PPtr<W>>,selected:Option<(u128,PPtr<W>)>)
    ->(tracked out:(Observer<W>,Observer<W>))
    requires witnesses(before,*old(r)),watch_change(before,after,key,incoming,retired,selected),
        backed_observer(incoming,gift),
    ensures witnesses(after,*final(r)),backed_observer(retired,out.0),
        backed_observer(selected_slot(selected),out.1),
        key.is_none() ==> out.0==gift,
        if key.is_some() && (before.contains_key(key.unwrap()) || incoming.is_some()) {
            let k=key.unwrap();
            &&& right_at(*final(r),k)==gift
            &&& out.0==right_at(*old(r),k)
            &&& final(r).remove(k)==old(r).remove(k)
            &&& out.1.is_none()
        } else {
            match selected {
                Some((k,_))=>out.1==right_at(*old(r),k) && *final(r)==old(r).remove(k),
                None=>out.1.is_none() && *final(r)==*old(r),
            }
        },
{
    if let Some(k)=key {
        if before.contains_key(k) || incoming.is_some() {
            let tracked previous=take_right(before,r,k);
            if let Some(slot)=incoming {
                install_right(before.remove(k),r,k,slot,gift);
                assert(before.remove(k).insert(k,slot) =~= after);
            } else {
                assert(r.remove(k) =~= old(r).remove(k));
            }
            return (previous,None);
        }
    }
    (gift,forward_right(before,after,r,selected))
}

spec fn changed_key<W>(before:Slots<W>,key:Option<u128>,incoming:Option<PPtr<W>>)->bool {
    key.is_some() && (before.contains_key(key.unwrap()) || incoming.is_some())
}

fn apply_change<W>(Ghost(before):Ghost<Slots<W>>,Ghost(after):Ghost<Slots<W>>,
    Tracked(rights):Tracked<&mut WakeRights<W>>,Ghost(key):Ghost<Option<u128>>,
    Ghost(incoming):Ghost<Option<PPtr<W>>>,Tracked(gift):Tracked<Observer<W>>,
    retired:Option<PPtr<W>>,wake:Option<(u128,PPtr<W>)>)
    ->(out:(Option<W>,Option<W>))
    requires witnesses(before,*old(rights)),watch_change(before,after,key,incoming,retired,wake),
        backed_observer(incoming,gift),
    ensures witnesses(after,*final(rights)),out.0.is_some()==retired.is_some(),out.1.is_some()==wake.is_some(),
        if changed_key(before,key,incoming) {
            let k=key.unwrap();
            &&& out.0==value_of(right_at(*old(rights),k))
            &&& out.1.is_none()
            &&& final(rights).remove(k)==old(rights).remove(k)
            &&& right_at(*final(rights),k)==gift
        } else {
            &&& out.0==value_of(gift)
            &&& match wake {
                Some((k,_))=>out.1==value_of(right_at(*old(rights),k)) && *final(rights)==old(rights).remove(k),
                None=>out.1.is_none() && *final(rights)==*old(rights),
            }
        },
{
    let tracked (old_slot,forward)=exchange_right(before,after,rights,key,incoming,gift,retired,wake);
    let old_waker=resolve_observer(retired,Tracked(old_slot));
    let selected=match wake { Some((_,slot))=>Some(slot),None=>None };
    let next=resolve_observer(selected,Tracked(forward));
    (old_waker,next)
}
}
