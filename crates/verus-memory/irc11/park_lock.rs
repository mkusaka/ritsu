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
        out.0==(r.sends.len()==0),out.1@.registered==r.registered,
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
