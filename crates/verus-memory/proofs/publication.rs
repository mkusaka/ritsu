use vstd::prelude::*;

include!("../src/transitions.rs");

// Match signatures explicitly so drift is caught at expansion time.
macro_rules! checked_items {
    ($slot:item $error:item
     fn publish<T>($p:ident: &mut Slot<T>, $v:ident: T) -> Result<(), T> $publish:block
     fn take<T>($r:ident: &mut Slot<T>) -> Result<T, TryTakeError> $take:block
     fn close<T>($c:ident: &mut Slot<T>) -> Slot<T> $close:block
    ) => {
        verus! {
            $slot
            $error

            fn publish<T>($p: &mut Slot<T>, $v: T) -> (out: Result<(), T>)
                ensures published(*old($p), $v, *final($p), out),
            $publish

            fn take<T>($r: &mut Slot<T>) -> (out: Result<T, TryTakeError>)
                ensures taken(*old($r), *final($r), out),
            $take

            fn close<T>($c: &mut Slot<T>) -> (out: Slot<T>)
                ensures *final($c) == Slot::<T>::Closed, out == *old($c),
            $close
        }
    };
}

slot_transitions!(checked_items);

verus! {

spec fn published<T>(pre: Slot<T>, v: T, post: Slot<T>, out: Result<(), T>) -> bool {
    match pre {
        Slot::Empty => post == Slot::Full(v) && out == Ok(()),
        _ => post == pre && out == Err(v),
    }
}

spec fn taken<T>(pre: Slot<T>, post: Slot<T>, out: Result<T, TryTakeError>) -> bool {
    match pre {
        Slot::Empty => post == pre && out == Err(TryTakeError::Empty),
        Slot::Full(v) => post == Slot::<T>::Closed && out == Ok(v),
        Slot::Closed => post == pre && out == Err(TryTakeError::Closed),
    }
}

// The ghost history retains the committed value. Counters record events,
// so a second take of an identical value would still break conservation.
struct State<T> {
    open: bool,
    full: bool,
    payload: Option<T>,
    commits: nat,
    takes: nat,
    discards: nat,
}

enum Event<T> {
    Publish(T),
    Take(T),
    Abandon,
    Close,
    Stutter,
}

spec fn initial<T>(s: State<T>) -> bool {
    &&& s.open && !s.full && s.payload.is_none()
    &&& s.commits == 0 && s.takes == 0 && s.discards == 0
}

spec fn valid<T>(s: State<T>) -> bool {
    &&& (s.commits == 1 <==> s.payload.is_some())
    &&& s.commits <= 1
    &&& s.commits == s.takes + s.discards + (if s.full { 1nat } else { 0nat })
    &&& (s.open ==> s.commits == 0)
    &&& (s.full ==> !s.open)
}

spec fn step<T>(s: State<T>, e: Event<T>, t: State<T>) -> bool {
    match e {
        Event::Publish(v) => s.open && t == (State {
            open: false, full: true, payload: Some(v), commits: s.commits + 1, ..s
        }),
        Event::Take(v) => s.full && Some(v) == s.payload && t == (State {
            full: false, takes: s.takes + 1, ..s
        }),
        Event::Abandon => s.open && t == (State { open: false, ..s }),
        Event::Close => t == (State {
            open: false, full: false,
            discards: s.discards + (if s.full { 1nat } else { 0nat }), ..s
        }),
        Event::Stutter => t == s,
    }
}

proof fn base<T>(s: State<T>)
    requires initial(s),
    ensures valid(s), represents(s, Slot::<T>::Empty),
{}

proof fn inductive<T>(s: State<T>, e: Event<T>, t: State<T>)
    requires valid(s), step(s, e, t),
    ensures
        valid(t),
        t.takes <= 1,
        t.discards <= 1,
        s.commits > 0 ==> t.payload == s.payload,
        !s.open && !s.full ==> t == s,
{
    match e {
        Event::Publish(_) => {},
        Event::Take(_) => {},
        Event::Abandon => {},
        Event::Close => {},
        Event::Stutter => {},
    }
}

spec fn represents<T>(s: State<T>, slot: Slot<T>) -> bool {
    &&& valid(s)
    &&& match slot {
        Slot::Empty => s.open,
        Slot::Full(v) => s.full && s.payload == Some(v),
        Slot::Closed => !s.open && !s.full,
    }
}

proof fn refine_publish<T>(s: State<T>, pre: Slot<T>, v: T, post: Slot<T>, out: Result<(), T>)
    -> (t: State<T>)
    requires represents(s, pre), published(pre, v, post, out),
    ensures
        represents(t, post),
        match out {
            Ok(()) => step(s, Event::Publish(v), t),
            Err(returned) => returned == v && step(s, Event::Stutter, t),
        },
{
    match pre {
        Slot::Empty => {
            let t = State {
                open: false, full: true, payload: Some(v), commits: s.commits + 1, ..s
            };
            inductive(s, Event::Publish(v), t);
            t
        },
        _ => s,
    }
}

proof fn refine_take<T>(s: State<T>, pre: Slot<T>, post: Slot<T>, out: Result<T, TryTakeError>)
    -> (t: State<T>)
    requires represents(s, pre), taken(pre, post, out),
    ensures
        represents(t, post),
        match out {
            Ok(v) => step(s, Event::Take(v), t) && t.takes == 1,
            Err(_) => step(s, Event::Stutter, t),
        },
{
    match pre {
        Slot::Full(v) => {
            let t = State { full: false, takes: s.takes + 1, ..s };
            inductive(s, Event::Take(v), t);
            t
        },
        _ => s,
    }
}

// Both endpoint destructors use close. A publisher with its right intact
// cannot encounter Full. Closing an already closed slot is a stutter.
proof fn refine_close<T>(s: State<T>, pre: Slot<T>, post: Slot<T>, retired: Slot<T>)
    -> (t: State<T>)
    requires represents(s, pre), post == Slot::<T>::Closed, retired == pre,
    ensures
        represents(t, post),
        step(s, Event::Close, t),
        s.open ==> step(s, Event::Abandon, t),
        match retired {
            Slot::Full(v) => s.payload == Some(v) && t.discards == 1 && t.takes == 0,
            _ => t.discards == s.discards,
        },
{
    let t = State {
        open: false, full: false,
        discards: s.discards + (if s.full { 1nat } else { 0nat }), ..s
    };
    inductive(s, Event::Close, t);
    t
}

} // verus!

fn main() {}
