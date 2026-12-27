//! Equal local bytes in adjacent words, with closure during publication.
//! Use the real block and gate code with Loom's Arc and atomics.
#![allow(dead_code)]
use loom::{
    sync::{self, atomic},
    thread,
};
use sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};
#[allow(dead_code)]
#[path = "../../../verus-async/src/join.rs"]
mod join;
mod tickets {
    include!("../../../verus-memory/src/tickets.rs");
}
#[path = "../../src/marks.rs"]
mod marks;
use marks::Marks;
include!("../../src/ticket_words.rs");
include!("../../src/ticket_gate.rs");

fn bank_of(count: usize) -> Words {
    let mut bank = Words::new(count);
    for _ in 0..count.div_ceil(8) {
        bank.grow();
    }
    bank
}

#[test]
fn adjacent_words_preserve_two_deliveries_and_independent_closure() {
    loom::model(|| {
        let bank = bank_of(2);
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
        let bank = bank_of(9);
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
    pub use super::join::*;
    include!("../../../verus-async/src/remote.rs");
    include!("../../../verus-async/src/receipt.rs");
    macro_rules! items { ($($i:item)*) => { $($i)* }; }
    remote_steps!(items);
    receipt_steps!(items);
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
        let run = {
            let worker = worker.lock().unwrap();
            receipt::worker_plan(&worker, *worker == Some(Some(6))).unwrap()
        };
        if run {
            // Cancellation arrived after rearming. Simulate another
            // Pending poll. The abort must provide the next ticket.
            assert!(abort.join().unwrap());
            assert_eq!(word.try_recv(), Ok(6));
            gate.begin();
            assert_eq!(
                receipt::worker_plan(&worker.lock().unwrap(), false),
                Some(false)
            );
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

#[test]
fn embedded_registration_is_cleared_before_last_escaped_wake() {
    use sync::Mutex;
    struct Storage {
        worker: Mutex<Option<Option<Arc<Self>>>>,
        gate: Gate,
        ready: tickets::Word,
        disposed: Arc<AtomicU8>,
    }
    impl Drop for Storage {
        fn drop(&mut self) {
            assert!(self.worker.lock().unwrap().is_none());
            assert!(!self.gate.claim());
            assert_eq!(self.disposed.fetch_add(1, Ordering::SeqCst), 0);
        }
    }
    loom::model(|| {
        let disposed = Arc::new(AtomicU8::new(0));
        let task = Arc::new(Storage {
            worker: Mutex::new(Some(None)),
            gate: Gate::new(),
            ready: tickets::Word::new(),
            disposed: disposed.clone(),
        });
        let (run, old) = receipt::arm(&mut task.worker.lock().unwrap(), task.clone());
        assert!(run && old.is_none());
        let escaped = task.clone();
        let observer = task.clone();
        let abort = thread::spawn(move || {
            let captured = receipt::disarm(&mut observer.worker.lock().unwrap());
            if let Some(w) = captured {
                assert!(Arc::ptr_eq(&w, &observer));
                if w.gate.claim() {
                    w.ready.try_send(0).unwrap();
                }
            }
        });
        // Terminal cleanup disarms before the executor retires the gate.
        drop(receipt::disarm(&mut task.worker.lock().unwrap()));
        let debt = task.gate.retire();
        drop(task);
        abort.join().unwrap();
        assert_eq!(disposed.load(Ordering::SeqCst), 0);
        assert_eq!(escaped.ready.try_recv().ok(), debt.then_some(0));
        assert!(!escaped.gate.claim());
        drop(escaped);
        assert_eq!(disposed.load(Ordering::SeqCst), 1);
    });
}

#[test]
fn coalesced_wake_releases_writes_even_without_a_second_ticket() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let fifo = Arc::new(tickets::Word::new());
        let marker = Arc::new(AtomicU8::new(0));
        assert!(gate.claim());
        fifo.try_send(5).unwrap();
        let sender = gate.clone();
        let target = fifo.clone();
        let written = marker.clone();
        let peer = thread::spawn(move || {
            written.store(1, Ordering::Relaxed);
            let fresh = sender.claim();
            if fresh {
                target.try_send(5).unwrap();
            }
            fresh
        });
        assert_eq!(fifo.try_recv(), Ok(5));
        gate.begin();
        // Read before join so that only the gate can acquire a merged
        // notification. The first FIFO write preceded the peer store.
        let seen = marker.load(Ordering::Relaxed);
        if peer.join().unwrap() {
            assert_eq!(fifo.try_recv(), Ok(5));
            gate.begin();
        } else {
            assert_eq!(seen, 1);
        }
        assert_eq!(fifo.try_recv(), Err(tickets::RecvError::Empty));
        assert!(!gate.retire());
    });
}

#[test]
fn rearmed_wake_cannot_read_the_full_word_preceding_dequeue() {
    loom::model(|| {
        let fifo = Arc::new(tickets::Word::new());
        let gate = Arc::new(Gate::new());
        assert!(gate.claim());
        for byte in 0..7 {
            fifo.try_send(byte).unwrap();
        }
        let peer = gate.clone();
        let target = fifo.clone();
        // Only a claim after the owner reset can reach this send.
        let wake = thread::spawn(move || peer.claim().then(|| target.try_send(0)));
        assert_eq!(fifo.try_recv(), Ok(0));
        gate.begin();
        let posted = wake.join().unwrap().transpose().unwrap().is_some();
        for byte in 1..7 {
            assert_eq!(fifo.try_recv(), Ok(byte));
        }
        assert_eq!(fifo.try_recv().ok(), posted.then_some(0));
        assert_eq!(gate.retire(), posted);
    });
}

#[test]
fn notified_owner_drains_through_racing_append_and_close() {
    loom::model(|| {
        let word = Arc::new(tickets::Word::new());
        let owner = thread::current();
        let tx = Arc::clone(&word);
        let publisher = thread::spawn(move || {
            tx.try_send(4).unwrap();
            owner.unpark();
            tx.try_send(1).unwrap();
            tx.close();
        });
        // This test has one token source. The real driver repeats on a
        // spurious return and may have to scan multiple words.
        thread::park();
        assert_eq!(word.try_recv(), Ok(4));
        publisher.join().unwrap();
        assert_eq!(word.try_recv(), Ok(1));
        assert_eq!(word.try_recv(), Err(tickets::RecvError::Closed));
    });
}

include!("../../src/region_steps.rs");
include!("../../src/ticket_owned.rs");
region_steps!(word_items);
owner_steps!(word_items);
owned_steps!(word_items);

#[test]
fn delayed_publisher_retains_region_until_stale_pop_then_allows_reuse() {
    loom::model(|| {
        let mut words = bank_of(9);
        let mut free = vec![56];
        let id = admit(&mut free).unwrap();
        let mut live = 1;
        let mut job = Some(id);
        claim_region(words.occupied(id));
        let gate = Arc::new(Gate::new());
        let (block, offset) = words.route(8);
        let sender = gate.clone();
        let (claimed, ready) = sync::mpsc::channel();
        let (resume, retired) = sync::mpsc::channel();
        let publisher = thread::spawn(move || {
            assert!(sender.claim());
            claimed.send(()).unwrap();
            retired.recv().unwrap();
            block[offset as usize].try_send(0).unwrap();
            // This wake may race owner reuse and must stay retired.
            assert!(!sender.claim());
        });
        ready.recv().unwrap();
        assert_eq!(take_job(&mut job, false), Some(id));
        let mut waiting = gate.retire();
        finish_slot(id, waiting, &mut live, &mut free);
        assert!(waiting && live == 0 && admit(&mut free).is_none());
        assert!(!words.empty_region(8));
        assert_eq!(words.get(8).try_recv(), Err(tickets::RecvError::Empty));
        resume.send(()).unwrap();
        // Send completion is acknowledged by the FIFO itself. Bound the
        // probe so a delayed publisher never requires a spin assumption.
        let early = words.get(8).try_recv().ok();
        if early.is_none() {
            publisher.join().unwrap();
            assert_eq!(words.get(8).try_recv(), Ok(0));
        } else {
            assert_eq!(early, Some(0));
        }
        assert!(discard_stale(id, &mut waiting, &mut free));
        release_region(words.occupied(id));
        assert!(words.empty_region(8));
        assert_eq!(admit(&mut free), Some(id));
        let fresh = Gate::new();
        claim_region(words.occupied(id));
        assert!(fresh.claim());
        words.get(8).try_send(0).unwrap();
        assert_eq!(words.get(8).try_recv(), Ok(0));
        fresh.begin();
        assert!(!fresh.retire());
        release_region(words.occupied(id));
        assert!(words.empty_region(8));
    });
}

#[test]
fn withdrawal_races_result_publication_and_gate_retirement() {
    use receipt::{resolve_pair, withdraw_pair, Slot};
    loom::model(|| {
        let pair = Arc::new(sync::Mutex::new((
            Some(Some(5u8)),
            Slot::<usize, u8>::Waiting(Some(2)),
        )));
        let gate = Arc::new(Gate::new());
        let word = Arc::new(tickets::Word::new());
        let join = pair.clone();
        let wake = gate.clone();
        let target = word.clone();
        let observer = thread::spawn(move || {
            let (due, previous) = {
                let (worker, slot) = &mut *join.lock().unwrap();
                withdraw_pair(worker, slot)
            };
            let mut posted = false;
            if let Some(byte) = due {
                if wake.claim() {
                    target.try_send(byte).unwrap();
                    posted = true;
                }
            }
            (previous, due, posted)
        });
        let (retired, result) = {
            let (worker, slot) = &mut *pair.lock().unwrap();
            resolve_pair(worker, slot, 37)
        };
        let debt = gate.retire();
        // Without a debt the slot may be recycled immediately, even
        // before a withdrawing observer uses its captured old signal.
        let next = Gate::new();
        if !debt {
            assert!(next.claim());
            word.try_send(5).unwrap();
        }
        let (previous, due, posted) = observer.join().unwrap();
        match previous {
            Slot::Waiting(Some(2)) => assert_eq!((due, retired, result), (Some(5), None, Err(37))),
            Slot::Finished(37) => assert_eq!(
                (due, retired, result, debt),
                (None, Some(5), Ok(Some(2)), false)
            ),
            _ => panic!("withdrawal lost the result or its observer"),
        }
        assert_eq!(debt, posted);
        assert_eq!(word.try_recv(), Ok(5));
        if !debt {
            next.begin();
            assert!(!next.retire());
        }
        assert_eq!(word.try_recv(), Err(tickets::RecvError::Empty));
        assert!(!gate.claim());
    });
}

mod storage {
    include!("../../src/ticket_storage.rs");
    macro_rules! items { ($($i:item)*)=>{ $($i)* }; }
    route_storage!(items);
    reset_steps!(items);
    use super::*;

    #[test]
    fn last_escaped_wake_races_route_recycling() {
        loom::model(|| {
            let mut signal = Arc::new((Gate::new(), true));
            assert!(!signal.0.retire());
            let old = signal.clone();
            let stale = thread::spawn(move || assert!(!old.0.claim()));
            if let Some(unique) = Arc::get_mut(&mut signal) {
                reset_route(&mut unique.0, &mut unique.1, Gate::new());
            } else {
                signal = Arc::new((Gate::new(), false));
            }
            let mut cache = None;
            let embedded = install_route(&mut cache, Some(signal));
            let active = selected_route(&cache, embedded).unwrap();
            assert!(!active.1);
            assert!(active.0.claim());
            stale.join().unwrap();
            active.0.begin();
            assert!(!active.0.retire());
        });
    }

    #[test]
    fn withdrawn_signal_can_outlive_same_byte_admission_and_route_selection() {
        use super::receipt::{resolve_pair, withdraw_pair, Slot};
        loom::model(|| {
            let word = Arc::new(tickets::Word::new());
            let mut signal = Arc::new((Gate::new(), true));
            let mut worker = Some(Some(signal.clone()));
            let mut slot = Slot::<u8, u8>::Waiting(Some(4));
            let (due, parent) = withdraw_pair(&mut worker, &mut slot);
            assert!(matches!(parent, Slot::Waiting(Some(4))));
            let captured = due.unwrap();
            let target = word.clone();
            let callback = thread::spawn(move || {
                let claimed = captured.0.claim();
                if claimed {
                    target.try_send(5).unwrap();
                }
                claimed
            });

            let (previous, rejected) = resolve_pair(&mut worker, &mut slot, 37);
            assert!(previous.is_none());
            assert_eq!(rejected, Err(37));
            let mut waiting = signal.0.retire();
            let mut free = Vec::new();
            let mut live = 1;
            finish_slot(5, waiting, &mut live, &mut free);
            let pending = if waiting {
                assert!(free.is_empty());
                assert!(callback.join().unwrap());
                assert_eq!(word.try_recv(), Ok(5));
                assert!(discard_stale(5, &mut waiting, &mut free));
                None
            } else {
                Some(callback)
            };
            assert_eq!(live, 0);
            assert_eq!(admit(&mut free), Some(5));
            if let Some(unique) = Arc::get_mut(&mut signal) {
                reset_route(&mut unique.0, &mut unique.1, Gate::new());
            } else {
                signal = Arc::new((Gate::new(), false));
            }
            let mut route = None;
            let embedded = install_route(&mut route, Some(signal));
            let fresh = selected_route(&route, embedded).unwrap();
            assert!(!fresh.1);
            assert!(fresh.0.claim());
            word.try_send(5).unwrap();
            assert_eq!(word.try_recv(), Ok(5));
            fresh.0.begin();
            if let Some(late) = pending {
                assert!(!late.join().unwrap());
            }
            assert!(!fresh.0.retire());
            assert_eq!(word.try_recv(), Err(tickets::RecvError::Empty));
        });
    }
}

#[test]
fn foreign_reuse_in_the_same_word_can_pass_a_delayed_publisher() {
    loom::model(|| {
        let mut bank = bank_of(1);
        let mut free = vec![1, 0];
        let target = admit(&mut free).unwrap();
        let mut live = 1;
        claim_region(bank.occupied(target));
        let gate = Arc::new(Gate::new());
        let remote = gate.clone();
        let (block, word) = bank.route(0);
        let (claimed, held) = sync::mpsc::channel();
        let (resume, retired) = sync::mpsc::channel();
        let publisher = thread::spawn(move || {
            assert!(remote.claim());
            claimed.send(()).unwrap();
            retired.recv().unwrap();
            block[word as usize].try_send(0).unwrap();
        });
        held.recv().unwrap();
        let mut waiting = gate.retire();
        finish_slot(target, waiting, &mut live, &mut free);
        assert!(waiting);
        let first = admit(&mut free).unwrap();
        assert_eq!(first, 1);
        live += 1;
        claim_region(bank.occupied(first));
        bank.get(0).try_send(1).unwrap();
        resume.send(()).unwrap();
        assert_eq!(bank.get(0).try_recv(), Ok(1));
        finish_slot(first, false, &mut live, &mut free);
        release_region(bank.occupied(first));
        assert_eq!(*bank.occupied(target), 1);

        let other = admit(&mut free).unwrap();
        assert_eq!(other, first);
        live += 1;
        claim_region(bank.occupied(other));
        bank.get(0).try_send(1).unwrap();
        publisher.join().unwrap();
        for _ in 0..2 {
            match bank.get(0).try_recv().unwrap() {
                0 => {
                    assert!(discard_stale(target, &mut waiting, &mut free));
                    release_region(bank.occupied(target));
                }
                1 => {
                    assert_eq!(live, 1);
                    finish_slot(other, false, &mut live, &mut free);
                    release_region(bank.occupied(other));
                }
                _ => unreachable!(),
            }
        }
        assert!(bank.empty_region(0) && live == 0 && !waiting);
        free.sort_unstable();
        assert_eq!(free, [0, 1]);
    });
}

include!("../../src/ticket_abort.rs");
use sync::atomic::AtomicBool;
abort_steps!(gate_items);

#[test]
fn sticky_abort_races_the_last_self_wake_and_drains_one_byte() {
    loom::model(|| {
        let gate = Arc::new(Gate::new());
        let flag = Arc::new(AtomicBool::new(false));
        let word = Arc::new(tickets::Word::new());
        assert!(gate.claim());
        word.try_send(6).unwrap();
        let remote = gate.clone();
        let target = word.clone();
        let requested = flag.clone();
        let abort = thread::spawn(move || {
            request_abort(&requested);
            if remote.claim() {
                target.try_send(6).unwrap();
            }
        });
        assert_eq!(word.try_recv(), Ok(6));
        gate.begin();
        let mut live = 1;
        let mut free = Vec::new();
        if can_poll(&flag) {
            // One already-admitted poll returns Pending and self-wakes.
            if gate.claim() {
                word.try_send(6).unwrap();
            }
            abort.join().unwrap();
            assert_eq!(word.try_recv(), Ok(6));
            gate.begin();
            assert!(!can_poll(&flag));
            let debt = gate.retire();
            assert!(!debt);
            finish_slot(6, debt, &mut live, &mut free);
        } else {
            // The store can arrive before the aborting gate claim.
            let mut debt = gate.retire();
            finish_slot(6, debt, &mut live, &mut free);
            abort.join().unwrap();
            if debt {
                assert!(free.is_empty());
                assert_eq!(word.try_recv(), Ok(6));
                assert!(discard_stale(6, &mut debt, &mut free));
            }
        }
        assert_eq!(live, 0);
        assert_eq!(free, [6]);
        assert_eq!(word.try_recv(), Err(tickets::RecvError::Empty));
        assert!(!gate.claim());
    });
}

// The owner sleeps when no word is marked. It may only do so if every ticket
// it did not see leaves a token.
#[test]
fn unmarked_words_are_empty_or_leave_a_token() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(3);
    model.check(|| {
        let bank = bank_of(2);
        let blocks = [bank.route(0), bank.route(1)];
        let owner = thread::spawn(move || {
            let (mut seen, mut from) = (0, 0);
            while seen < 3 {
                if let Some(shard) = bank.posted(from) {
                    bank.get(shard).try_recv().unwrap();
                    from = (shard + 1) % 2;
                    seen += 1;
                } else {
                    thread::park();
                }
            }
            assert_eq!(bank.posted(0), None);
        });
        let wake = owner.thread().clone();
        let peer = wake.clone();
        let post = |(block, offset): (Arc<Block>, u8), ticket| {
            block[offset as usize].try_send(ticket).unwrap();
            block.mark(offset);
        };
        let [first, second] = blocks;
        let same = first.clone();
        let other = thread::spawn(move || {
            post(first, 1);
            peer.unpark();
        });
        post(same, 2);
        wake.unpark();
        post(second, 1);
        wake.unpark();
        // Only the owner receives tokens, and it is joined here.
        other.join().unwrap();
        owner.join().unwrap();
    });
}

// A stale bit can force a clear while a producer sets a neighboring
// lane in the same word. A second, stable lane is across the boundary.
#[test]
fn retire_preserves_adjacent_publish_and_wrapping_scan() {
    loom::model(|| {
        let map = Arc::new(Marks::new(65));
        map.set(63);
        map.set(64);
        let peer = map.clone();
        let writer = thread::spawn(move || peer.set(62));
        assert!(!map.retire(63, || true));
        assert_eq!(map.next(63), Some(64));
        writer.join().unwrap();
        assert!(!map.retire(64, || true));
        assert_eq!(map.next(63), Some(62));
        assert_eq!(map.next(64), Some(62));
        assert_eq!(map.next(62), Some(62));
        assert!(!map.retire(62, || true));
        assert!(!map.any());
    });
}

// The owner is entitled to clear only after an empty observation. The
// writer may publish before that clear, during recheck or after return.
#[test]
fn marked_lane_rechecks_the_same_queue_before_sleep() {
    loom::model(|| {
        let lane = Arc::new(tickets::Word::new());
        let marks = Arc::new(Marks::new(65));
        marks.set(64);
        assert!(lane.is_empty());
        let peer = lane.clone();
        let pending = marks.clone();
        let writer = thread::spawn(move || {
            peer.try_send(42).unwrap();
            pending.set(64);
        });
        let repaired = marks.retire(64, || lane.is_empty());
        if repaired {
            assert_eq!(marks.next(0), Some(64));
        }
        writer.join().unwrap();
        assert_eq!(marks.next(0), Some(64));
        assert_eq!(lane.try_recv(), Ok(42));
        assert!(!marks.retire(64, || lane.is_empty()));
        assert!(!marks.any());
    });
}
