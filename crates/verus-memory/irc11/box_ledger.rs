// The same six phases control the physical pointer receipt in iRC11
// and the reservation rights in the SC queue proof.
include!("box_route.rs");
include!("../proofs/support/slot_phase.rs");
include!("../proofs/support/slot_ledger.rs");

verus! {
tracked struct Cell<T> {
    ghost id:u8,
    ghost queue:vstd::resource::Loc,
    ghost last:Rmw<*mut T>,
    tracked value:Option<Published<T>>,
}

spec fn coherent<T>(l:&Ledger,c:&Cell<T>)->bool {
    &&& sound(l) && c.id<7 && c.queue==l.auth.id()
    &&& valid(c.last) && c.last.order==exchange()
    &&& c.last.after.hist().is_max_timestamp(c.last.op.load_timestamp+1)
    &&& c.value.is_some()==resident(l.auth@[c.id])
    &&& match c.value {
        None=>c.last.next==ptr_null_mut::<T>(),
        Some(v)=>occupied(&v) && v.put==c.last,
    }
}
proof fn latest<T>(a:Rmw<*mut T>,b:Rmw<*mut T>)
    requires valid(a),valid(b),adjacent(a,b),
        a.after.hist().is_max_timestamp(a.op.load_timestamp+1),
    ensures b.after.hist().is_max_timestamp(b.op.load_timestamp+1),
{
    let t=b.op.load_timestamp+1;
    assert(b.after.hist().contains_timestamp(t));
    assert forall|k:nat| #[trigger] b.after.hist().contains_timestamp(k) implies k<=t by {
        history_insert_contains_timestamp_cases(b.before.hist(),t,b.next,b.op.store_message_view,k);
    }
}

proof fn place<T>(tracked l:&mut Ledger,tracked c:Cell<T>,tracked b:RawBox<T>,put:Rmw<*mut T>,
    m:Seq<Rmw<u8>>,start:int,i:int,j:int,initialized:ThreadView)
    ->(tracked out:(Cell<T>,Lease))
    requires coherent(old(l),&c),old(l).auth@[c.id]==Phase::Free,
        start<=i,chain(m,start,j),!bit(c.id)(m[start].previous),removed(m[j],bit(c.id)),
        newest(m,bit(c.id),i,j),m[i].order==recycle_order(),m[j].order==reserve_order(),
        m[i].start.contains(c.last.end),put.start.contains(m[j].end),
        valid(put),put.order==exchange(),c.last.after==put.before,
        allocated(put.next,&b),put.start.contains(initialized),
    ensures final(l).auth.id()==old(l).auth.id(),coherent(final(l),&out.0),out.0.id==c.id,out.0.last==put,
        adjacent(c.last,put),
        held(final(l),&out.1,c.id,Phase::Initialized),
        out.0.value.unwrap().payload==b,out.0.value.unwrap().initialized==initialized,
        final(l).auth@==old(l).auth@.insert(c.id,Phase::Initialized),
{
    let tracked mut token=checkout(l,c.id,Phase::Reserved);
    let tracked v=routed_put(b,c.last,put,m,c.id,start,i,j,initialized);
    latest(c.last,put);
    advance(l,&mut token,Phase::Reserved,Phase::Initialized);
    assert(l.auth@ =~= old(l).auth@.insert(c.id,Phase::Initialized));
    (Cell{id:c.id,queue:c.queue,last:put,value:Some(v)},token)
}

proof fn commit_cell<T>(tracked l:&mut Ledger,tracked c:&Cell<T>,tracked token:Lease)
    requires coherent(old(l),c),held(old(l),&token,c.id,Phase::Initialized),
    ensures final(l).auth.id()==old(l).auth.id(),coherent(final(l),c),final(l).auth@==old(l).auth@.insert(c.id,Phase::Published),
{
    token.agree(&l.auth);
    checkin(l,token,Phase::Published);
}
}

verus! {
proof fn return_cell<T>(tracked l:&mut Ledger,tracked token:Lease,id:u8,
    put:Rmw<*mut T>,take:Rmw<*mut T>)->(tracked out:Cell<T>)
    requires sound(old(l)),held(old(l),&token,id,Phase::Claimed),
        valid(put),valid(take),adjacent(put,take),take.order==exchange(),
        put.after.hist().is_max_timestamp(put.op.load_timestamp+1),take.next==ptr_null_mut::<T>(),
    ensures final(l).auth.id()==old(l).auth.id(),coherent(final(l),&out),out.id==id,out.last==take,
        final(l).auth@==old(l).auth@.insert(id,Phase::Free),out.value.is_none(),
{
    let tracked mut lease=token;
    latest(put,take);
    advance(l,&mut lease,Phase::Claimed,Phase::Returned);
    checkin(l,lease,Phase::Free);
    assert(l.auth@ =~= old(l).auth@.insert(id,Phase::Free));
    Cell{id,queue:l.auth.id(),last:take,value:None}
}

fn pop<T>(p:*mut T,Tracked(l):Tracked<&mut Ledger>,Tracked(c):Tracked<Cell<T>>,
    Ghost(take):Ghost<Rmw<*mut T>>,Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)
    ->(out:(T,Tracked<Cell<T>>))
    requires coherent(old(l),&c),old(l).auth@[c.id]==Phase::Published,
        chain(q,0,j),!ticket(c.id)(q[0].previous),removed(q[j],ticket(c.id)),
        newest(q,ticket(c.id),i,j),q[i].order==commit(),q[j].order==commit(),
        q[i].start.contains(c.last.end),take.start.contains(q[j].end),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        c.last.after==take.before,
    ensures final(l).auth.id()==old(l).auth.id(),coherent(final(l),&out.1@),out.1@.id==c.id,out.1@.last==take,out.1@.value.is_none(),
        out.0==c.value.unwrap().payload.body.value(),take.end.contains(c.value.unwrap().initialized),
        final(l).auth@==old(l).auth@.insert(c.id,Phase::Free),source(q,ticket(c.id),i,j),
{
    let tracked token=checkout(l,c.id,Phase::Claimed);
    let tracked stored=c.value.tracked_unwrap();
    let value=routed_take(p,Tracked(stored),Ghost(take),Ghost(q),Ghost(c.id),Ghost(i),Ghost(j));
    let tracked empty=return_cell(l,token,c.id,c.last,take);
    assert(l.auth@ =~= old(l).auth@.insert(c.id,Phase::Free));
    (value,Tracked(empty))
}

fn rollback<T>(p:*mut T,Tracked(l):Tracked<&mut Ledger>,Tracked(c):Tracked<Cell<T>>,
    Tracked(token):Tracked<Lease>,Ghost(take):Ghost<Rmw<*mut T>>)
    ->(out:(T,Tracked<Cell<T>>))
    requires coherent(old(l),&c),held(old(l),&token,c.id,Phase::Initialized),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        c.last.after==take.before,take.start.contains(c.last.end),
    ensures final(l).auth.id()==old(l).auth.id(),coherent(final(l),&out.1@),out.1@.id==c.id,out.1@.last==take,out.1@.value.is_none(),
        out.0==c.value.unwrap().payload.body.value(),take.end.contains(c.value.unwrap().initialized),
        final(l).auth@==old(l).auth@.insert(c.id,Phase::Free),
{
    let tracked mut token=token;
    proof {
        token.agree(&l.auth);
        advance(l,&mut token,Phase::Initialized,Phase::Claimed);
        next_pointer(c.last,take);
    }
    let tracked stored=c.value.tracked_unwrap();
    let value=claim(p,Tracked(stored),Ghost(take));
    let tracked empty=return_cell(l,token,c.id,c.last,take);
    assert(l.auth@ =~= old(l).auth@.insert(c.id,Phase::Free));
    (value,Tracked(empty))
}
}
