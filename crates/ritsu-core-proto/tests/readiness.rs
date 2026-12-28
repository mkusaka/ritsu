//! The order of several waiters on one source, and what one of them costs.
use ritsu_core_proto::readiness::{Readiness, Side, Signs, Ticket};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    task::Waker,
};

struct Counting;
thread_local! {
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}
// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|count| count.set(count.get() + 1));
        // SAFETY: promised by the caller.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        // SAFETY: promised by the caller.
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn wait(readiness: &Readiness<&'static str>, name: &'static str) -> Option<Ticket> {
    let mut ticket = None;
    assert!(readiness.wait(Side::Read, &mut ticket, || name));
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

#[test]
fn waiters_are_woken_in_order_and_keep_their_place() {
    let readiness = Readiness::default();
    let mut first = wait(&readiness, "first");
    let second = wait(&readiness, "second");
    let third = wait(&readiness, "third");
    assert_eq!(edge(&readiness, Signs::default()), ["first"]);
    // Somebody else took it all.
    nothing_left(&readiness);
    assert!(readiness.wait(Side::Read, &mut first, || "first again"));
    assert_eq!(edge(&readiness, Signs::default()), ["first again"]);
    // One edge can bring something for several. Each passes the turn on, also one that is dropped.
    assert_eq!(readiness.leave(first.unwrap()), Some("second"));
    assert_eq!(readiness.leave(second.unwrap()), Some("third"));
    assert_eq!(readiness.leave(third.unwrap()), None);
}

#[test]
fn one_that_was_not_woken_leaves_without_waking_anybody() {
    let readiness = Readiness::default();
    let first = wait(&readiness, "first");
    let second = wait(&readiness, "second");
    assert_eq!(readiness.leave(first.unwrap()), None);
    assert_eq!(edge(&readiness, Signs::default()), ["second"]);
    nothing_left(&readiness);
    assert_eq!(readiness.leave(second.unwrap()), None);
}

/// Not only the first one: at the end of a runtime nobody may poll it any more.
#[test]
fn the_end_wakes_all_at_once() {
    for signs in [
        Signs {
            closed: true,
            ..Signs::default()
        },
        Signs {
            broken: true,
            ..Signs::default()
        },
    ] {
        let readiness = Readiness::default();
        let tickets = ["one", "two", "three"].map(|name| wait(&readiness, name));
        assert_eq!(edge(&readiness, signs), ["one", "two", "three"]);
        for ticket in tickets {
            assert_eq!(readiness.leave(ticket.unwrap()), None);
        }
    }
}

#[test]
fn a_single_waiter_of_each_side_allocates_nothing() {
    let readiness = Readiness::default();
    let waker = Waker::noop();
    let round = || {
        for side in [Side::Read, Side::Write] {
            let mut ticket = None;
            assert!(readiness.wait(side, &mut ticket, || waker.clone()));
            readiness.edge(side, Signs::default()).wake(drop);
            let seen = readiness.may_try(side).unwrap();
            readiness.nothing_left(side, seen);
            assert!(readiness.leave(ticket.unwrap()).is_none());
        }
    };
    // Some systems allocate a mutex at its first use.
    round();
    let before = ALLOCATIONS.get();
    (0..100).for_each(|_| round());
    assert_eq!(ALLOCATIONS.get(), before);
}

/// The sizes before a source could have several waiters: 32 bytes for `Io` and 64 for the
/// readiness on Linux.
#[test]
#[cfg(target_os = "linux")]
fn a_source_takes_no_more_bytes_than_with_one_waiter() {
    let (io, readiness) = (
        size_of::<ritsu_core_proto::source::Io<std::net::TcpStream>>(),
        size_of::<Readiness<Waker>>(),
    );
    println!("Io {io}, readiness {readiness}");
    assert!(io + readiness <= 96);
}
