verus! {
tracked struct Book<W> {
    tracked readers:WakeRights<W>,
    tracked writers:WakeRights<W>,
}

spec fn recorded<T,W>(q:&Channel<PPtr<T>,PPtr<W>>,s:&Session<T>,b:&Book<W>)->bool {
    coupled(q,s) && witnesses(q.readers@,b.readers) && witnesses(q.writers@,b.writers)
}
proof fn new_book<T,W>(q:&Channel<PPtr<T>,PPtr<W>>,s:&Session<T>)->(tracked b:Book<W>)
    requires coupled(q,s),q.readers@.is_empty(),q.writers@.is_empty(),
    ensures recorded(q,s,&b),b.readers.is_empty(),b.writers.is_empty(),
{
    assert(q.readers@.dom() =~= Set::empty());
    assert(q.writers@.dom() =~= Set::empty());
    Book{readers:Map::tracked_empty(),writers:Map::tracked_empty()}
}

fn observed_write<T,W>(q:&mut Channel<PPtr<T>,PPtr<W>>,Tracked(s):Tracked<&mut Session<T>>,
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
    let (reply,token,retired,reader,writer)=write_poll(q,Tracked(&mut *s),state,Tracked(h),p,true);
    let (unused,selected)=apply_change(Ghost(old(q).writers@),Ghost(q.writers@),Tracked(&mut b.writers),
        Ghost(state.role.ticket),Ghost(Some(p)),Tracked(Some(owner)),retired,writer);
    let (_,other)=apply_change(Ghost(old(q).readers@),Ghost(q.readers@),Tracked(&mut b.readers),
        Ghost(None),Ghost(None),Tracked(None),None,reader);
    (reply,token,unused,other,selected)
}

fn observed_read<T,W>(q:&mut Channel<PPtr<T>,PPtr<W>>,Tracked(s):Tracked<&mut Session<T>>,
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
    let (reply,token,retired,writer)=read_poll(q,Tracked(&mut *s),state,Tracked(h),p);
    let (unused,_)=apply_change(Ghost(old(q).readers@),Ghost(q.readers@),Tracked(&mut b.readers),
        Ghost(state.role.ticket),Ghost(Some(p)),Tracked(Some(owner)),retired,None);
    let (_,other)=apply_change(Ghost(old(q).writers@),Ghost(q.writers@),Tracked(&mut b.writers),
        Ghost(None),Ghost(None),Tracked(None),None,writer);
    (reply,token,unused,other)
}
}

verus! {
spec fn withdrawn<W>(rights:WakeRights<W>,ticket:Option<u128>)->Option<W> {
    match ticket {Some(k)=>value_of(right_at(rights,k)),None=>None}
}

fn observed_drop_write<T,W>(q:&mut Channel<PPtr<T>,PPtr<W>>,Tracked(s):Tracked<&mut Session<T>>,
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

fn observed_drop_read<T,W>(q:&mut Channel<PPtr<T>,PPtr<W>>,Tracked(s):Tracked<&mut Session<T>>,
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

fn observed_drain<T,W>(q:&mut Channel<PPtr<T>,PPtr<W>>,Tracked(s):Tracked<&mut Session<T>>,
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
fn observed_close<T,W>(pair:&mut Pair<T,PPtr<W>>,Tracked(b):Tracked<Book<W>>,kind:CloseKind)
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

verus! {
// Keep the old book separate from live registrations until every
// detached reader and writer has surrendered its permission. Values
// discarded on the consumer path stay owned throughout callback delivery.
fn close_and_dispatch<T,W,F,A:Fn(W)->Option<F> + Copy,D:Fn(F)>(
    pair:&mut Pair<T,PPtr<W>>,Tracked(b):Tracked<Book<W>>,kind:CloseKind,invoke:A,dispose:D)
    ->(out:(Tracked<Book<W>>,Option<Vec<T>>,Option<F>,Ghost<ReceiptLog<F>>,Ghost<Option<VisitKey>>))
    requires old(pair).valid(),recorded(&old(pair).channel,&old(pair).session@,&b),
        forall|observer:W| #[trigger] invoke.requires((observer,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
    ensures final(pair).valid(),final(pair).channel.closed,
        recorded(&final(pair).channel,&final(pair).session@,&out.0@),
        out.0@.readers.is_empty(),out.0@.writers.is_empty(),
        out.1.is_some()==(kind==CloseKind::ConsumersGone),
        out.1.is_some() ==> out.1.unwrap()@==view_values(old(pair).session@.rights.fifo),
        out.1.is_some() ==> out.2.is_none(),
        recorded_visits(b.readers,out.0@.readers,true,out.3@,invoke),
        recorded_visits(b.writers,out.0@.writers,false,out.3@,invoke),
        out.3@.dom().len()==b.readers.dom().len()+b.writers.dom().len(),
        call_disposition(out.3@,out.2,out.4@,kind!=CloseKind::Explicit,dispose),
{
    let (mut r,mut w,values,guarded,fresh,Tracked(mut detached))=observed_close(pair,Tracked(b),kind);
    let (saved,log,primary)=dispatch_all(&mut r,&mut w,Tracked(&mut detached.readers),
        Tracked(&mut detached.writers),guarded,invoke,dispose);
    assert(detached.readers =~= fresh@.readers);
    assert(detached.writers =~= fresh@.writers);
    (fresh,values,saved,log,primary)
}
}

include!("../../ritsu/proofs/shared/visits.rs");

verus! {
// The last consumer drains the old queue even after an earlier explicit
// close. Guarded notifications cannot escape before all payloads run.
fn retire_last_consumer<T,W,F,A:Fn(W)->Option<F> + Copy,D:Fn(F) + Copy,R:Fn(T)->Outcome<F>>(
    pair:&mut Pair<T,PPtr<W>>,Tracked(b):Tracked<Book<W>>,invoke:A,dispose:D,retire:R)
    ->(out:(Tracked<Book<W>>,Ghost<ReceiptLog<F>>,Option<F>,Ghost<Seq<Outcome<F>>>))
    requires old(pair).valid(),recorded(&old(pair).channel,&old(pair).session@,&b),
        forall|observer:W| #[trigger] invoke.requires((observer,)),
        forall|f:F| #[trigger] dispose.requires((f,)),
        forall|v:T| #[trigger] retire.requires((v,)),
    ensures final(pair).valid(),final(pair).channel.closed,
        recorded(&final(pair).channel,&final(pair).session@,&out.0@),
        out.0@.readers.is_empty(),out.0@.writers.is_empty(),
        recorded_visits(b.readers,out.0@.readers,true,out.1@,invoke),
        recorded_visits(b.writers,out.0@.writers,false,out.1@,invoke),
        out.1@.dom().len()==b.readers.dom().len()+b.writers.dom().len(),
        call_disposition(out.1@,None,None,true,dispose),
        traversed(retire,view_values(old(pair).session@.rights.fifo),out.3@),
        out.3@.len()==view_values(old(pair).session@.rights.fifo).len(),
        first_failure(out.3@,out.2),disposed(dispose,out.3@),
{
    let (live,values,failure,callbacks,primary)=close_and_dispatch(
        pair,Tracked(b),CloseKind::ConsumersGone,invoke,dispose);
    assert(failure.is_none() && primary@.is_none());
    let (saved,log)=visit_all(values.unwrap(),retire,dispose);
    proof {earliest(log@);}
    (live,callbacks,saved,log)
}
}
