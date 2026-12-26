// A reservation CAS does not touch the pointer. The projected partition
// remains valid even if another thread seals the mask before placement.
include!("box_word.rs");
verus! {
tracked struct Reservation {
    tracked lease:Lease,
    ghost event:Rmw<u8>,
}

spec fn reserved<T>(b:&Board<T>,id:u8,r:&Reservation)->bool {
    &&& held(&b.ledger,&r.lease,id,Phase::Reserved)
    &&& b.ledger.auth@[id]==Phase::Reserved
    &&& valid(r.event) && r.event.order==reserve_order() && removed(r.event,bit(id))
    &&& r.event.after.loc()==b.layout.mask
    &&& b.cells.dom().contains(id) ==> r.event.end.contains(b.cells[id].last.end)
}

fn acquire<T>(bits:u8,word:[u8;8],Tracked(b):Tracked<&mut Board<T>>,
    Ghost(m):Ghost<Seq<Rmw<u8>>>,Ghost(start):Ghost<int>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)
    ->(out:(u8,u8,Tracked<Reservation>))
    requires ready(old(b)),packed::repr(bits,word,old(b).ledger.auth@),0<bits<128,
        0<=j<m.len(),valid(m[j]),m[j].order==reserve_order(),m[j].after.loc()==old(b).layout.mask,
        m[j].previous==bits,m[j].next==packed::choice(bits).1,
        old(b).cells.dom().contains(packed::choice(bits).0) ==> {
            let id=packed::choice(bits).0;
            start<=i && chain(m,start,j) && !bit(id)(m[start].previous)
            && newest(m,bit(id),i,j) && old(b).edges[id]==Edge::Recycled(m[i])
        },
    ensures isolated(old(b),final(b),out.0),ready(final(b)),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),final(b).cells==old(b).cells,
        reserved(final(b),out.0,&out.2@),out.2@.event==m[j],out.1==m[j].next,
        packed::repr(out.1,word,final(b).ledger.auth@),
{
    let (id,left)=packed::reserve(bits,Ghost(word),Ghost(b.ledger.auth@));
    proof {
        assert(aligned(&b.ledger,b.cells,b.layout,id));
        assert(corresponds(b,id));
        if b.cells.dom().contains(id) {
            latest_grant(m,bit(id),start,i,j);
            recycle(m,i,j,b.cells[id].last.end);
        }
    }
    let tracked lease=checkout(&mut b.ledger,id,Phase::Reserved);
    proof {frame(old(b),b,id);}
    (id,left,Tracked(Reservation{lease,event:m[j]}))
}
}

verus! {
proof fn delayed_install<T>(states:Seq<Board<T>>,actions:Seq<u8>,id:u8,tracked r:&Reservation,j:int)
    requires 0<=j<states.len(),j<=actions.len(),ready(&states[0]),reserved(&states[0],id,r),
        forall|k:int|0<=k<j ==> #[trigger] actions[k]!=id &&
            isolated(&states[k],&states[k+1],actions[k]) && ready(&states[k+1]),
    ensures ready(&states[j]),reserved(&states[j],id,r),
        states[j].layout==states[0].layout,
        states[j].cells.dom().contains(id)==states[0].cells.dom().contains(id),
        states[j].cells.dom().contains(id) ==> states[j].cells[id]==states[0].cells[id],
{
    delay(states,actions,id,r.lease,Phase::Reserved,j);
}

proof fn initialize_slot<T>(tracked b:&mut Board<T>,id:u8,tracked r:Reservation,tracked raw:RawBox<T>,
    put:Rmw<*mut T>,base:nat,msg:ThreadView,initialized:ThreadView,bits:u8,word:[u8;8])
    ->(tracked token:Lease)
    requires ready(old(b)),reserved(old(b),id,&r),packed::repr(bits,word,old(b).ledger.auth@),
        put.after.loc()==old(b).layout.slots[id],valid(put),put.order==exchange(),
        put.start.contains(r.event.end),allocated(put.next,&raw),put.start.contains(initialized),
        if old(b).cells.dom().contains(id) {old(b).cells[id].last.after==put.before}
        else {put.before.hist().is_singleton(base,(ptr_null_mut::<T>(),msg))},
    ensures closing_action(old(b).ledger.auth@,final(b).ledger.auth@,Some(id)),
        ready(final(b)),isolated(old(b),final(b),id),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        packed::repr(bits,word,final(b).ledger.auth@),held(&final(b).ledger,&token,id,Phase::Initialized),
        final(b).cells.dom().contains(id),final(b).cells[id].value.unwrap().payload==raw,
        final(b).cells[id].last==put,final(b).edges[id]==Edge::Private,put.previous==ptr_null_mut::<T>(),
{
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    if b.cells.dom().contains(id) {
        let tracked prior=b.cells.tracked_remove(id);
        ThreadView::contains_trans(put.start,r.event.end,prior.last.end);
        next_pointer(prior.last,put);
        latest(prior.last,put);
    } else {
        first_swap(put,base,msg);
    }
    packed::initialize(bits,word,id,b.ledger.auth@);
    let tracked v=publish(raw,put,initialized);
    let tracked mut lease=r.lease;
    advance(&mut b.ledger,&mut lease,Phase::Reserved,Phase::Initialized);
    b.cells.tracked_insert(id,Cell{id,queue:b.ledger.auth.id(),last:put,value:Some(v)});
    b.edges=b.edges.insert(id,Edge::Private);
    assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
    frame(old(b),b,id);
    lease
}
}
