// Real ticket CAS, vacancy scan and payload transitions under Loom locks.
#![allow(dead_code)]
use loom::{
    sync::{self, Arc, Mutex},
    thread,
};
#[path = "../../../verus-memory/src/tickets.rs"]
mod tickets;
include!("../../src/mailbox_steps.rs");
macro_rules! execute {
    ($($item:item)*) => { $($item)* };
}
mailbox_steps!(execute);

struct Pair {
    slots: Mutex<([Option<u8>; 7], bool)>,
    fifo: tickets::Word,
}
impl Pair {
    fn full() -> Self {
        let pair = Self {
            slots: Mutex::new(([None; 7], false)),
            fifo: tickets::Word::new(),
        };
        for i in 0..7 {
            pair.send(i).unwrap();
        }
        pair
    }
    fn send(&self, v: u8) -> Result<(), u8> {
        let mut lock = self.slots.lock().unwrap();
        if lock.1 {
            return Err(v);
        }
        let Some(id) = vacancy(&lock.0) else {
            return Err(v);
        };
        self.fifo.try_send(id).unwrap();
        install(&mut lock.0, id, v);
        Ok(())
    }
    fn recv(&self) -> Result<u8, tickets::RecvError> {
        let mut lock = self.slots.lock().unwrap();
        let id = self.fifo.try_recv()?;
        Ok(reclaim(&mut lock.0, id))
    }
    fn seal(&self) {
        let mut lock = self.slots.lock().unwrap();
        lock.1 = true;
        assert!(self.fifo.close());
    }
}

#[test]
fn recycled_slot_keeps_fifo_order_across_close() {
    loom::model(|| {
        let pair = Arc::new(Pair::full());
        let other = pair.clone();
        let sender = thread::spawn(move || other.send(7));
        assert_eq!(pair.recv(), Ok(0));
        pair.seal();
        let outcome = sender.join().unwrap();
        for i in 1..7 {
            assert_eq!(pair.recv(), Ok(i));
        }
        match outcome {
            Ok(()) => assert_eq!(pair.recv(), Ok(7)),
            Err(value) => assert_eq!(value, 7),
        }
        assert_eq!(pair.recv(), Err(tickets::RecvError::Closed));
        assert!(pair.slots.lock().unwrap().0.iter().all(Option::is_none));
    });
}

#[test]
fn receiver_retirement_cannot_discard_rejected_values() {
    loom::model(|| {
        let pair = Arc::new(Pair::full());
        assert_eq!(pair.recv(), Ok(0));
        let other = pair.clone();
        let sender = thread::spawn(move || other.send(7));
        pair.seal();
        let discarded = retire(&mut pair.slots.lock().unwrap().0);
        assert_eq!(discarded[0].is_some(), sender.join().unwrap().is_ok());
        assert!(discarded[0].is_none_or(|v| v == 7));
        for i in 1..7 {
            assert_eq!(discarded[i as usize], Some(i));
        }
        assert!(pair.slots.lock().unwrap().0.iter().all(Option::is_none));
    });
}
