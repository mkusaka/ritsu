//! Bounded model of the two-inbox transaction in runtime.rs.
#![forbid(unsafe_code)]

use loom::sync::{Arc, Mutex};
use loom::thread;

#[allow(dead_code)]
#[path = "../../../verus-async/src/join.rs"]
mod join;
use join::*;
include!("../../../verus-async/src/remote.rs");
macro_rules! items { ($($i:item)*)=>{ $($i)* }; }
remote_steps!(items);

struct Reservation {
    owner: usize,
}

#[derive(Default)]
struct Inbox {
    queued: Option<Reservation>,
    live: usize,
    closed: bool,
}

type Pool = [Mutex<Inbox>; 2];

fn release(pool: &Pool, worker: usize, ticket: Reservation) {
    assert_eq!(worker, ticket.owner);
    let mut shard = pool[ticket.owner].lock().unwrap();
    assert_eq!(shard.live, 1);
    assert!(release_live(&mut shard.live, Some(1)));
}

fn steal(pool: &Pool, source: usize) -> Option<Reservation> {
    let mut first = pool[0].lock().unwrap();
    let mut second = pool[1].lock().unwrap();
    let (src, dst) = if source == 0 {
        (&mut first, &mut second)
    } else {
        (&mut second, &mut first)
    };
    if src.closed || dst.closed || dst.live == 1 || dst.queued.is_some() {
        return None;
    }
    let mut ticket = src.queued.take()?;
    assert_eq!(ticket.owner, source);
    assert_eq!((src.live, dst.live), (1, 0));
    ticket.owner = 1 - source;
    transfer_live(&mut src.live, &mut dst.live);
    Some(ticket)
}

fn check(source: usize, saturated: bool) {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(2);
    model.check(move || {
        let dest = 1 - source;
        let mut shards = [Inbox::default(), Inbox::default()];
        shards[source].queued = Some(Reservation { owner: source });
        shards[source].live = 1;
        // An unrelated running task occupies the destination until the end.
        shards[dest].live = usize::from(saturated);
        let pool = Arc::new(shards.map(Mutex::new));

        let thief = {
            let pool = pool.clone();
            thread::spawn(move || {
                if let Some(ticket) = steal(&pool, source) {
                    assert!(!saturated);
                    release(&pool, dest, ticket);
                    return 1;
                }
                0
            })
        };
        let owner = {
            let pool = pool.clone();
            thread::spawn(move || {
                let ticket = {
                    let mut src = pool[source].lock().unwrap();
                    if src.closed {
                        return 0;
                    }
                    src.queued.take()
                };
                if let Some(ticket) = ticket {
                    release(&pool, source, ticket);
                    return 1;
                }
                0
            })
        };

        // Close one shard at a time in runtime shutdown order. The owner
        // guard may discard queued work after closure, outside both locks.
        for shard in pool.iter() {
            shard.lock().unwrap().closed = true;
        }
        let discarded = pool[source].lock().unwrap().queued.take();
        let drops = usize::from(discarded.is_some());
        if let Some(ticket) = discarded {
            release(&pool, source, ticket);
        }
        assert_eq!(owner.join().unwrap() + thief.join().unwrap() + drops, 1);
        for (id, shard) in pool.iter().enumerate() {
            let inbox = shard.lock().unwrap();
            assert!(inbox.closed && inbox.queued.is_none());
            assert_eq!(inbox.live, usize::from(id == dest && saturated));
        }
    });
}

#[test]
fn claim_or_shutdown_races_steal_from_lower_index() {
    check(0, false);
}

#[test]
fn claim_or_shutdown_races_steal_from_higher_index() {
    check(1, false);
}

#[test]
fn saturated_destination_keeps_its_own_reservation() {
    check(0, true);
}

fn vacated(pool: &Pool) -> bool {
    let mut held = Vec::with_capacity(pool.len());
    for shard in pool {
        let inbox = shard.lock().unwrap();
        if inbox.live != 0 {
            return false;
        }
        held.push(inbox);
    }
    true
}

#[test]
fn graceful_scan_never_loses_a_reservation_moving_to_an_earlier_inbox() {
    loom::model(|| {
        let mut shards = [Inbox::default(), Inbox::default()];
        shards[1].queued = Some(Reservation { owner: 1 });
        shards[1].live = 1;
        let pool = Arc::new(shards.map(Mutex::new));
        let other = pool.clone();
        let thief = thread::spawn(move || steal(&other, 1).unwrap());

        // The task remains live for the entire scan, including after
        // the transfer and before the ticket is returned from join.
        assert!(!vacated(&pool));
        let ticket = thief.join().unwrap();
        release(&pool, 0, ticket);
        assert!(vacated(&pool));
    });
}

#[test]
fn separately_unlocked_observations_can_both_read_empty() {
    loom::model(|| {
        let pool = [
            Mutex::new(Inbox::default()),
            Mutex::new(Inbox {
                queued: Some(Reservation { owner: 1 }),
                live: 1,
                closed: false,
            }),
        ];
        let earlier = pool[0].lock().unwrap().live;
        let ticket = steal(&pool, 1).unwrap();
        let later = pool[1].lock().unwrap().live;
        assert_eq!((earlier, later), (0, 0));
        assert!(!vacated(&pool));
        release(&pool, 0, ticket);
    });
}
