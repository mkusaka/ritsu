//! Production locked steps; model guards, destructor scheduling and containment.
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::{
    collections::{BTreeMap, VecDeque},
    panic::catch_unwind,
    sync::Arc as Target,
    task::{Wake, Waker},
};

#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::{extract, forward, refresh};
#[allow(dead_code)]
#[path = "../../src/primitives/grant_steps.rs"]
mod grant_steps;
use grant_steps::{abandon, subscribe};
#[allow(dead_code)]
#[path = "../../src/channel_steps.rs"]
mod channel_steps;
#[allow(dead_code)]
#[path = "../../src/primitives/mutex_steps.rs"]
mod mutex_steps;
#[allow(dead_code)]
#[path = "../../src/sync/share_steps.rs"]
mod share_steps;
#[path = "../../../verus-async/src/waiter.rs"]
mod waiter;
use waiter::{claim, register};
#[path = "../../../verus-memory/src/transitions.rs"]
mod transitions;
use transitions::*;
#[path = "../../src/channel/oneshot_steps.rs"]
mod steps;

struct Bomb;
impl Wake for Bomb {
    fn wake(self: Target<Self>) {
        panic!("observer");
    }
}
fn request(id: u8) -> u8 {
    if id == 0 {
        let w = Waker::from(Target::new(Bomb));
        assert!(catch_unwind(move || w.wake()).is_err());
    }
    id
}

#[test]
fn receiver_drop_races_detached_reply() {
    struct Receiver(Arc<Mutex<(Slot<u8>, Option<u8>)>>);
    impl Drop for Receiver {
        fn drop(&mut self) {
            let (slot, w) = {
                let mut s = self.0.lock().unwrap();
                let (slot, w) = &mut *s;
                steps::retire(slot, w)
            };
            match (slot, w) {
                (Slot::Empty, Some(0)) | (Slot::Full(7), None) => (),
                _ => panic!("reply or observer lost"),
            }
        }
    }
    loom::model(|| {
        let (mut slot, mut waiting) = (Slot::Empty, Some(9));
        assert_eq!(
            steps::poll_once(&mut slot, &mut waiting, 0),
            (Err(TryTakeError::Empty), Some(9), None)
        );
        let state = Arc::new(Mutex::new((slot, waiting)));
        let rx = Receiver(state.clone());
        let worker = thread::spawn(move || drop(rx));
        let (result, w) = {
            let mut s = state.lock().unwrap();
            let (slot, w) = &mut *s;
            steps::complete(slot, w, 7)
        };
        assert_eq!(w.map(request), result.is_ok().then_some(0));
        if let Err(v) = result {
            assert_eq!(v, 7);
        }
        worker.join().unwrap();
        assert!(matches!(*state.lock().unwrap(), (Slot::Closed, None)));
    });
}

#[test]
fn close_or_cancel_owns_the_second_writer() {
    loom::model(|| {
        let mut fifo = VecDeque::new();
        assert!(channel_steps::commit(&mut fifo, false, 1, 7).is_ok());
        let state = Arc::new(Mutex::new((fifo, false, BTreeMap::from([(0, 0), (1, 1)]))));
        let peer = state.clone();
        let cancel = thread::spawn(move || wait_steps::withdraw(&mut peer.lock().unwrap().2, 1));
        let batch = {
            let mut s = state.lock().unwrap();
            assert!(channel_steps::seal(&mut s.1));
            wait_steps::detach(&mut s.2)
        };
        let calls: Vec<_> = batch.into_values().map(request).collect();
        assert_eq!(
            calls,
            if cancel.join().unwrap() == Some(1) {
                vec![0]
            } else {
                vec![0, 1]
            }
        );
        let mut s = state.lock().unwrap();
        let (fifo, closed, q) = &mut *s;
        assert!(q.is_empty() && *closed);
        assert_eq!(channel_steps::consume(fifo, *closed), Ok(7));
        assert_eq!(
            channel_steps::consume(fifo, *closed),
            Err(channel_steps::TryRecvError::Closed)
        );
    });
}

#[test]
fn cancelled_head_or_unlock_selects_one_successor() {
    loom::model(|| {
        let state = Arc::new(Mutex::new((BTreeMap::from([(0, 0), (1, 1)]), false)));
        let peer = state.clone();
        let cancel = thread::spawn(move || {
            let (old, next) = {
                let mut s = peer.lock().unwrap();
                let (q, r) = &mut *s;
                mutex_steps::cancel_lock(q, r, &mut Some(0))
            };
            (old, next.map(|(_, w)| request(w)))
        });
        let chosen = {
            let mut s = state.lock().unwrap();
            let (q, r) = &mut *s;
            mutex_steps::select_lock(q, r)
        };
        let first = chosen.map(|(_, w)| request(w));
        assert!(matches!(
            (first, cancel.join().unwrap()),
            (Some(0), (None, Some(1))) | (Some(1), (Some(0), None))
        ));
        let s = state.lock().unwrap();
        assert!(s.0.is_empty() && s.1);
    });
}

#[test]
fn writer_release_and_reader_arrival_detach_the_whole_prefix() {
    use share_steps::*;
    loom::model(|| {
        let state = Arc::new(Mutex::new((
            BTreeMap::from([(0, (false, 0)), (1, (false, 1))]),
            0,
            true,
        )));
        let peer = state.clone();
        let reader = thread::spawn(move || {
            let mut s = peer.lock().unwrap();
            let (q, r, w) = &mut *s;
            poll_share(q, &mut 2, &mut None, r, w, false, 2).0
        });
        let calls = {
            let mut s = state.lock().unwrap();
            let (q, r, w) = &mut *s;
            return_share(true, r, w);
            std::iter::from_fn(|| admit(q, r, w)).collect::<Vec<_>>()
        };
        let mut calls = calls.into_iter().map(request);
        assert_eq!(calls.next(), Some(0));
        {
            let mut s = state.lock().unwrap();
            let (q, r, w) = &mut *s;
            assert_eq!(cancel_share(q, &mut Some(1), r, w, false), None);
            assert_eq!(admit(q, r, w), None);
        }
        assert_eq!(calls.next(), Some(1));
        assert_eq!(calls.next(), (!reader.join().unwrap()).then_some(2));
        let s = state.lock().unwrap();
        assert!(s.0.is_empty() && s.1 == 2 && !s.2);
    });
}
