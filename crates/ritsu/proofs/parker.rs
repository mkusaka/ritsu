// Any finite history of atomic cuts for a single consumer and many producers.
// The condvar protocol and Acquire/Release publication run under Loom.
use vstd::prelude::*;
use vstd::atomic::PAtomicU8;
include!("../src/primitives/park_steps.rs");

macro_rules! checked {
    ($i:item $s:item $w:item
        fn consumed($p:ident:u8)->bool $body:block
        fn must_notify($q:ident:u8)->bool $notify:block
    ) => {
        verus! {
            $i $s $w
            fn consumed($p:u8)->(out:bool)
                ensures out == ($p == SIGNAL),
            $body
            fn must_notify($q:u8)->(out:bool)
                ensures out == ($q == WAITING),
            $notify
        }
    };
}
park_steps!(checked);

verus! {
enum Action { Publish, Claim, Finish, Timeout }

// A pending claim can complete on a publication or timeout. A delayed
// condvar notification cannot itself create a token. Inapplicable
// actions stutter, as on a spurious return from wait.
fn history(trace:Vec<Action>) {
    let (signal, Tracked(mut perm)) = PAtomicU8::new(IDLE);
    let mut pending = false;
    let mut token = false;
    let ghost mut published:int = 0;
    let ghost mut taken:int = 0;
    let mut i = 0usize;
    while i < trace.len()
        invariant
            i <= trace.len(), perm.id() == signal.id(),
            perm.value() == (if token { SIGNAL } else if pending { WAITING } else { IDLE }),
            published == taken + (if token { 1int } else { 0int }),
        decreases trace.len() - i,
    {
        match &trace[i] {
            Action::Publish => {
                let prev = signal.swap(Tracked(&mut perm), SIGNAL);
                let notify = must_notify(prev);
                assert(notify == (pending && !token));
                if !token {
                    proof { published = published + 1; }
                }
                token = true;
            }
            Action::Claim => {
                if !pending {
                    let prev = signal.fetch_sub_wrapping(Tracked(&mut perm), 1);
                    let ready = consumed(prev);
                    assert(ready == token);
                    if ready {
                        proof { taken = taken + 1; }
                    }
                    pending = !ready;
                    token = false;
                }
            }
            action => {
                let timeout = match action { Action::Timeout => true, _ => false };
                if pending && (timeout || signal.load(Tracked(&perm)) != WAITING) {
                    let prev = signal.swap(Tracked(&mut perm), IDLE);
                    let ready = consumed(prev);
                    assert(ready == token);
                    assert(ready || timeout);
                    if ready {
                        proof { taken = taken + 1; }
                    }
                    pending = false;
                    token = false;
                }
            }
        }
        i += 1;
    }
    assert(published == taken || published == taken + 1);
}
}
fn main() {}
