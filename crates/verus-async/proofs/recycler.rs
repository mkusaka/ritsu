// Projection of one completed Task's Parts and the next acquisition.
// Allocation names are ghost identities, independent of registry indices.
use vstd::prelude::*;

verus! {
enum Join { Finished, Taken, Empty }

struct Parts {
    signal: nat,
    join: nat,
    generation: nat,
    slot: nat,
    // Include the owner's reference and all aliases that prevent get_mut.
    signal_refs: nat,
    join_refs: nat,
    state: Join,
}

spec fn owned(p: Parts) -> bool {
    p.signal_refs >= 1 && p.join_refs >= 1
}

spec fn take(p: Parts) -> Option<Parts> {
    if p.state == Join::Finished {
        Some(Parts { state: Join::Taken, ..p })
    } else {
        None
    }
}

spec fn release(p: Parts, size: nat, len: nat) -> Option<Parts> {
    if size > 256 || len >= 256 || p.join_refs != 1 || p.signal_refs != 1 {
        None
    } else {
        Some(Parts { state: Join::Empty, ..p })
    }
}

// A miss drops the owner's references. Aliases, if any, survive independently.
spec fn remaining(p: Parts, spare: Option<Parts>) -> (nat, nat) {
    if spare.is_some() {
        (p.signal_refs, p.join_refs)
    } else {
        ((p.signal_refs - 1) as nat, (p.join_refs - 1) as nat)
    }
}

spec fn cached(p: Parts) -> bool {
    p.signal_refs == 1 && p.join_refs == 1 && p.state == Join::Empty
}

// The next request pops this spare if present. A different spare or an
// empty cache is represented by fresh names relative to the old pair.
spec fn acquire(old: Parts, spare: Option<Parts>, compatible: bool, slot: nat) -> Parts {
    let fresh = Parts {
        signal: old.signal + 1, join: old.join + 1,
        generation: old.generation + 1, slot,
        signal_refs: 1, join_refs: 1, state: Join::Empty,
    };
    match spare {
        Some(p) if p.signal_refs == 1 => Parts {
            signal: p.signal,
            join: if compatible { p.join } else { fresh.join },
            ..fresh
        },
        _ => fresh,
    }
}

proof fn take_once(p: Parts)
    requires p.state == Join::Finished,
    ensures ({
        let t = Parts { state: Join::Taken, ..p };
        &&& take(p) == Some(t)
        &&& take(t) == None
    }),
{}

proof fn pool_admission(p: Parts, size: nat, len: nat)
    requires owned(p), p.state == Join::Taken,
    ensures ({
        let spare = release(p, size, len);
        &&& spare.is_some() <==> size <= 256 && len < 256 &&
            p.signal_refs == 1 && p.join_refs == 1
        &&& spare.is_some() ==> cached(spare.unwrap()) && len + 1 <= 256
        &&& spare.is_some() ==> take(spare.unwrap()) == None
    }),
{}

proof fn miss_cleanup(p: Parts, size: nat, len: nat)
    requires owned(p), release(p, size, len).is_none(),
    ensures ({
        let (signals, joins) = remaining(p, release(p, size, len));
        &&& signals + 1 == p.signal_refs
        &&& joins + 1 == p.join_refs
        &&& (signals == 0 <==> p.signal_refs == 1)
        &&& (joins == 0 <==> p.join_refs == 1)
    }),
{}

proof fn identity_across_reuse(p: Parts, size: nat, len: nat, compatible: bool, slot: nat)
    requires owned(p), p.state == Join::Taken,
    ensures ({
        let spare = release(p, size, len);
        let n = acquire(p, spare, compatible, slot);
        &&& n.generation > p.generation && n.slot == slot
        &&& cached(n) && take(n) == None
        &&& (n.signal == p.signal <==> spare.is_some())
        &&& (n.join == p.join <==> spare.is_some() && compatible)
        &&& n.signal == p.signal ==> p.signal_refs == 1 && p.join_refs == 1
        &&& n.join == p.join ==> p.join_refs == 1 && p.signal_refs == 1
    }),
{}

// A retained waker or queued Arc keeps the old signal distinct even if the
// owner immediately reuses the same slot. Also covers a still-live sender.
proof fn stale_alias(p: Parts, size: nat, len: nat, compatible: bool)
    requires owned(p), p.state == Join::Taken, p.signal_refs > 1 || p.join_refs > 1,
    ensures ({
        let spare = release(p, size, len);
        let n = acquire(p, spare, compatible, p.slot);
        &&& spare.is_none()
        &&& n.slot == p.slot && n.signal > p.signal && n.join > p.join
    }),
{}

// Renaming fresh allocations with larger ghost names lets us preserve
// exclusion of *all* previous stale names by induction over acquisitions.
proof fn preserve_stale_exclusion(p: Parts, stale: nat, size: nat, len: nat,
                                  compatible: bool, slot: nat)
    requires owned(p), p.state == Join::Taken, stale < p.signal,
    ensures stale < acquire(p, release(p, size, len), compatible, slot).signal,
{}

// A failed downcast discards only the old erased join. The unique signal
// can still move to the next task.
proof fn incompatible_join(p: Parts, slot: nat)
    requires cached(p),
    ensures ({
        let n = acquire(p, Some(p), false, slot);
        let (_, joins) = remaining(p, None);
        &&& n.signal == p.signal && n.join != p.join
        &&& joins == 0 && n.state == Join::Empty
    }),
{}

proof fn acquisition_fallback(p: Parts, compatible: bool, slot: nat)
    requires owned(p), p.signal_refs > 1,
    ensures ({
        let n = acquire(p, Some(p), compatible, slot);
        &&& n.signal != p.signal && n.join != p.join
    }),
{}
}

fn main() {}

verus! {
// Deferred storage is invisible to acquire. Rc uniqueness was checked
// before deferral. Only alias retirement can make the old signal usable.
spec fn delayed(p:Parts,size:nat,len:nat)->bool {
    owned(p) && p.state==Join::Empty && p.join_refs==1 && size<=256 && len<256
}

proof fn retry_return(p:Parts,size:nat,len:nat,refs:nat,current:Parts)
    requires delayed(p,size,len),refs>=1,owned(current),current.state==Join::Taken,
        current.join_refs==1,
    ensures ({
        let prior=Parts{signal_refs:refs,..p};
        let hit=release(prior,size,len);
        let after=len+if hit.is_some(){1nat}else{0nat};
        let keep=after<256;
        &&& hit.is_some() <==> refs==1
        &&& hit.is_some() ==> cached(hit.unwrap())
        &&& after+if keep {1nat}else{0nat}<=256
        &&& keep && current.signal_refs>1 ==>
            delayed(Parts{state:Join::Empty,..current},size,after)
        &&& refs>1 ==> acquire(prior,hit,true,p.slot).signal!=p.signal
    }),
{}
}
