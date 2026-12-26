// Per-task conservation under serialized lifecycle and queue actions.
use vstd::prelude::*;
include!("../src/machine.rs");
define_machine!(verus, [open spec]);

include!("../src/join.rs");

macro_rules! checked_join {
    ($slot:item
     pub fn finish<R, W>($s:ident: &mut Slot<R, W>, $v:ident: R) -> Result<Option<W>, R> $finish:block
     pub fn unregister<R, W>($u:ident: &mut Slot<R, W>) -> Option<W> $unregister:block
     pub fn observe<R, W>($r:ident: &mut Slot<R, W>, $n:ident: Option<W>) -> (Slot<R, W>, Option<W>) $observe:block
    ) => {
        verus! {
            $slot

            fn finish<R, W>($s: &mut Slot<R, W>, $v: R) -> (out: Result<Option<W>, R>)
                ensures finished(*old($s), $v, *final($s), out),
            $finish

            fn unregister<R, W>($u: &mut Slot<R, W>) -> (out: Option<W>)
                ensures unregistered(*old($u), *final($u), out),
            $unregister

            fn observe<R, W>($r: &mut Slot<R, W>, $n: Option<W>) -> (out: (Slot<R, W>, Option<W>))
                ensures observed(*old($r), $n, *final($r), out),
            $observe
        }
    };
}
join_transitions!(checked_join);

verus! {
spec fn finished<R, W>(pre: Slot<R, W>, v: R, post: Slot<R, W>, out: Result<Option<W>, R>) -> bool {
    match pre {
        Slot::Waiting(w) => post == Slot::<R, W>::Finished(v) && out == Ok(w),
        _ => post == pre && out == Err(v),
    }
}

spec fn unregistered<R, W>(pre: Slot<R, W>, post: Slot<R, W>, out: Option<W>) -> bool {
    match pre {
        Slot::Waiting(w) => post == Slot::<R, W>::Waiting(None) && out == w,
        _ => post == pre && out == None::<W>,
    }
}

spec fn observed<R, W>(pre: Slot<R, W>, n: Option<W>, post: Slot<R, W>, out: (Slot<R, W>, Option<W>)) -> bool {
    &&& out.0 == pre
    &&& match pre {
        Slot::Waiting(_) => post == Slot::<R, W>::Waiting(n) && out.1 == None::<W>,
        _ => post == Slot::<R, W>::Taken && out.1 == n,
    }
}

struct Rights {
    state: State,
    owed: nat,        // an enqueue is outstanding
    queued: nat,      // physically in the queue
    claimed: nat,     // popped, Begin has not yet run
    polling: nat,
    cleanup: nat,     // terminal future awaiting owner destruction
    destroyed: nat,
    written: nat,     // logical join resolution, independent of consumption
    available: nat,
    consumed: nat,
}

spec fn tickets(s: Rights) -> nat { s.owed + s.queued + s.claimed }

spec fn running(s: State) -> bool {
    s == State::Running || s == State::Notified || s == State::Cancelling
}

spec fn valid(s: Rights) -> bool {
    &&& s.polling == (if running(s.state) { 1nat } else { 0nat })
    &&& if s.state == State::Terminal {
        &&& tickets(s) + s.cleanup + s.destroyed == 1
        &&& s.destroyed <= s.written
    } else {
        &&& s.cleanup + s.destroyed == 0
        &&& tickets(s) == (if s.state == State::Queued { 1nat } else { 0nat })
        &&& s.written > 0 ==> running(s.state)
    }
    &&& s.available + s.consumed == s.written
    &&& s.written <= 1
}

spec fn resolution(s: Rights) -> Rights {
    Rights { written: s.written + 1, available: s.available + 1, ..s }
}

spec fn dispatch(s: Rights, e: Event, t: Rights) -> bool {
    let (state, effect) = step(s.state, e);
    let u = Rights { state, ..s };
    &&& (e == Event::Begin ==> s.claimed == 1 && s.state == State::Queued)
    &&& (e == Event::Ready ==> s.polling == 1 && s.written == 1)
    &&& (e == Event::Pending ==> s.polling == 1 && s.written == 0)
    &&& t == match effect {
        Effect::Poll => Rights {
            claimed: (s.claimed - 1) as nat, polling: s.polling + 1, ..u
        },
        Effect::Enqueue => Rights { owed: s.owed + 1, polling: 0, ..u },
        // Queued abort reuses its ticket. Idle abort publishes a cleanup ticket.
        Effect::Drop if s.state == State::Idle => Rights { owed: s.owed + 1, ..u },
        Effect::Drop if s.state == State::Queued => u,
        Effect::Drop | Effect::Complete => Rights { polling: 0, cleanup: s.cleanup + 1, ..u },
        Effect::None if e == Event::Pending => Rights { polling: 0, ..u },
        Effect::None => u,
    }
}

spec fn queue_or_join(s: Rights, t: Rights) -> bool {
    ||| (s.owed == 1 && t == (Rights { owed: 0, queued: s.queued + 1, ..s }))
    ||| (s.queued == 1 && t == (Rights { queued: 0, claimed: s.claimed + 1, ..s }))
    ||| (s.claimed == 1 && s.state == State::Terminal &&
        t == (Rights { claimed: 0, cleanup: s.cleanup + 1, ..s }))
    // A result may be observed before the completing poll returns.
    ||| (s.polling == 1 && s.written == 0 && t == resolution(s))
    ||| (s.available == 1 && t == (Rights {
        available: 0, consumed: s.consumed + 1, ..s }))
    ||| (s.cleanup == 1 && {
        let u = if s.written == 0 { resolution(s) } else { s };
        t == (Rights { cleanup: 0, destroyed: s.destroyed + 1, ..u })
    })
}

proof fn spawn()
    ensures valid(Rights {
        state: State::Queued, owed: 1, queued: 0, claimed: 0, polling: 0,
        cleanup: 0, destroyed: 0, written: 0, available: 0, consumed: 0,
    }),
{}

proof fn conservation(s: Rights, t: Rights, e: Event)
    requires valid(s), dispatch(s, e, t) || queue_or_join(s, t),
    ensures
        valid(t),
        tickets(t) + t.polling + t.cleanup + t.destroyed <= 1,
        s.destroyed <= t.destroyed <= 1,
        s.written <= t.written <= 1,
        s.consumed <= t.consumed <= 1,
        t.consumed <= t.written,
        s.state == State::Terminal ==> t.state == State::Terminal,
{}

// Apply the executable decision followed by exactly its requested insertion.
// The caller is responsible for holding a live queue and publishing once.
spec fn publish_if_requested(t: Rights, enqueue: bool) -> Rights {
    if enqueue { Rights { owed: 0, queued: t.queued + 1, ..t } } else { t }
}

proof fn apply_refines_dispatch(s: Rights, e: Event, t: Rights)
    requires valid(s), dispatch(s, e, t),
    ensures ({
        let (next, effect, enqueue) = apply(s.state, e);
        let u = publish_if_requested(t, enqueue);
        &&& next == t.state
        &&& effect == step(s.state, e).1
        &&& t.owed == s.owed + (if enqueue { 1nat } else { 0nat })
        &&& enqueue ==> queue_or_join(t, u)
        &&& valid(u)
        &&& u.owed == s.owed
        &&& u.queued == s.queued + (if enqueue { 1nat } else { 0nat })
        &&& u.claimed + (if effect == Effect::Poll { 1nat } else { 0nat }) == s.claimed
        &&& s.state == State::Idle && e == Event::Cancel ==>
            u.state == State::Terminal && u.queued == 1
        &&& s.state == State::Queued && e == Event::Cancel ==>
            u.state == State::Terminal && tickets(u) == 1 && u.claimed == s.claimed
    }),
{
    conservation(s, t, e);
    let enqueue = apply(s.state, e).2;
    if enqueue {
        let u = publish_if_requested(t, true);
        assert(t.owed == 1);
        assert(queue_or_join(t, u));
        conservation(t, u, e);
    }
}

// A queued cancellation may race a worker between pop and Begin. Terminal
// claims go straight to cleanup even though Begin itself returns no effect.
proof fn cancel_after_claim(s: Rights)
    requires valid(s), s.state == State::Queued, s.claimed == 1,
    ensures ({
        let t = Rights { state: State::Terminal, ..s };
        let u = Rights { claimed: 0, cleanup: 1, ..t };
        &&& dispatch(s, Event::Cancel, t)
        &&& apply(s.state, Event::Cancel) == (State::Terminal, Effect::Drop, false)
        &&& apply(t.state, Event::Begin) == (State::Terminal, Effect::None, false)
        &&& queue_or_join(t, u)
        &&& valid(u) && tickets(u) == 0 && u.polling == 0
    }),
{}

proof fn begin_needs_claim(s: Rights, t: Rights)
    requires valid(s), dispatch(s, Event::Begin, t),
    ensures
        s.claimed == 1, s.polling == 0,
        t.polling == 1, tickets(t) == 0,
{}
// One generation of a join. Recycling starts a different generation.
spec fn represents<R, W>(s: Rights, slot: Slot<R, W>) -> bool {
    &&& valid(s)
    &&& match slot {
        Slot::Waiting(_) => s.written == 0,
        Slot::Finished(_) => s.available == 1,
        Slot::Taken => s.consumed == 1,
    }
}

proof fn finish_refines_resolution<R, W>(
    s: Rights, pre: Slot<R, W>, v: R, post: Slot<R, W>, out: Result<Option<W>, R>,
) -> (t: Rights)
    requires
        represents(s, pre), finished(pre, v, post, out),
        s.polling == 1 || s.written == 1,
    ensures
        represents(t, post),
        match out {
            Ok(_) => queue_or_join(s, t) && t.written == 1 && t.available == 1,
            Err(_) => t == s && post == pre,
        },
{
    match pre {
        Slot::Waiting(_) => {
            let t = resolution(s);
            conservation(s, t, Event::Ready);
            t
        },
        _ => s,
    }
}

proof fn observe_refines_consumption<R, W>(
    s: Rights, pre: Slot<R, W>, next: Option<W>, post: Slot<R, W>, out: (Slot<R, W>, Option<W>),
) -> (t: Rights)
    requires represents(s, pre), observed(pre, next, post, out),
    ensures
        represents(t, post),
        match out.0 {
            Slot::Finished(_) => queue_or_join(s, t) && s.consumed == 0 && t.consumed == 1,
            _ => s == t,
        },
{
    match pre {
        Slot::Finished(_) => {
            let t = Rights { available: 0, consumed: s.consumed + 1, ..s };
            conservation(s, t, Event::Ready);
            t
        },
        _ => s,
    }
}

proof fn unregister_preserves_rights<R, W>(
    s: Rights, pre: Slot<R, W>, post: Slot<R, W>, out: Option<W>,
)
    requires represents(s, pre), unregistered(pre, post, out),
    ensures represents(s, post), !matches!(post, Slot::Waiting(Some(_))),
{}

// The owner has taken the job out of circulation. Pending queue entries are
// logically invalidated by the terminal state and cannot grant poll access.
// Destruction of a previously retired job is forbidden.
spec fn owner_retire(s: Rights) -> Rights {
    Rights { state: retire(s.state), owed: 0, queued: 0, claimed: 0,
        polling: 0, cleanup: 1, ..s }
}

proof fn retire_invalidates_tickets(s: Rights)
    requires valid(s), s.destroyed == 0,
    ensures ({
        let t = owner_retire(s);
        &&& valid(t)
        &&& t.state == State::Terminal
        &&& t.cleanup == 1 && tickets(t) + t.polling == 0
        &&& t.written == s.written && t.consumed == s.consumed
        &&& apply(t.state, Event::Begin) == (State::Terminal, Effect::None, false)
        &&& apply(t.state, Event::Wake) == (State::Terminal, Effect::None, false)
    }),
{}

// Sender destruction can occur during poll unwind or after owner retirement.
// In the latter case it discharges cleanup, without replacing a prior result.
proof fn cleanup_refines_sender_drop<R, W>(
    s: Rights, pre: Slot<R, W>, cancelled: R, post: Slot<R, W>, out: Result<Option<W>, R>,
) -> (t: Rights)
    requires
        represents(s, pre), s.destroyed == 0,
        finished(pre, cancelled, post, out),
    ensures
        queue_or_join(owner_retire(s), t), represents(t, post),
        t.state == State::Terminal && t.written == 1 && t.destroyed == 1,
        t.consumed == s.consumed,
        s.written == 1 ==> post == pre,
        s.written == 0 ==> post == Slot::<R, W>::Finished(cancelled),
{
    retire_invalidates_tickets(s);
    let u = owner_retire(s);
    let v = if s.written == 0 { resolution(u) } else { u };
    let t = Rights { cleanup: 0, destroyed: 1, ..v };
    conservation(u, t, Event::Cancel);
    match pre {
        Slot::Waiting(_) => {},
        Slot::Finished(_) => {},
        Slot::Taken => {},
    }
    t
}
}

fn main() {}
