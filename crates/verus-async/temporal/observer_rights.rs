// Linear ownership for nonempty observer slots. The outer Option is
// membership of the ticket, the inner one presence of a Waker.
verus! {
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

// Executable cuts return the ticket of the selected callback. Reconstruct
// its permission using this ticket only, independently of the other map.
proof fn forward_right<W>(before:Slots<W>,after:Slots<W>,tracked r:&mut WakeRights<W>,
    selected:Option<(u128,Option<PPtr<W>>)>)->(tracked out:Observer<W>)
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
    key:Option<u128>,incoming:Option<Option<PPtr<W>>>,tracked gift:Observer<W>,
    retired:Option<Option<PPtr<W>>>,selected:Option<(u128,Option<PPtr<W>>)>)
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

spec fn changed_key<W>(before:Slots<W>,key:Option<u128>,incoming:Option<Option<PPtr<W>>>)->bool {
    key.is_some() && (before.contains_key(key.unwrap()) || incoming.is_some())
}

fn apply_change<W>(Ghost(before):Ghost<Slots<W>>,Ghost(after):Ghost<Slots<W>>,
    Tracked(rights):Tracked<&mut WakeRights<W>>,Ghost(key):Ghost<Option<u128>>,
    Ghost(incoming):Ghost<Option<Option<PPtr<W>>>>,Tracked(gift):Tracked<Observer<W>>,
    retired:Option<Option<PPtr<W>>>,wake:Option<(u128,Option<PPtr<W>>)>)
    ->(out:(Option<W>,Option<W>))
    requires witnesses(before,*old(rights)),watch_change(before,after,key,incoming,retired,wake),
        backed_observer(incoming,gift),
    ensures witnesses(after,*final(rights)),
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

tracked struct Book<W> {
    tracked readers:WakeRights<W>,
    tracked writers:WakeRights<W>,
}

spec fn recorded<T,W>(q:&Channel<PPtr<T>,Option<PPtr<W>>>,s:&Session<T>,b:&Book<W>)->bool {
    coupled(q,s) && witnesses(q.readers@,b.readers) && witnesses(q.writers@,b.writers)
}
proof fn new_book<T,W>(q:&Channel<PPtr<T>,Option<PPtr<W>>>,s:&Session<T>)->(tracked b:Book<W>)
    requires coupled(q,s),q.readers@.is_empty(),q.writers@.is_empty(),
    ensures recorded(q,s,&b),b.readers.is_empty(),b.writers.is_empty(),
{
    assert(q.readers@.dom().filter(|k:u128|q.readers@[k].is_some()) =~= Set::empty());
    assert(q.writers@.dom().filter(|k:u128|q.writers@[k].is_some()) =~= Set::empty());
    Book{readers:Map::tracked_empty(),writers:Map::tracked_empty()}
}

fn observed_write<T,W>(q:&mut Channel<PPtr<T>,Option<PPtr<W>>>,Tracked(s):Tracked<&mut Session<T>>,
    Tracked(b):Tracked<&mut Book<W>>,state:&mut Suspended<PPtr<T>,true>,Tracked(h):Tracked<Token<PPtr<T>>>,
    waker:W)
    ->(out:(Option<Result<(),T>>,Tracked<Option<Token<PPtr<T>>>>,Option<W>,Option<W>,Option<W>))
    requires recorded(old(q),old(s),old(b)),bound_token(&old(s).writes,&h,old(state)),
        may_poll(old(q).writers@,old(state).role.ticket,old(q).wn,old(q).closed,old(q).fifo@.len(),old(q).limit,true),
    ensures recorded(final(q),final(s),final(b)),
        out.0.is_some()==out.1@.is_none(),
        out.0.is_some() ==> out.2==Some(waker),
        out.0.is_some() && out.0.unwrap().is_err() ==> out.0==Some(Err::<(),T>(old(s).rights.private[h.key()].value())),
        out.0.is_none() ==> ({
            let k=final(state).role.ticket.unwrap();
            &&& bound_token(&final(s).writes,&out.1@.unwrap(),final(state))
            &&& final(b).writers.contains_key(k) && final(b).writers[k].value()==waker
            &&& out.2==value_of(right_at(old(b).writers,k))
            &&& out.3.is_none() && out.4.is_none()
        }),
{
    let (p,Tracked(owner))=PPtr::new(waker);
    let (reply,token,retired,reader,writer)=write_poll(q,Tracked(&mut *s),state,Tracked(h),Some(p),true);
    let (unused,selected)=apply_change(Ghost(old(q).writers@),Ghost(q.writers@),Tracked(&mut b.writers),
        Ghost(state.role.ticket),Ghost(Some(Some(p))),Tracked(Some(owner)),retired,writer);
    let (_,other)=apply_change(Ghost(old(q).readers@),Ghost(q.readers@),Tracked(&mut b.readers),
        Ghost(None),Ghost(None),Tracked(None),None,reader);
    (reply,token,unused,other,selected)
}

fn observed_read<T,W>(q:&mut Channel<PPtr<T>,Option<PPtr<W>>>,Tracked(s):Tracked<&mut Session<T>>,
    Tracked(b):Tracked<&mut Book<W>>,state:&mut Suspended<(),false>,Tracked(h):Tracked<Token<()>>,
    waker:W)
    ->(out:(Option<Option<T>>,Tracked<Option<Token<()>>>,Option<W>,Option<W>))
    requires recorded(old(q),old(s),old(b)),bound_token(&old(s).reads,&h,old(state)),
        may_poll(old(q).readers@,old(state).role.ticket,old(q).rn,old(q).closed,old(q).fifo@.len(),old(q).limit,false),
    ensures recorded(final(q),final(s),final(b)),
        out.0.is_some()==out.1@.is_none(),out.0.is_some() ==> out.2==Some(waker),
        out.0.is_some() ==> out.0.unwrap()==if old(s).rights.fifo.len()==0 {None}
            else {Some(old(s).rights.fifo[0].value())},
        out.0.is_none() ==> ({
            let k=final(state).role.ticket.unwrap();
            &&& bound_token(&final(s).reads,&out.1@.unwrap(),final(state))
            &&& final(b).readers.contains_key(k) && final(b).readers[k].value()==waker
            &&& out.2==value_of(right_at(old(b).readers,k))
            &&& out.3.is_none()
        }),
{
    let (p,Tracked(owner))=PPtr::new(waker);
    let (reply,token,retired,writer)=read_poll(q,Tracked(&mut *s),state,Tracked(h),Some(p));
    let (unused,_)=apply_change(Ghost(old(q).readers@),Ghost(q.readers@),Tracked(&mut b.readers),
        Ghost(state.role.ticket),Ghost(Some(Some(p))),Tracked(Some(owner)),retired,None);
    let (_,other)=apply_change(Ghost(old(q).writers@),Ghost(q.writers@),Tracked(&mut b.writers),
        Ghost(None),Ghost(None),Tracked(None),None,writer);
    (reply,token,unused,other)
}
}

verus! {
spec fn withdrawn<W>(rights:WakeRights<W>,ticket:Option<u128>)->Option<W> {
    match ticket {Some(k)=>value_of(right_at(rights,k)),None=>None}
}

fn observed_drop_write<T,W>(q:&mut Channel<PPtr<T>,Option<PPtr<W>>>,Tracked(s):Tracked<&mut Session<T>>,
    Tracked(b):Tracked<&mut Book<W>>,state:Suspended<PPtr<T>,true>,Tracked(h):Tracked<Token<PPtr<T>>>)
    ->(out:(T,Option<W>,Option<W>))
    requires recorded(old(q),old(s),old(b)),bound_token(&old(s).writes,&h,&state),
    ensures recorded(final(q),final(s),final(b)),out.0==old(s).rights.private[h.key()].value(),
        out.1==withdrawn(old(b).writers,state.role.ticket),out.1.is_some() ==> out.2.is_none(),
        final(b).readers==old(b).readers,
{
    let ghost key=state.role.ticket;
    let (value,removed,wake)=withdraw_writer(q,Tracked(&mut *s),state,Tracked(h));
    let (retired,forward)=apply_change(Ghost(old(q).writers@),Ghost(q.writers@),Tracked(&mut b.writers),
        Ghost(key),Ghost(None),Tracked(None),removed,wake);
    proof { if let Some(k)=key {
        if !old(q).writers@.contains_key(k) {assert(!old(b).writers.contains_key(k));}
    } }
    (value,retired,forward)
}

fn observed_drop_read<T,W>(q:&mut Channel<PPtr<T>,Option<PPtr<W>>>,Tracked(s):Tracked<&mut Session<T>>,
    Tracked(b):Tracked<&mut Book<W>>,state:Suspended<(),false>,Tracked(h):Tracked<Token<()>>)
    ->(out:(Option<W>,Option<W>))
    requires recorded(old(q),old(s),old(b)),bound_token(&old(s).reads,&h,&state),
    ensures recorded(final(q),final(s),final(b)),
        out.0==withdrawn(old(b).readers,state.role.ticket),out.0.is_some() ==> out.1.is_none(),
        final(b).writers==old(b).writers,
{
    let ghost key=state.role.ticket;
    let (removed,wake)=withdraw_reader(q,Tracked(&mut *s),state,Tracked(h));
    let out=apply_change(Ghost(old(q).readers@),Ghost(q.readers@),Tracked(&mut b.readers),
        Ghost(key),Ghost(None),Tracked(None),removed,wake);
    proof { if let Some(k)=key {
        if !old(q).readers@.contains_key(k) {assert(!old(b).readers.contains_key(k));}
    } }
    out
}

fn observed_drain<T,W>(q:&mut Channel<PPtr<T>,Option<PPtr<W>>>,Tracked(s):Tracked<&mut Session<T>>,
    Tracked(b):Tracked<&mut Book<W>>)->(out:(Vec<T>,Option<W>))
    requires recorded(old(q),old(s),old(b)),
    ensures recorded(final(q),final(s),final(b)),out.0@==view_values(old(s).rights.fifo),
        final(b).readers==old(b).readers,final(s).rights.fifo.len()==0,
{
    let (values,wake)=drain_session(q,Tracked(&mut *s));
    let (_,forward)=apply_change(Ghost(old(q).writers@),Ghost(q.writers@),Tracked(&mut b.writers),
        Ghost(None),Ghost(None),Tracked(None),None,wake);
    (values,forward)
}

// After sealing, the channel's new empty ownership book is independent
// of the dispatcher. Even a concurrent cancellation of every future
// cannot take an observer from that detached book.
fn observed_close<T,W>(pair:&mut Pair<T,Option<PPtr<W>>>,Tracked(b):Tracked<Book<W>>,kind:CloseKind)
    ->(out:(Callbacks<W>,Callbacks<W>,Option<Vec<T>>,bool,Tracked<Book<W>>,Tracked<Book<W>>))
    requires old(pair).valid(),recorded(&old(pair).channel,&old(pair).session@,&b),
    ensures final(pair).valid(),final(pair).channel.closed,
        recorded(&final(pair).channel,&final(pair).session@,&out.4@),
        out.4@.readers.is_empty(),out.4@.writers.is_empty(),
        out.5@==b,witnesses(out.0@,out.5@.readers),witnesses(out.1@,out.5@.writers),
        btree_map_wf(&out.0),btree_map_wf(&out.1),
        out.0@==old(pair).channel.readers@,out.1@==old(pair).channel.writers@,
        out.3==(kind!=CloseKind::Explicit),out.2.is_some() ==> out.3,
        out.2.is_some()==(kind==CloseKind::ConsumersGone),
        out.2.is_some() ==> out.2.unwrap()@==view_values(old(pair).session@.rights.fifo),
{
    let (r,w,values,guarded)=open_batch(pair,kind);
    let tracked fresh=new_book(&pair.channel,&pair.session@);
    (r,w,values,guarded,Tracked(fresh),Tracked(b))
}
}
