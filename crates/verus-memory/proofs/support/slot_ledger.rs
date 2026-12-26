// Shared phase and exclusive transfer permissions for both storage backends.
use vstd::resource::map::{GhostMapAuth,GhostSubmap,GhostPointsTo};
verus! {
// After closure the only source of new work is successful reservation.
// Each other productive cut removes exactly one unit of shutdown work.
spec fn units(p:Phase)->nat {
    match p {
        Phase::Free=>0,
        Phase::Reserved=>4,
        Phase::Initialized | Phase::Published=>3,
        Phase::Claimed=>2,
        Phase::Returned=>1,
    }
}
spec fn debt(m:Map<u8,Phase>)->nat {
    units(m[0])+units(m[1])+units(m[2])+units(m[3])+units(m[4])+units(m[5])+units(m[6])
}
spec fn shutdown_cut(a:Map<u8,Phase>,b:Map<u8,Phase>)->bool {
    b==a || debt(b)+1==debt(a)
}
proof fn account(m:Map<u8,Phase>,i:u8,p:Phase)
    requires i<7,
    ensures debt(m.insert(i,p))+units(m[i])==debt(m)+units(p),
{
    assert(i==0 || i==1 || i==2 || i==3 || i==4 || i==5 || i==6);
}
type Lease=GhostPointsTo<u8,Phase>;
tracked struct Ledger {
    tracked auth:GhostMapAuth<u8,Phase>,
    tracked central:GhostSubmap<u8,Phase>,
}
spec fn pooled(p:Phase)->bool { p==Phase::Free || p==Phase::Published }
spec fn sound(l:&Ledger)->bool {
    &&& l.central.id()==l.auth.id()
    &&& forall|i:u8| i<7 ==> #[trigger] l.auth@.dom().contains(i)
    &&& forall|i:u8| i<7 ==> (#[trigger] l.central@.dom().contains(i)==pooled(l.auth@[i]))
}
spec fn held(l:&Ledger,t:&Lease,i:u8,p:Phase)->bool {
    t.id()==l.auth.id() && t.key()==i && t.value()==p && i<7
}
proof fn begin(slots:Map<u8,Phase>)->(tracked l:Ledger)
    requires forall|i:u8| i<7 ==> slots.dom().contains(i) && pooled(#[trigger] slots[i]),
    ensures sound(&l), l.auth@==slots,
{
    let tracked (auth,central)=GhostMapAuth::new(slots);
    assert forall|i:u8| i<7 implies #[trigger] auth@.dom().contains(i) by {assert(pooled(slots[i]));}
    Ledger{auth,central}
}

proof fn checkout(tracked l:&mut Ledger,i:u8,to:Phase)->(tracked token:Lease)
    requires sound(old(l)), i<7,
        (old(l).auth@[i]==Phase::Free && to==Phase::Reserved)
        || (old(l).auth@[i]==Phase::Published && to==Phase::Claimed),
    ensures sound(final(l)), final(l).auth.id()==old(l).auth.id(),
        final(l).auth@==old(l).auth@.insert(i,to),
        slot_step(old(l).auth@[i],to),
        debt(final(l).auth@)+units(old(l).auth@[i])==debt(old(l).auth@)+units(to),
        held(final(l),&token,i,to),
{
    let tracked mut token=l.central.split_points_to(i);
    token.agree(&l.auth);
    account(l.auth@,token.key(),to);
    token.update(&mut l.auth,to);
    assert(l.auth@ =~= old(l).auth@.insert(i,to));
    token
}

proof fn advance(tracked l:&mut Ledger,tracked token:&mut Lease,from:Phase,to:Phase)
    requires sound(old(l)),held(old(l),old(token),old(token).key(),from),
        (from==Phase::Reserved && to==Phase::Initialized)
        || (from==Phase::Initialized && to==Phase::Claimed)
        || (from==Phase::Claimed && to==Phase::Returned),
    ensures sound(final(l)), final(l).auth.id()==old(l).auth.id(),
        final(l).auth@==old(l).auth@.insert(old(token).key(),to),
        slot_step(old(l).auth@[old(token).key()],to),
        debt(final(l).auth@)+units(from)==debt(old(l).auth@)+units(to),
        held(final(l),final(token),old(token).key(),to),
{
    token.agree(&l.auth);
    account(l.auth@,token.key(),to);
    token.update(&mut l.auth,to);
    assert(l.auth@ =~= old(l).auth@.insert(old(token).key(),to));
}

proof fn checkin(tracked l:&mut Ledger,tracked mut token:Lease,to:Phase)
    requires sound(old(l)), token.id()==old(l).auth.id(), token.key()<7,
        (token.value()==Phase::Initialized && to==Phase::Published)
        || (token.value()==Phase::Returned && to==Phase::Free),
    ensures sound(final(l)), final(l).auth.id()==old(l).auth.id(),
        final(l).auth@==old(l).auth@.insert(token.key(),to),
        slot_step(old(l).auth@[token.key()],to),
        debt(final(l).auth@)+units(token.value())==debt(old(l).auth@)+units(to),
{
    token.agree(&l.auth);
    account(l.auth@,token.key(),to);
    token.update(&mut l.auth,to);
    l.central.combine_points_to(token);
    assert(l.auth@ =~= old(l).auth@.insert(token.key(),to));
}
}
