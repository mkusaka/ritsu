// For the current registration, only the first release from WAITING
// owns a notification. A stale notify belongs to another registration
// and gives no evidence that the current signal has been observed.
verus! {
struct Notice {
    registered:nat,
    published:ThreadView,
}
spec fn current_notice(r:Round,n:Notice)->bool {
    &&& n.registered==r.registered
    &&& r.sends.len()>0
    &&& n.published==r.sends[0].end
}

// The producer moves this notice out of the atomic publication cut.
// Coalescing a release leaves the existing notice unchanged.
fn issue(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>,
        Ghost(r):Ghost<Round>)->(out:(bool,Ghost<Round>,Ghost<Option<Notice>>))
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),
    ensures cell.loc()==final(pt).loc(),out.1@.current(*final(pt)),
        out.0==(r.sends.len()==0),out.1@.registered==r.registered,out.1@.base==r.base,
        out.1@.sends.last().start==old(vs)@,
        forall|j:int| 0<=j<r.sends.len() ==> #[trigger] out.1@.sends[j]==r.sends[j],
        out.1@.consumer==r.consumer,out.1@.sends.len()==r.sends.len()+1,
        out.2@.is_some()==out.0,
        if let Some(n)=out.2@ {current_notice(out.1@,n) && n.published==final(vs)@}
        else {forall|n:Notice| current_notice(r,n) ==> #[trigger] current_notice(out.1@,n)},
{
    let (notify,Ghost(updated))=raise(cell,Tracked(pt),Tracked(vs),Tracked(rel),Ghost(r));
    let ghost receipt=if notify {
        Some(Notice{registered:r.registered,published:vs@})
    } else {None};
    (notify,Ghost(updated),Ghost(receipt))
}

// notify_one may run before the consumer first obtains the guard or
// while it is asleep. In either case the next successful acquisition
// follows a completed critical section belonging to the notifier.
// A failed current check means that section has not yet completed.
fn inspect_guard(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Ghost(r):Ghost<Round>,
        Ghost(h):Ghost<Seq<Section>>)->(sleep:bool)
    requires cell.loc()==pt.loc(),r.current(*pt),old(vs)@.contains(r.consumer),
        serial(h),h.len()>0 ==> old(vs)@.contains(h.last().exit),
    ensures !sleep ==> r.sends.len()>0,
        sleep ==> forall|i:int|0<=i<h.len() && r.sends.len()>0 ==>
            !(#[trigger] h[i].entry.contains(r.sends[0].end)),
        final(vs)@.contains(r.consumer),
        final(vs)@.contains(old(vs)@),
{
    let ghost delivered=r.sends.len()>0 && exists|i:int|0<=i<h.len()
        && #[trigger] h[i].entry.contains(r.sends[0].end);
    proof {
        if delivered {
            let i=choose|i:int|0<=i<h.len() && #[trigger] h[i].entry.contains(r.sends[0].end);
            acquired_after(h,i,r.sends[0].end,vs@);
        }
    }
    after_lock(cell,Tracked(pt),Tracked(vs),Ghost(r),Ghost(delivered))
}

// A fresh generation cannot reuse an earlier notification. The new
// registration follows the preceding terminal swap in the same word.
proof fn different_rounds(first:Round,later:Round,notice:Notice)
    requires current_notice(first,notice),first.last()<later.registered,
    ensures !current_notice(later,notice),
{}
}

verus! {
// One active waiter completes and immediately parks again before
// the producer obtains the sleeping mutex. A later notification for
// the previous generation cannot make a new WAITING word consumable.
fn rollover(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Tracked(first):Tracked<ReleaseViewSeen>,
        Tracked(second):Tracked<ReleaseViewSeen>,Ghost(r):Ghost<Round>,Ghost(n):Ghost<Notice>)
    ->(out:Ghost<Round>)
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),old(vs)@.contains(r.consumer),
        current_notice(r,n),
    ensures cell.loc()==final(pt).loc(),out@.current(*final(pt)),
        out@.registered==r.last()+2,out@.sends.len()==0,
        !current_notice(out@,n),
        forall|i:int|0<=i<r.sends.len() ==> #[trigger] final(vs)@.contains(r.sends[i].start),
{
    let got=complete(cell,Tracked(pt),Tracked(vs),Tracked(first),Ghost(r),Ghost(false));
    assert(got);
    let ghost prior=vs@;
    let Ghost(later)=register(cell,Tracked(pt),Tracked(vs),Tracked(second),Ghost(r.base),Ghost(r.last()+1));
    proof {
        different_rounds(r,later,n);
        assert forall|i:int|0<=i<r.sends.len() implies #[trigger] vs@.contains(r.sends[i].start) by {
            ThreadView::contains_trans(vs@,prior,r.sends[i].start);
        }
    }
    Ghost(later)
}

fn stale_wake(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&AtomicPointsTo<u8>>,
        Tracked(vs):Tracked<&mut ViewSeen>,Ghost(r):Ghost<Round>,Ghost(n):Ghost<Notice>,
        Ghost(h):Ghost<Seq<Section>>,Ghost(k):Ghost<int>)->(sleep:bool)
    requires cell.loc()==pt.loc(),r.current(*pt),old(vs)@.contains(r.consumer),
        serial(h),0<=k<h.len(),old(vs)@.contains(h.last().exit),
        n.registered<r.registered,h[k].entry.contains(n.published),r.sends.len()==0,
    ensures sleep,final(vs)@.contains(n.published),
{
    proof {acquired_after(h,k,n.published,vs@);}
    let sleep=inspect_guard(cell,Tracked(pt),Tracked(vs),Ghost(r),Ghost(h));
    proof {ThreadView::contains_trans(vs@,old(vs)@,n.published);}
    sleep
}
}

verus! {
// One release races the final timeout swap. The success bit comes from
// the atomic word, never the timeout status reported by the OS. An
// earlier release carries a notification which may still be in flight.
// A later one leaves a token consumed by the next fast claim.
fn timed_handoff(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(reader):Tracked<&mut ViewSeen>,Tracked(writer):Tracked<&mut ViewSeen>,
    Tracked(timeout):Tracked<ReleaseViewSeen>,Tracked(release):Tracked<ReleaseViewSeen>,
    Tracked(retry):Tracked<ReleaseViewSeen>,Ghost(r):Ghost<Round>,early:bool)
    ->(out:(bool,bool,Ghost<Option<Notice>>))
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),r.sends.len()==0,
        old(reader)@.contains(r.consumer),
    ensures out.0==early,out.1==!out.0,out.2@.is_some()==early,
        cell.loc()==final(pt).loc(),final(reader)@.contains(old(writer)@),
        frontier(*final(pt),r.base,r.last()+if early {2nat}else{3nat},IDLE),
        if let Some(n)=out.2@ {n.registered==r.registered && n.published==final(writer)@}
        else {true},
{
    if early {
        let (_,Ghost(issued),notice)=issue(cell,Tracked(pt),Tracked(writer),Tracked(release),Ghost(r));
        let got=complete(cell,Tracked(pt),Tracked(reader),Tracked(timeout),Ghost(issued),Ghost(true));
        assert(issued.sends[0]==issued.sends.last());
        assert(reader@.contains(issued.sends[0].start));
        let reported=if cfg!(timeout_ignores_signal_control) {false} else {got};
        (reported,false,notice)
    } else {
        let got=complete(cell,Tracked(pt),Tracked(reader),Tracked(timeout),Ghost(r),Ghost(true));
        let (notify,Ghost(log))=publish_after(cell,Tracked(pt),Tracked(writer),Tracked(release),
            Ghost(r.base),Ghost(r.last()+1),Ghost(IDLE),Ghost(Seq::empty()));
        assert(!notify);
        let next=consume_after(cell,Op::Claim,Tracked(pt),Tracked(reader),Tracked(retry),
            Ghost(r.base),Ghost(r.last()+2),Ghost(log));
        assert(log[0]==log.last());
        assert(reader@.contains(log[0].start));
        (got,next,Ghost(None))
    }
}
}

verus! {
// A publisher may run only after the next wait has already enrolled.
// This operation is closed under repetition: an arbitrary finite prefix
// of expired waits leaves a new WAITING word, never an inherited notice.
fn expired_round(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(reader):Tracked<&mut ViewSeen>,Tracked(timeout):Tracked<ReleaseViewSeen>,
    Tracked(retry):Tracked<ReleaseViewSeen>,Ghost(r):Ghost<Round>)->(out:Ghost<Round>)
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),r.sends.len()==0,
        old(reader)@.contains(r.consumer),
    ensures cell.loc()==final(pt).loc(),out@.current(*final(pt)),out@.sends.len()==0,
        out@.base==r.base,out@.registered==r.registered+2,out@.consumer==final(reader)@,
        forall|n:Notice| n.registered<=r.registered ==> !#[trigger] current_notice(out@,n),
{
    let got=complete(cell,Tracked(pt),Tracked(reader),Tracked(timeout),Ghost(r),Ghost(true));
    assert(!got);
    register(cell,Tracked(pt),Tracked(reader),Tracked(retry),Ghost(r.base),Ghost(r.last()+1))
}

// A late publisher owns the fresh registration's notice, not the
// preceding expired wait. Return a cut that can be extended by any
// number of coalescing publishers before the waiter resumes.
fn delayed_release(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(reader):Tracked<&mut ViewSeen>,Tracked(writer):Tracked<&mut ViewSeen>,
    Tracked(timeout):Tracked<ReleaseViewSeen>,Tracked(retry):Tracked<ReleaseViewSeen>,
    Tracked(release):Tracked<ReleaseViewSeen>,Ghost(r):Ghost<Round>)
    ->(out:(bool,Ghost<Round>,Ghost<Option<Notice>>))
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),r.sends.len()==0,
        old(reader)@.contains(r.consumer),
    ensures cell.loc()==final(pt).loc(),out.1@.current(*final(pt)),out.1@.sends.len()==1,
        out.1@.consumer==final(reader)@,out.1@.sends[0].start==old(writer)@,
        out.0,out.2@.is_some(),current_notice(out.1@,out.2@.unwrap()),
        out.2@.unwrap().registered==r.registered+2,out.2@.unwrap().published==final(writer)@,
        forall|n:Notice| n.registered<=r.registered ==> !#[trigger] current_notice(out.1@,n),
{
    let next=expired_round(cell,Tracked(pt),Tracked(reader),Tracked(timeout),Tracked(retry),Ghost(r));
    let out=issue(cell,Tracked(pt),Tracked(writer),Tracked(release),next);
    assert(out.1@.sends[0]==out.1@.sends.last());
    out
}

// At the consumer's next guard acquisition after the current notifier
// released the sleeping mutex, the predicate cannot ask to wait again.
// An arbitrary release sequence, including signals after notification,
// is then acquired by the terminal swap.
fn resume_current(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(reader):Tracked<&mut ViewSeen>,Tracked(done):Tracked<ReleaseViewSeen>,
    Ghost(r):Ghost<Round>,Ghost(n):Ghost<Notice>,Ghost(h):Ghost<Seq<Section>>,Ghost(i):Ghost<int>)
    ->(got:bool)
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),old(reader)@.contains(r.consumer),
        current_notice(r,n),serial(h),0<=i<h.len(),
        h[i].entry.contains(n.published),old(reader)@.contains(h.last().exit),
    ensures got,cell.loc()==final(pt).loc(),frontier(*final(pt),r.base,r.last()+1,IDLE),
        forall|k:int|0<=k<r.sends.len() ==> #[trigger] final(reader)@.contains(r.sends[k].start),
{
    let sleep=inspect_guard(cell,Tracked(pt),Tracked(reader),Ghost(r),Ghost(h));
    assert(!sleep);
    complete(cell,Tracked(pt),Tracked(reader),Tracked(done),Ghost(r),Ghost(false))
}
}

verus! {
// A second publisher can coalesce after notify_one but before the
// consumer reacquires the sleep guard. No edge from the second producer
// to that guard is needed: its own Release RMW must also be acquired.
fn merge_while_resuming(cell:&PAtomicWeakU8,Tracked(pt):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(reader):Tracked<&mut ViewSeen>,Tracked(writer):Tracked<&mut ViewSeen>,
    Tracked(release):Tracked<ReleaseViewSeen>,Tracked(done):Tracked<ReleaseViewSeen>,
    Ghost(r):Ghost<Round>,Ghost(n):Ghost<Notice>,Ghost(h):Ghost<Seq<Section>>,Ghost(i):Ghost<int>)
    ->(out:(bool,bool))
    requires cell.loc()==old(pt).loc(),r.current(*old(pt)),old(reader)@.contains(r.consumer),
        current_notice(r,n),serial(h),0<=i<h.len(),
        h[i].entry.contains(n.published),old(reader)@.contains(h.last().exit),
    ensures !out.0 && out.1,cell.loc()==final(pt).loc(),frontier(*final(pt),r.base,r.last()+2,IDLE),
        final(reader)@.contains(old(writer)@),
        forall|k:int|0<=k<r.sends.len() ==> #[trigger] final(reader)@.contains(r.sends[k].start),
{
    let (notify,Ghost(next),_)=issue(cell,Tracked(pt),Tracked(writer),Tracked(release),Ghost(r));
    let got=resume_current(cell,Tracked(pt),Tracked(reader),Tracked(done),Ghost(next),
        Ghost(n),Ghost(h),Ghost(i));
    assert(next.sends[next.sends.len()-1]==next.sends.last());
    assert(reader@.contains(next.sends[next.sends.len()-1].start));
    assert forall|k:int|0<=k<r.sends.len() implies #[trigger] reader@.contains(r.sends[k].start) by {
        assert(next.sends[k]==r.sends[k]);
    }
    (notify,got)
}
}
