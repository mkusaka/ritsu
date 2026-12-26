//! Equal local bytes in adjacent words, with closure during publication.
//! Use the real block and gate code with Loom's Arc and atomics.
#![allow(dead_code)]
use loom::{sync, thread};
use sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};
mod tickets {
    include!("../../../verus-memory/src/tickets.rs");
}
include!("../../src/ticket_words.rs");
include!("../../src/ticket_gate.rs");

#[test]
fn adjacent_words_preserve_two_deliveries_and_independent_closure() {
    loom::model(|| {
        let bank = Words::new(2);
        let (block, a) = bank.route(0);
        let (same, b) = bank.route(1);
        assert!(Arc::ptr_eq(&block, &same));
        let child = thread::spawn(move || {
            let gate = Gate::new();
            assert!(gate.claim());
            let accepted = block[a as usize].try_send(3).is_ok();
            assert!(!gate.claim());
            accepted
        });
        same[b as usize].try_send(3).unwrap();
        bank.close();
        let ok = child.join().unwrap();
        assert_eq!(bank.get(0).try_recv().ok(), ok.then_some(3));
        assert_eq!(bank.get(1).try_recv(), Ok(3));
        assert_eq!(bank.get(0).try_recv(), Err(tickets::RecvError::Closed));
        assert_eq!(
            same[b as usize].try_send(5),
            Err(tickets::SendError::Closed(5))
        );
    });
}

#[test]
fn retained_signal_crossing_block_boundary_cannot_publish_after_close() {
    loom::model(|| {
        let bank = Words::new(9);
        let (first, offset) = bank.route(0);
        let (last, other) = bank.route(8);
        assert_eq!(offset, other);
        assert!(!Arc::ptr_eq(&first, &last));
        first[offset as usize].try_send(1).unwrap();
        assert_eq!(bank.get(8).try_recv(), Err(tickets::RecvError::Empty));
        bank.close();
        drop(bank);
        assert_eq!(
            last[other as usize].try_send(1),
            Err(tickets::SendError::Closed(1))
        );
    });
}

mod receipt {
    include!("../../../verus-async/src/join.rs");
    include!("../../../verus-async/src/remote.rs");
    macro_rules! items { ($($i:item)*) => { $($i)* }; }
    join_transitions!(items);
    remote_steps!(items);
}

#[test]
fn abort_racing_an_existing_wake_either_cancels_or_requeues_cleanup() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let word = Arc::new(tickets::Word::new());
        let worker = Arc::new(sync::Mutex::new(Some(Some(6u8))));
        // The preceding poll returned Pending and the task self-woke.
        assert!(gate.claim());
        word.try_send(6).unwrap();
        let selected = worker.clone();
        let control = gate.clone();
        let target = word.clone();
        let abort = thread::spawn(move || {
            let byte = receipt::disarm(&mut selected.lock().unwrap()).unwrap();
            if control.claim() {
                target.try_send(byte).unwrap();
                true
            } else {
                false
            }
        });
        assert_eq!(word.try_recv(), Ok(6));
        gate.begin();
        let (run, _) = receipt::arm(&mut worker.lock().unwrap(), 6);
        if run {
            // Cancellation arrived after rearming. Simulate another
            // Pending poll. The abort must provide the next ticket.
            assert!(abort.join().unwrap());
            assert_eq!(word.try_recv(), Ok(6));
            gate.begin();
            assert!(!receipt::arm(&mut worker.lock().unwrap(), 6).0);
            assert!(!gate.retire());
        } else {
            // A delayed publication may arrive after retirement.
            let debt = gate.retire();
            assert_eq!(abort.join().unwrap(), debt);
            assert_eq!(word.try_recv().ok(), debt.then_some(6));
        }
        assert_eq!(word.try_recv(), Err(tickets::RecvError::Empty));
        assert!(!gate.claim());
        assert!(receipt::disarm(&mut worker.lock().unwrap()).is_none());
    });
}
