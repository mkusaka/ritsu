//! The order of several waiters on one source, and what one of them costs.
use ritsu_core_proto::readiness::{Readiness, Side, Signs, Ticket};
use std::task::Waker;

use scopebudget::{assert_heap, heap, Level, Scope};
#[global_allocator]
static ALLOCATOR: heap::Allocator = heap::Allocator;

fn wait(readiness: &Readiness<&'static str>, name: &'static str) -> Option<Ticket> {
    let mut ticket = None;
    assert!(readiness.wait(Side::Read, &mut ticket, name));
    ticket
}

fn edge(readiness: &Readiness<&'static str>, signs: Signs) -> Vec<&'static str> {
    let mut woken = Vec::new();
    readiness
        .edge(Side::Read, signs)
        .wake(|name| woken.push(name));
    woken
}

fn nothing_left(readiness: &Readiness<&'static str>) {
    let seen = readiness.may_try(Side::Read).expect("ready");
    readiness.nothing_left(Side::Read, seen);
}

/// Futures that were forgotten leave their wakers behind, and dropping one is code of a user.
#[test]
fn a_forgotten_waiter_that_fails_does_not_poison_the_lock() {
    struct Fails;
    impl Drop for Fails {
        fn drop(&mut self) {
            panic!("dropped");
        }
    }
    let readiness = Readiness::default();
    for waiter in [None, Some(Fails)] {
        assert!(readiness.wait(Side::Read, &mut None, waiter));
    }
    let alone = || readiness.wait_alone(Side::Read, None);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(alone));
    let woken = readiness.edge(Side::Read, Signs::default());
    woken.wake(std::mem::forget);
}

#[test]
fn an_edge_wakes_all_in_the_order_in_which_they_began() {
    let readiness = Readiness::default();
    let mut first = wait(&readiness, "first");
    let second = wait(&readiness, "second");
    let third = wait(&readiness, "third");
    // Polled again before anything came.
    assert!(readiness.wait(Side::Read, &mut first, "first again"));
    readiness.leave(second.unwrap());
    assert_eq!(edge(&readiness, Signs::default()), ["first again", "third"]);
    // It found nothing and waits again.
    nothing_left(&readiness);
    assert!(readiness.wait(Side::Read, &mut first, "once more"));
    readiness.leave(third.unwrap());
    assert_eq!(edge(&readiness, Signs::default()), ["once more"]);
    readiness.leave(first.unwrap());
    assert!(edge(&readiness, Signs::default()).is_empty());
}

#[test]
fn nobody_waits_while_the_side_is_ready() {
    let readiness = Readiness::default();
    let first = wait(&readiness, "first");
    assert_eq!(edge(&readiness, Signs::default()), ["first"]);
    let mut late = None;
    assert!(!readiness.wait(Side::Read, &mut late, "late"));
    assert!(late.is_none());
    readiness.leave(first.unwrap());
}

/// A poll state can keep its ticket while the stream goes on with operations that wait alone.
#[test]
fn an_old_ticket_does_not_take_out_one_that_waits_alone() {
    let readiness = Readiness::default();
    let old = wait(&readiness, "old");
    assert_eq!(edge(&readiness, Signs::default()), ["old"]);
    nothing_left(&readiness);
    assert!(readiness.wait_alone(Side::Read, "alone"));
    readiness.leave(old.unwrap());
    assert_eq!(edge(&readiness, Signs::default()), ["alone"]);
}

#[test]
fn a_single_waiter_of_each_side_allocates_nothing() {
    let readiness = Readiness::default();
    let waker = Waker::noop();
    let round = || {
        for side in [Side::Read, Side::Write] {
            let mut ticket = None;
            assert!(readiness.wait(side, &mut ticket, waker.clone()));
            readiness.edge(side, Signs::default()).wake(drop);
            let seen = readiness.may_try(side).unwrap();
            readiness.nothing_left(side, seen);
            readiness.leave(ticket.unwrap());
        }
    };
    // Some systems allocate a mutex at its first use.
    round();
    assert_heap!(
        Scope::new("100 warmed readiness rounds", Level::Deny),
        heap::Limits::NO_ALLOC,
        { (0..100).for_each(|_| round()) }
    );
}

/// Keep the original Linux budget (32 + 64). The macOS standard mutex costs 8 more.
#[test]
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn a_source_takes_no_more_bytes_than_with_one_waiter() {
    const IO: usize = size_of::<ritsu_core_proto::source::Io<std::net::TcpStream>>();
    const READINESS: usize = size_of::<Readiness<Waker>>();
    const SLEEP: usize = size_of::<ritsu_core_proto::source::Sleep>();
    println!("Io {IO}, readiness {READINESS}, Sleep {SLEEP}");
    // Evaluate the limits even when cross-checking without a target linker.
    #[cfg(target_os = "linux")]
    const _: () = assert!(IO + READINESS <= 96);
    #[cfg(target_os = "macos")]
    const _: () = assert!(IO + READINESS <= 104);
    #[cfg(all(target_pointer_width = "64", not(feature = "test-clock")))]
    const _: () = {
        // The opt-in recorder adds just its caller-location pointer.
        let diagnostic_bytes = if cfg!(feature = "runtime-debug") {
            8
        } else {
            0
        };
        assert!(SLEEP <= 56 + diagnostic_bytes);
    };
}
