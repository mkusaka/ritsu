// Combine an actual tag swap and PCell replacement with the slot lease.
// Only the selected slot can advance, with other seats unchanged.
include!("inline_lease.rs");
verus! {
spec fn source_phase(push:bool)->Phase {if push {Phase::Reserved} else {Phase::Claimed}}
spec fn target_phase(push:bool)->Phase {if push {Phase::Initialized} else {Phase::Returned}}
spec fn unchanged<T>(a:&Table<T>,b:&Table<T>,id:u8)->bool {
    a.ledger.auth.id()==b.ledger.auth.id()
        && forall|k:u8|k<7 && k!=id ==> (#[trigger] b.seats[k]==a.seats[k]
            && b.ledger.auth@[k]==a.ledger.auth@[k])
}
proof fn frame_seat<T>(q:Seq<Slot<T>>,a:&Table<T>,b:&Table<T>,id:u8)
    requires complete(q,a),id<7,sound(&b.ledger),matches(q,b,id),
        a.ledger.auth.id()==b.ledger.auth.id(),
        b.ledger.auth@==a.ledger.auth@.insert(id,b.ledger.auth@[id]),
        b.seats==a.seats.insert(id,b.seats[id]),
    ensures complete(q,b),unchanged(a,b,id),
{
    assert forall|k:u8|k<7 implies #[trigger] matches(q,b,k) by {
        if k!=id {assert(matches(q,a,k));}
    }
}

fn transfer<T>(q:&Vec<Slot<T>>,id:u8,next:Option<T>,Tracked(t):Tracked<&mut Table<T>>,
    Tracked(token):Tracked<&mut Lease>,Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<Option<T>,Option<T>>)
    requires complete(q@,old(t)),held(&old(t).ledger,old(token),id,source_phase(next.is_some())),
        old(vs)@.contains(old(t).seats[id].view),
    ensures out.is_ok(),complete(q@,final(t)),unchanged(old(t),final(t),id),
        final(vs)@.contains(old(vs)@),
        match out {
            Ok(x)=> {
                &&& x==*old(t).seats[id].data.value() && *final(t).seats[id].data.value()==next
                &&& held(&final(t).ledger,final(token),id,target_phase(next.is_some()))
                &&& final(t).ledger.auth@==old(t).ledger.auth@.insert(id,target_phase(next.is_some()))
                &&& final(t).seats[id].last>=old(t).seats[id].last+2
                &&& final(t).seats[id].view==final(vs)@
                &&& debt(final(t).ledger.auth@)+1==debt(old(t).ledger.auth@)
            },
            Err(x)=>x==next && *final(t)==*old(t) && *final(token)==*old(token),
        },
{
    let push=next.is_some();
    proof {token.agree(&t.ledger.auth);}
    assert(matches(q@,t,id));
    let tracked mut right=t.seats.tracked_remove(id);
    let reply=q[id as usize].execute_held(next,0,Tracked(&mut right),Tracked(vs));
    proof {
        t.seats.tracked_insert(id,right);
        assert(t.seats =~= old(t).seats.insert(id,right));
        if reply.is_ok() {
            advance(&mut t.ledger,token,source_phase(push),target_phase(push));
            assert(matches(q@,t,id));
            frame_seat(q@,old(t),t,id);
        } else {
            assert(t.seats =~= old(t).seats);
        }
    }
    reply
}
}
