#![allow(dead_code)]
use vstd::prelude::*;
use std::task::Poll;
#[path = "../../ritsu/src/core/scope/places.rs"]
mod places;
fn main() {}

verus! {
// One arbitrary poll after taking a scope place. A pending poll preserves
// the obligation for another poll or cancellation. Ready consumes precisely
// the seats reported by the two rooms, even when expiry is also ready.
fn reservation(scope: usize, runtime: usize, seat: Poll<Result<(), u8>>, end: Poll<u8>, spawn: bool) {
    let mut held = Some(scope);
    let decision = places::select(seat, move || -> (out: Poll<u8>) ensures out == end { end });
    assert(decision == match seat {
        Poll::Ready(_) => seat,
        Poll::Pending => match end {
            Poll::Pending => Poll::Pending,
            Poll::Ready(e) => Poll::Ready(Err(e)),
        },
    });
    if let Poll::Ready(result) = decision {
        let granted = match result { Ok(()) => Ok(runtime), Err(e) => Err(e) };
        let permit = places::handoff(&mut held, granted, move || -> (out: usize) ensures out == scope { scope });
        assert(permit.is_ok() == result.is_ok());
        match permit {
            Err(e) => {
                assert(seat == Poll::Ready(Err(e)) || (seat is Pending && end == Poll::Ready(e)));
                let rollback = held.take();
                assert(rollback == Some(scope) && held.is_none());
            },
            Ok(mut pair) => {
                assert(held.is_none());
                assert(match seat { Poll::Ready(Ok(_)) => true, _ => false });
                let task = if spawn { places::take(&mut pair) } else { None };
                let returned = places::take(&mut pair);
                assert(task == (if spawn { Some((scope, runtime)) } else { None }));
                assert(returned == (if spawn { None } else { Some((scope, runtime)) }));
                assert(pair.is_none());
            },
        }
    } else {
        assert(seat is Pending && end is Pending && held == Some(scope));
    }
}
}
