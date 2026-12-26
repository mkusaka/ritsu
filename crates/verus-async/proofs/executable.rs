// The same token tree is used by the stable const fn and both Verus modes.
// Match the signature explicitly so unsupported changes break this harness.
use vstd::prelude::*;
include!("../src/machine.rs");
macro_rules! check_step {
    ($s:item $e:item $a:item
     $(#[$attr:meta])* pub const fn step($state:ident: State, $event:ident: Event)
         -> (State, Effect) $body:block) => {
        verus! {
            $s
            $e
            $a
            pub open spec fn model($state: State, $event: Event) -> (State, Effect) $body

            pub fn step($state: State, $event: Event) -> (result: (State, Effect))
                ensures result == model($state, $event),
            $body
        }
    }
}
define_machine!(check_step, [const]);
fn main() {}
