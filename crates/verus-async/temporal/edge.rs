// One non-cancelled direct listener at a fixed generation. An edge
// may detach it before first poll. Subsequent reuse cannot restore it.
include!("service.rs");
include!("../../ritsu/proofs/edge.rs");

verus! {
spec fn project<W>(s:Option<(u64,Option<W>)>,id:u64)->Wait {
    if s.is_some() && s.unwrap().0==id {Wait::Queued(0)} else {Wait::Selected}
}

fn deliver<W>(slot:&mut Option<(u64,Option<W>)>,high:u64,Ghost(id):Ghost<u64>)->(out:Option<W>)
    requires old(slot).is_none() || old(slot).unwrap().0==high,
    ensures next()(project(*old(slot),id),project(*final(slot),id)),
        project(*old(slot),id)==Wait::Queued(0) ==> handoff()(project(*old(slot),id),project(*final(slot),id)),
        final(slot).is_none(),
{
    detach_edge(slot,high)
}

fn later<W>(slot:&mut Option<(u64,Option<W>)>,high:&mut u64,Ghost(id):Ghost<u64>)
    requires id<=*old(high),
    ensures project(*old(slot),id)==project(*final(slot),id),
{
    let _=enroll(high,slot);
}

fn poll_direct<W>(slot:&mut Option<(u64,Option<W>)>,id:u64,w:W)->(out:Result<Option<W>,W>)
    ensures out.is_ok() ==> project(*old(slot),id)==project(*final(slot),id),
        out.is_err() ==> observe()(project(*old(slot),id),Wait::Observed),
        project(*old(slot),id)==Wait::Selected ==> out.is_err(),
{
    exchange(slot,id,w)
}

// Fair handoff assumes a relevant edge or terminal failure. It cannot
// promise that a silent peer eventually sends a byte.
proof fn edge_progress(model:TempPred<Wait>)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),
        model.entails(weak_fairness(observe())),
    ensures model.entails(lift_state(queued(0)).leads_to(lift_state(consumed()))),
{ eventual_observation(model,0); }
}
