//! A request has one start/cancel decision and one terminal release. Check
//! the driver's real dispatch function against the same state transitions as
//! the shared atomic gate, assuming a single consumer per accepted request.
use vstd::prelude::*;
include!("../src/files_policy.rs");
include!("../src/uring_transition.rs");

verus! {
pub(crate) closed spec fn action(started: bool, length: usize, write: bool) -> Dispatch {
    if !started {Dispatch::Cancelled} else if length == 0 {Dispatch::Empty}
    else if write {Dispatch::Write} else {Dispatch::Read}
}
}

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

include!("../src/buffer_steps.rs");
macro_rules! owned {
    (pub(crate) enum Transfer<T> $variants:tt
     pub(crate) fn route_buffer<T: AsRef<[u8]>>($s:ident: bool, $w:ident: bool, $b:ident: T) -> Transfer<T> $route:block
     pub(crate) fn checked_buffer<T: AsRef<[u8]>, E>($v:ident: T, $r:ident: Result<usize, E>, $e:ident: E)
         -> (T, Result<usize, E>) $check:block
    ) => {
        verus! {
            pub enum Transfer<T> $variants
            // The pair models initialized bytes and an opaque owner identity.
            // AsRef and the kernel keeping the same owner are trust boundaries.
            fn initialized<T>(buffer:&(Vec<u8>,T))->(n:usize)
                ensures n == buffer.0@.len(),
            { buffer.0.len() }
            pub fn route_buffer<T>($s: bool, $w: bool, $b: (Vec<u8>,T)) -> (out: Transfer<(Vec<u8>,T)>)
                ensures match out {
                    Transfer::Cancelled(b) => !$s && b == $b,
                    Transfer::Empty(b) => $s && b == $b && b.0@.len() == 0,
                    Transfer::Read(b, n) => $s && !$w && b == $b && n == b.0@.len() && n > 0,
                    Transfer::Write(b) => $s && $w && b == $b && b.0@.len() > 0,
                },
            $route
            pub fn checked_buffer<T, E>($v: (Vec<u8>,T), $r: Result<usize,E>, $e: E)
                -> (out: ((Vec<u8>,T),Result<usize,E>))
                ensures
                    out.0 == $v,
                    match out.1 { Ok(count) => count <= out.0.0@.len(), Err(_) => true },
                    out.1 == match $r {
                        Ok(n) => if n <= $v.0@.len() { Ok(n) } else { Err($e) },
                        Err(e) => Err(e),
                    },
            $check
        }
    }
}
buffer_steps!(owned);
#[path = "../src/file_access.rs"]
mod file_access;

pub mod channel {
    include!("../../verus-memory/proofs/publication.rs");
    verus! {
        // A live receiver or the disposer acquires exactly one value.
        pub fn assign<T>(value:T,before:bool,after:bool)->(out:Result<T,T>)
            ensures out==if before || after {Err(value)} else {Ok(value)},
        {
            let mut slot=Slot::Empty;
            if before {let _=close(&mut slot);}
            if let Err(rejected)=publish(&mut slot,value) {
                let duplicate=take(&mut slot); assert(duplicate.is_err());
                return Err(rejected);
            }
            if after {
                let Slot::Full(abandoned)=close(&mut slot) else {return unreached();};
                let duplicate=take(&mut slot); assert(duplicate.is_err());
                return Err(abandoned);
            }
            let delivered=take(&mut slot).unwrap();
            let duplicate=take(&mut slot); assert(duplicate.is_err());
            Ok(delivered)
        }

        // Closing before send rejects publication. Closing after send
        // discards the payload. A live receiver can take exactly once.
        pub fn deliver<T>(value: T, before: bool, after: bool) -> (out: Option<T>)
            ensures out == if before || after { None } else { Some(value) },
        {
            let mut slot = Slot::Empty;
            if before { let _ = close(&mut slot); }
            let sent = publish(&mut slot, value);
            assert(sent.is_err() == before);
            if after { let _ = close(&mut slot); }
            let result = match take(&mut slot) {
                Ok(v) => Some(v),
                Err(_) => None,
            };
            let duplicate = take(&mut slot);
            assert(duplicate.is_err());
            result
        }
    }
}

verus! {
// A shutdown drain can process a cancelled request or finish an actual
// operation. For real I/O the caller supplies the backend's returned vector
// separately. No claim about kernel identity or read contents is assumed.
fn drain<T>(state: u8, write: bool, input: (Vec<u8>,T), returned: Vec<u8>,
            syscall: Result<usize,u8>, early: bool, late: bool)
    -> (out: Result<((Vec<u8>,T), Result<usize,u8>),((Vec<u8>,T), Result<usize,u8>)>)
    requires state == 0 || state == 2,
    ensures
        out.is_err() <==> early || late,
        {
            let (v, r) = match out {Ok(pair) => pair, Err(pair) => pair};
            &&& match r { Ok(count) => count <= v.0@.len(), Err(_) => true }
            &&& state == 2 ==> v == input && r == Err(1u8)
            &&& state == 0 && input.0@.len() == 0 ==> v == input && r == Ok(0usize)
            &&& state == 0 && input.0@.len() > 0 ==> v.0 == returned
            &&& v.1 == input.1
        },
{
    let pair=access_result(state,write,input,returned,syscall);
    channel::assign(pair, early, late)
}

// The permit is released between access and publication.
pub(crate) fn access_result<T>(state:u8,write:bool,input:(Vec<u8>,T),returned:Vec<u8>,syscall:Result<usize,u8>)
    ->(out:((Vec<u8>,T),Result<usize,u8>))
    requires state==0 || state==2,
    ensures match out.1 { Ok(count) => count <= out.0.0@.len(), Err(_) => true },
        state==2 ==> out==(input,Err(1u8)),
        state==0 && input.0@.len()==0 ==> out==(input,Ok(0usize)),
        state==0 && input.0@.len()>0 ==> out.0.0==returned,
        out.0.1==input.1,
{
    let started = state == 0;
    assert(started == decide(state, Action::Start).is_some());
    let (buffer,result) = file_access::access(route_buffer(started,write,input), returned,
        || -> (e:u8) ensures e == 1, { 1u8 },
        |bytes:Vec<u8>, b:(Vec<u8>,T), len:usize| -> (out:((Vec<u8>,T),Result<usize,u8>))
            requires started, !write, len > 0, len == b.0@.len(),
            ensures out == ((bytes,b.1),syscall),
        { ((bytes,b.1),syscall) },
        |bytes:Vec<u8>, b:(Vec<u8>,T)| -> (out:((Vec<u8>,T),Result<usize,u8>))
            requires started, write, b.0@.len() > 0,
            ensures out == ((bytes,b.1),syscall),
        { ((bytes,b.1),syscall) });
    let pair = checked_buffer(buffer, result, 2u8);
    assert(decide(try_start(state), Action::Finish) == Some(3u8));
    assert(decide(3u8, Action::Lose).is_none());
    pair
}

fn cancel_reuse<T>(input: (Vec<u8>,T), write: bool) -> (out: Transfer<(Vec<u8>,T)>)
    ensures match out {
        Transfer::Cancelled(_) => false,
        Transfer::Empty(b) => b == input && b.0@.len() == 0,
        Transfer::Read(b, n) => b == input && n == input.0@.len() && !write,
        Transfer::Write(b) => b == input && write,
    },
{
    let Ok((returned, status)) = drain(2, write, input, Vec::new(), Ok(0), false, false)
        else { return unreached(); };
    assert(status == Err(1u8));
    route_buffer(true, write, returned)
}
}
fn main() {}
