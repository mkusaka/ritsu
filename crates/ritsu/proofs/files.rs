//! A request has one start/cancel decision and one terminal release. Check
//! the driver's real dispatch function against the same state transitions as
//! the shared atomic gate, assuming a single consumer per accepted request.
use vstd::prelude::*;
include!("../src/files_policy.rs");
include!("../src/uring_transition.rs");

macro_rules! checked {
    ($p:item $d:item
     fn fallback($policy:ident: Policy, $unavailable:ident: bool) -> bool $fb:block
     pub(crate) fn dispatch($started:ident: bool, $length:ident: usize, $write:ident: bool) -> Dispatch $body:block) => {
        verus! {
            $p
            $d
            fn fallback($policy: Policy, $unavailable: bool) -> (out: bool)
                ensures out <==> $policy == Policy::Auto && $unavailable,
            $fb

            spec fn action($started: bool, $length: usize, $write: bool) -> Dispatch $body
            fn dispatch($started: bool, $length: usize, $write: bool) -> (out: Dispatch)
                ensures out == action($started, $length, $write),
                    (out == Dispatch::Cancelled) <==> !$started,
                    (out == Dispatch::Empty) <==> $started && $length == 0,
                    (out == Dispatch::Read) <==> $started && $length > 0 && !$write,
                    (out == Dispatch::Write) <==> $started && $length > 0 && $write,
            $body
        }
    }
}
file_policy!(checked);

macro_rules! gate {
    ($event:item fn transition($b:ident: u8, $a:ident: Action) -> Option<u8> $body:block) => {
        verus! {
            $event
            spec fn decide($b:u8, $a:Action) -> Option<u8> $body
        }
    }
}
gate_transition!(gate);

verus! {
spec fn try_start(state: u8) -> u8 {
    match decide(state, Action::Start) {
        Some(next) => next,
        None => state,
    }
}

proof fn single_dispatch(state:u8, length:usize, write:bool)
    requires state == 0 || state == 2,
    ensures
        state == 2 ==> action(decide(state, Action::Start).is_some(), length, write) == Dispatch::Cancelled,
        state == 0 && length > 0 && write ==>
            action(decide(state, Action::Start).is_some(), length, write) == Dispatch::Write,
        state == 0 && length > 0 && !write ==>
            action(decide(state, Action::Start).is_some(), length, write) == Dispatch::Read,
        decide(try_start(state), Action::Start).is_none(),
        decide(try_start(state), Action::Cancel).is_none(),
        decide(try_start(state), Action::Finish) == Some(3u8),
        forall |event:Action| decide(3u8,event).is_none(),
{}
}
fn main() {}
