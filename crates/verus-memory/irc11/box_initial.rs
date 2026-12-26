// Before the first placement the pointer history is a singleton null.
// No previous mask recycle or synthetic pointer RMW is required.
include!("box_ledger.rs");
verus! {
proof fn first_swap<T>(put:Rmw<*mut T>,base:nat,msg:ThreadView)
    requires valid(put),put.order==exchange(),
        put.before.hist().is_singleton(base,(ptr_null_mut::<T>(),msg)),
    ensures put.previous==ptr_null_mut::<T>(),put.op.load_timestamp==base,
        put.after.hist().is_max_timestamp(base+1),
{
    let t=put.op.load_timestamp;
    assert(put.before.hist().contains_timestamp(t));
    assert(t==base);
    assert(put.after.hist().contains_timestamp(base+1));
    assert forall|k:nat| #[trigger] put.after.hist().contains_timestamp(k) implies k<=base+1 by {
        history_insert_contains_timestamp_cases(put.before.hist(),base+1,put.next,put.op.store_message_view,k);
    }
}

proof fn first_place<T>(tracked l:&mut Ledger,id:u8,tracked b:RawBox<T>,put:Rmw<*mut T>,
    reserve:Rmw<u8>,base:nat,msg:ThreadView,initialized:ThreadView)
    ->(tracked out:(Cell<T>,Lease))
    requires sound(old(l)),id<7,old(l).auth@[id]==Phase::Free,
        valid(reserve),reserve.order==reserve_order(),removed(reserve,bit(id)),
        put.start.contains(reserve.end),valid(put),put.order==exchange(),
        put.before.hist().is_singleton(base,(ptr_null_mut::<T>(),msg)),
        allocated(put.next,&b),put.start.contains(initialized),
    ensures final(l).auth.id()==old(l).auth.id(),coherent(final(l),&out.0),out.0.id==id,out.0.last==put,
        held(final(l),&out.1,id,Phase::Initialized),
        out.0.value.unwrap().payload==b,out.0.value.unwrap().initialized==initialized,
        final(l).auth@==old(l).auth@.insert(id,Phase::Initialized),
{
    let tracked mut lease=checkout(l,id,Phase::Reserved);
    first_swap(put,base,msg);
    let tracked v=publish(b,put,initialized);
    advance(l,&mut lease,Phase::Reserved,Phase::Initialized);
    assert(l.auth@ =~= old(l).auth@.insert(id,Phase::Initialized));
    (Cell{id,queue:l.auth.id(),last:put,value:Some(v)},lease)
}

// Exclusive queue destruction does not consume a ticket. Published
// values, unlike private reservations, are returned by the central ledger.
fn dispose<T>(p:*mut T,Tracked(l):Tracked<&mut Ledger>,Tracked(c):Tracked<Cell<T>>,
    Ghost(take):Ghost<Rmw<*mut T>>)->(out:Option<T>)
    requires coherent(old(l),&c),pooled(old(l).auth@[c.id]),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        c.last.after==take.before,take.start.contains(c.last.end),
    ensures final(l).auth.id()==old(l).auth.id(),sound(final(l)),final(l).auth@==old(l).auth@.insert(c.id,Phase::Free),
        match c.value {
            None=>out.is_none() && p.addr()==0,
            Some(v)=>out==Some(v.payload.body.value()) && p.addr()!=0 && take.end.contains(v.initialized),
        },
{
    proof {next_pointer(c.last,take);}
    if p.addr()==0 {
        assert(c.value.is_none());
        assert(l.auth@ =~= old(l).auth@.insert(c.id,Phase::Free));
        return None;
    }
    let tracked token=checkout(l,c.id,Phase::Claimed);
    let tracked stored=c.value.tracked_unwrap();
    let value=claim(p,Tracked(stored),Ghost(take));
    let tracked _empty=return_cell(l,token,c.id,c.last,take);
    assert(l.auth@ =~= old(l).auth@.insert(c.id,Phase::Free));
    Some(value)
}
}

verus! {
fn unused<T>(p:*mut T,Ghost(take):Ghost<Rmw<*mut T>>,Ghost(base):Ghost<nat>,Ghost(msg):Ghost<ThreadView>)
    ->(out:Option<T>)
    requires valid(take),take.order==exchange(),take.previous==p,take.next==ptr_null_mut::<T>(),
        take.before.hist().is_singleton(base,(ptr_null_mut::<T>(),msg)),
    ensures p.addr()==0,out.is_none(),
{
    proof {first_swap(take,base,msg);}
    assert(p.addr()==0);
    None
}
}
