// A fixed physical layout links the seven slot histories to one
// reservation mask and one FIFO. Untouched slots have no last RMW.
include!("box_initial.rs");
use vstd::cell::CellId;

verus! {
struct Layout {
    slots:Map<u8,CellId>,
    mask:CellId,
    fifo:CellId,
}
spec fn ranked(a:Layout)->bool {
    &&& a.mask!=a.fifo
    &&& forall|i:u8|i<7 ==> #[trigger] a.slots.dom().contains(i)
        && a.slots[i]!=a.mask && a.slots[i]!=a.fifo
    &&& forall|i:u8,j:u8|i<j<7 ==> #[trigger] a.slots[i]!=#[trigger] a.slots[j]
}
enum Edge {
    Private,
    Visible(Rmw<u64>),
    Taking(Rmw<u64>),
    Drained,
    Aborting,
    Recycled(Rmw<u8>),
}
tracked struct Board<T> {
    ghost edges:Map<u8,Edge>,
    ghost layout:Layout,
    tracked ledger:Ledger,
    tracked cells:Map<u8,Cell<T>>,
}

spec fn aligned<T>(l:&Ledger,cells:Map<u8,Cell<T>>,a:Layout,i:u8)->bool {
    if cells.dom().contains(i) {
        coherent(l,&cells[i]) && cells[i].id==i && cells[i].last.after.loc()==a.slots[i]
    } else {l.auth@[i]==Phase::Free || l.auth@[i]==Phase::Reserved}
}
spec fn corresponds<T>(b:&Board<T>,id:u8)->bool {
    &&& b.edges.dom().contains(id)==b.cells.dom().contains(id)
    &&& b.cells.dom().contains(id) ==> match b.edges[id] {
        Edge::Private=>b.ledger.auth@[id]==Phase::Initialized,
        Edge::Visible(r)=> b.ledger.auth@[id]==Phase::Published &&
            valid(r) && r.order==commit() && r.after.loc()==b.layout.fifo &&
            granted(r,ticket(id)) && r.start.contains(b.cells[id].last.end),
        Edge::Taking(r)=> b.ledger.auth@[id]==Phase::Claimed &&
            valid(r) && r.order==commit() && r.after.loc()==b.layout.fifo &&
            removed(r,ticket(id)) && r.end.contains(b.cells[id].last.end),
        Edge::Drained=>b.ledger.auth@[id]==Phase::Returned,
        Edge::Aborting=>b.ledger.auth@[id]==Phase::Claimed,
        Edge::Recycled(r)=> (b.ledger.auth@[id]==Phase::Free || b.ledger.auth@[id]==Phase::Reserved) &&
            returned(b.layout,id,b.cells[id].last,r),
    }
}

spec fn ready<T>(b:&Board<T>)->bool {
    &&& ranked(b.layout) && sound(&b.ledger)
    &&& forall|i:u8|i<7 ==> #[trigger] corresponds(b,i)
    &&& forall|i:u8|i<7 ==> #[trigger] aligned(&b.ledger,b.cells,b.layout,i)
    &&& forall|i:u8|#[trigger] b.cells.dom().contains(i) ==> i<7
}

proof fn create_board<T>(a:Layout)->(tracked b:Board<T>)
    requires ranked(a),
    ensures ready(&b),b.layout==a,b.cells.dom().is_empty(),
        b.ledger.auth@==Map::<u8,Phase>::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8],|_i:u8|Phase::Free),
{
    let empty=Map::<u8,Phase>::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8],|_i:u8|Phase::Free);
    let tracked ledger=begin(empty);
    Board{edges:Map::empty(),layout:a,ledger,cells:Map::tracked_empty()}
}

spec fn stays<T>(a:&Board<T>,b:&Board<T>,id:u8)->bool {
    &&& b.layout==a.layout && b.ledger.auth.id()==a.ledger.auth.id()
    &&& b.ledger.auth@[id]==a.ledger.auth@[id]
    &&& b.cells.dom().contains(id)==a.cells.dom().contains(id)
    &&& b.cells.dom().contains(id) ==> b.cells[id]==a.cells[id] && b.edges[id]==a.edges[id]
}
spec fn isolated<T>(a:&Board<T>,b:&Board<T>,changed:u8)->bool {
    forall|id:u8| id<7 && id!=changed ==> #[trigger] stays(a,b,id)
}

// Changes to one phase cannot move the other cells into a different
// ledger or bind them to a different pointer location.
proof fn frame<T>(old_board:&Board<T>,b:&Board<T>,id:u8)
    requires ready(old_board),id<7,sound(&b.ledger),old_board.layout==b.layout,
        b.ledger.auth.id()==old_board.ledger.auth.id(),
        b.ledger.auth@==old_board.ledger.auth@.insert(id,b.ledger.auth@[id]),
        aligned(&b.ledger,b.cells,b.layout,id),
        b.cells==old_board.cells || b.cells==old_board.cells.insert(id,b.cells[id]),
        b.edges==old_board.edges || b.edges==old_board.edges.insert(id,b.edges[id]),corresponds(b,id),
    ensures ready(b),isolated(old_board,b,id),
{
    assert forall|k:u8|k<7 && k!=id implies #[trigger] stays(old_board,b,k) by {}
    assert forall|i:u8|i<7 implies #[trigger] corresponds(b,i) by {
        if i!=id {assert(corresponds(old_board,i));}
    }
    assert forall|i:u8|i<7 implies #[trigger] aligned(&b.ledger,b.cells,b.layout,i) by {
        if i!=id {assert(aligned(&old_board.ledger,old_board.cells,b.layout,i));}
    }
}

proof fn install<T>(tracked b:&mut Board<T>,tracked raw:RawBox<T>,id:u8,
    put:Rmw<*mut T>,reserve:Rmw<u8>,base:nat,msg:ThreadView,initialized:ThreadView)
    ->(tracked token:Lease)
    requires ready(old(b)),id<7,!old(b).cells.dom().contains(id),old(b).ledger.auth@[id]==Phase::Free,
        reserve.after.loc()==old(b).layout.mask,put.after.loc()==old(b).layout.slots[id],
        valid(reserve),reserve.order==reserve_order(),removed(reserve,bit(id)),
        put.start.contains(reserve.end),valid(put),put.order==exchange(),
        put.before.hist().is_singleton(base,(ptr_null_mut::<T>(),msg)),
        allocated(put.next,&raw),put.start.contains(initialized),
    ensures isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,
        held(&final(b).ledger,&token,id,Phase::Initialized),
        final(b).cells.dom().contains(id),final(b).cells[id].value.unwrap().payload==raw,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
{
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    let tracked (c,lease)=first_place(&mut b.ledger,id,raw,put,reserve,base,msg,initialized);
    b.cells.tracked_insert(id,c);
    b.edges=b.edges.insert(id,Edge::Private);
    frame(old(b),b,id);
    lease
}
}

verus! {
proof fn announce<T>(tracked b:&mut Board<T>,tracked lease:Lease,id:u8,grant:Rmw<u64>)
    requires ready(old(b)),old(b).cells.dom().contains(id),
        held(&old(b).ledger,&lease,id,Phase::Initialized),
        valid(grant),grant.order==commit(),grant.after.loc()==old(b).layout.fifo,
        granted(grant,ticket(id)),grant.start.contains(old(b).cells[id].last.end),
    ensures isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,final(b).cells==old(b).cells,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        final(b).ledger.auth@==old(b).ledger.auth@.insert(id,Phase::Published),
        final(b).edges==old(b).edges.insert(id,Edge::Visible(grant)),
{
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    commit_cell(&mut b.ledger,b.cells.tracked_borrow(id),lease);
    b.edges=b.edges.insert(id,Edge::Visible(grant));
    assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
    frame(old(b),b,id);
}

spec fn returned<T>(layout:Layout,id:u8,take:Rmw<*mut T>,r:Rmw<u8>)->bool {
    &&& valid(r) && r.order==recycle_order() && r.after.loc()==layout.mask
    &&& r.start.contains(take.end)
    &&& granted(r,bit(id)) && r.next==r.previous | (1u8<<id)
}

fn receive<T>(p:*mut T,Tracked(b):Tracked<&mut Board<T>>,id:u8,
    Ghost(take):Ghost<Rmw<*mut T>>,Ghost(r):Ghost<Rmw<u8>>,Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)
    ->(out:T)
    requires ready(old(b)),id<7,old(b).cells.dom().contains(id),
        old(b).ledger.auth@[id]==Phase::Published,
        chain(q,0,j),!ticket(id)(q[0].previous),removed(q[j],ticket(id)),
        newest(q,ticket(id),i,j),q[i].order==commit(),q[j].order==commit(),
        q[j].after.loc()==old(b).layout.fifo,
        old(b).edges[id]==Edge::Visible(q[i]),take.start.contains(q[j].end),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        old(b).cells[id].last.after==take.before,returned(old(b).layout,id,take,r),
    ensures isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        final(b).ledger.auth@==old(b).ledger.auth@.insert(id,Phase::Free),
        out==old(b).cells[id].value.unwrap().payload.body.value(),
        take.end.contains(old(b).cells[id].value.unwrap().initialized),
        r.start.contains(old(b).cells[id].value.unwrap().initialized),
        final(b).edges==old(b).edges.insert(id,Edge::Recycled(r)),
        take.after.loc()==old(b).layout.slots[id],source(q,ticket(id),i,j),
        forall|k:u8|k!=id && #[trigger] old(b).cells.dom().contains(k) ==>
            final(b).cells.dom().contains(k) && final(b).cells[k]==old(b).cells[k],
{
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    assert(corresponds(b,id));
    let tracked c=b.cells.tracked_remove(id);
    let (result,Tracked(empty))=pop(p,Tracked(&mut b.ledger),Tracked(c),Ghost(take),Ghost(q),Ghost(i),Ghost(j));
    proof {
        ThreadView::contains_trans(r.start,take.end,c.value.unwrap().initialized);
        b.cells.tracked_insert(id,empty);
        b.edges=b.edges.insert(id,Edge::Recycled(r));
        assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
        frame(old(b),b,id);
    }
    result
}
}

verus! {
proof fn replace<T>(tracked b:&mut Board<T>,tracked raw:RawBox<T>,id:u8,
    put:Rmw<*mut T>,m:Seq<Rmw<u8>>,start:int,i:int,j:int,initialized:ThreadView)
    ->(tracked token:Lease)
    requires ready(old(b)),id<7,old(b).cells.dom().contains(id),
        old(b).edges[id]==Edge::Recycled(m[i]),old(b).ledger.auth@[id]==Phase::Free,
        start<=i,chain(m,start,j),!bit(id)(m[start].previous),removed(m[j],bit(id)),
        newest(m,bit(id),i,j),m[j].order==reserve_order(),m[j].after.loc()==old(b).layout.mask,
        put.start.contains(m[j].end),valid(put),put.order==exchange(),
        old(b).cells[id].last.after==put.before,
        allocated(put.next,&raw),put.start.contains(initialized),
    ensures isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,
        held(&final(b).ledger,&token,id,Phase::Initialized),
        final(b).cells.dom().contains(id),final(b).cells[id].value.unwrap().payload==raw,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        final(b).edges==old(b).edges.insert(id,Edge::Private),
        final(b).cells[id].last.op.load_timestamp==old(b).cells[id].last.op.load_timestamp+1,
{
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    assert(corresponds(b,id));
    let tracked before=b.cells.tracked_remove(id);
    let tracked (c,lease)=place(&mut b.ledger,before,raw,put,m,start,i,j,initialized);
    b.cells.tracked_insert(id,c);
    b.edges=b.edges.insert(id,Edge::Private);
    assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
    frame(old(b),b,id);
    lease
}

fn return_private<T>(p:*mut T,Tracked(b):Tracked<&mut Board<T>>,id:u8,
    Tracked(lease):Tracked<Lease>,Ghost(take):Ghost<Rmw<*mut T>>,Ghost(r):Ghost<Rmw<u8>>)
    ->(out:T)
    requires ready(old(b)),old(b).cells.dom().contains(id),
        held(&old(b).ledger,&lease,id,Phase::Initialized),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        old(b).cells[id].last.after==take.before,returned(old(b).layout,id,take,r),
        take.start.contains(old(b).cells[id].last.end),
    ensures isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        final(b).ledger.auth@==old(b).ledger.auth@.insert(id,Phase::Free),
        out==old(b).cells[id].value.unwrap().payload.body.value(),
        final(b).edges==old(b).edges.insert(id,Edge::Recycled(r)),
        old(b).edges[id]==Edge::Private,take.after.loc()==old(b).layout.slots[id],
{
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    assert(corresponds(b,id));
    proof {lease.agree(&b.ledger.auth);}
    let tracked before=b.cells.tracked_remove(id);
    let (value,Tracked(empty))=rollback(p,Tracked(&mut b.ledger),Tracked(before),Tracked(lease),Ghost(take));
    proof {
        b.cells.tracked_insert(id,empty);
        b.edges=b.edges.insert(id,Edge::Recycled(r));
        assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
        frame(old(b),b,id);
    }
    value
}
}

verus! {
spec fn closing_action(a:Map<u8,Phase>,b:Map<u8,Phase>,id:Option<u8>)->bool {
    match id {
        None=>a==b,
        Some(k)=>k<7 && a[k]!=Phase::Free && b[k]!=Phase::Published &&
            slot_step(a[k],b[k]) && b==a.insert(k,b[k]),
    }
}
}
