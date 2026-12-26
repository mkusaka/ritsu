// After the writer owns the gate, the remaining obligations are the
// physical reader references and the reports still due under the lock.
include!("service.rs");
include!("../../ritsu/proofs/turnstile.rs");

verus! {
spec fn drain_view(physical:usize,reports:usize)->Wait {
    if reports==1 {Wait::Selected}
    else {Wait::Queued((physical+reports-3) as nat)}
}

spec fn accounts(live:Set<int>,owed:Set<int>,physical:usize,reports:usize)->bool {
    live.subset_of(owed) && physical==live.len()+1 && reports==owed.len()+1
}

// The handle is gone before the guard acquires the data mutex. Its
// delayed report still blocks the writer. The checked atomic models
// the Arc decrement. The standard library Arc implementation is trusted.
fn release_arc(count:&PAtomicUsize,Tracked(perm):Tracked<&mut vstd::atomic::PermissionUsize>,
    reports:usize,Ghost(live):Ghost<Set<int>>,Ghost(owed):Ghost<Set<int>>,Ghost(id):Ghost<int>)
    requires count.id()==old(perm).id(),accounts(live,owed,old(perm).value(),reports),live.contains(id),
    ensures count.id()==final(perm).id(),accounts(live.remove(id),owed,final(perm).value(),reports),
        handoff()(drain_view(old(perm).value(),reports),drain_view(final(perm).value(),reports)),
        writer_service()(Writer::Readers(drain_view(old(perm).value(),reports)),
            Writer::Readers(drain_view(final(perm).value(),reports))),
{
    proof {
        vstd::set_lib::lemma_len_subset(live,owed);
        assert(live.len()>0);
    }
    let _=count.fetch_sub(Tracked(perm),1);
}

// Each report must name a distinct reader that no longer owns a handle.
// Only the final one removes the observer, if registration already ran.
fn report<W>(reports:&mut usize,observer:&mut Option<W>,Ghost(physical):Ghost<usize>,
    Ghost(live):Ghost<Set<int>>,Ghost(owed):Ghost<Set<int>>,Ghost(id):Ghost<int>)->(out:Option<W>)
    requires accounts(live,owed,physical,*old(reports)),owed.contains(id),!live.contains(id),
    ensures accounts(live,owed.remove(id),physical,*final(reports)),
        handoff()(drain_view(physical,*old(reports)),drain_view(physical,*final(reports))),
        writer_service()(Writer::Readers(drain_view(physical,*old(reports))),
            Writer::Readers(drain_view(physical,*final(reports)))),
        if *final(reports)==1 {
            physical==1 && out==*old(observer) && final(observer).is_none()
        } else {
            out.is_none() && *final(observer)==*old(observer)
        },
{
    assert(owed.len()>0);
    assert(live.subset_of(owed.remove(id)));
    proof {vstd::set_lib::lemma_len_subset(live,owed.remove(id));}
    finish_reader(reports,observer)
}

// The gate prevents any additional reader from appearing, so a ready
// recheck and reservation can be composed despite a lock release.
fn poll_and_take<T,W>(slot:&mut Option<T>,observer:&mut Option<W>,wake:W,Ghost(physical):Ghost<usize>,reports:usize)
    -> (out:(Option<T>,Option<W>))
    requires old(slot).is_some(),1<=physical<=reports,reports==1 ==> old(observer).is_none(),
    ensures writer_next()(Writer::Readers(drain_view(physical,reports)),Writer::Readers(
            if out.0.is_some() {Wait::Observed}else{drain_view(physical,reports)})),
        if reports==1 {
        physical==1 && out==(*old(slot),Some(wake)) && final(slot).is_none()
        && final(observer).is_none() && observe()(drain_view(physical,reports),Wait::Observed)
    } else {
        out==(None::<T>,*old(observer)) && *final(observer)==Some(wake)
        && *final(slot)==*old(slot) && next()(drain_view(physical,reports),drain_view(physical,reports))
    },
{
    let (ready,old)=wait_writer(reports,observer,wake);
    if ready {(reserve(slot,reports),old)} else {(None,old)}
}

// For the projected execution, fairness requires continued retirement
// while readers remain, then eventual writer repoll. No ordering among
// the departing readers or their reports is required.
proof fn eventual_exclusive(model:TempPred<Wait>,physical:usize,reports:usize)
    requires 1<=physical<=reports,
        model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),
        model.entails(weak_fairness(observe())),
    ensures model.entails(lift_state(|s:Wait|s==drain_view(physical,reports)).leads_to(lift_state(consumed()))),
{
    let start=|s:Wait|s==drain_view(physical,reports);
    if reports==1 {
        assert(start =~= selected());
        assert forall|s:Wait| #[trigger] start(s) implies enabled(observe())(s) by {
            assert(observe()(s,Wait::Observed));
        }
        wf1(model,next(),observe(),start,consumed());
    } else {
        let rank=(physical+reports-3) as nat;
        assert(start =~= queued(rank));
        eventual_observation(model,rank);
    }
}
}
include!("writer.rs");
include!("reader_tokens.rs");
include!("writer_gate.rs");
include!("writer_inputs.rs");
include!("writer_physical.rs");
