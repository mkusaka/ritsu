// The same token tree is used by the stable const fn and both Verus modes.
// Match the signature explicitly so unsupported changes break this harness.
use vstd::prelude::*;
include!("../src/machine.rs");
macro_rules! check_step {
    ($s:item $e:item $a:item
     $(#[$attr:meta])* pub const fn step($state:ident: State, $event:ident: Event)
         -> (State, Effect) $body:block
     $(#[$apply_attr:meta])* pub const fn apply($before:ident: State, $input:ident: Event)
         -> (State, Effect, bool) $decision:block
     $(#[$retire_attr:meta])* pub const fn retire($start:ident: State) -> State $retire:block) => {
        verus! {
            $s
            $e
            $a
            pub open spec fn model($state: State, $event: Event) -> (State, Effect) $body

            pub fn step($state: State, $event: Event) -> (result: (State, Effect))
                ensures result == model($state, $event),
            $body

            pub fn apply($before: State, $input: Event) -> (result: (State, Effect, bool))
                ensures
                    (result.0, result.1) == model($before, $input),
                    result.2 <==> (
                        ($before == State::Idle && ($input == Event::Wake || $input == Event::Cancel))
                        || ($before == State::Notified && $input == Event::Pending)
                    ),
            $decision

            pub fn retire($start: State) -> (out: State)
                ensures out == State::Terminal,
            $retire
        }
    }
}
define_machine!(check_step, [const]);
fn main() {}
