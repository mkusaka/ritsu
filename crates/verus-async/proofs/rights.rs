// Per-task conservation under serialized lifecycle and queue actions.
use vstd::prelude::*;
include!("../src/machine.rs");
define_machine!(verus, [open spec]);

verus! {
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

proof fn begin_needs_claim(s: Rights, t: Rights)
    requires valid(s), dispatch(s, Event::Begin, t),
    ensures
        s.claimed == 1, s.polling == 0,
        t.polling == 1, tickets(t) == 0,
{}
}

fn main() {}
