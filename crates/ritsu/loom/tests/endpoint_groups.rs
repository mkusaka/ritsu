// Last Arc release invokes the same role-specific close as a direct endpoint.
#![allow(dead_code)]
use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::VecDeque;
#[allow(dead_code)]
#[path = "../../src/channel_steps.rs"]
mod channel_steps;
use channel_steps::{commit, consume, seal, TrySendError};
#[path = "../../src/channel/group_drop.rs"]
mod group_drop;
use group_drop::{final_endpoint, policy, CloseKind};
#[path = "../../src/retire_fifo.rs"]
mod retire_fifo;
use retire_fifo::close_fifo;

#[derive(Default)]
struct State {
    fifo: VecDeque<u8>,
    sealed: bool,
    retired: Option<VecDeque<u8>>,
    seals: usize,
    drops: usize,
}
struct Shared(Mutex<State>);
impl Shared {
    fn close(&self, kind: CloseKind) {
        let (discard, guarded) = policy(kind);
        assert!(guarded);
        let mut lock = self.0.lock().unwrap();
        let State {
            fifo,
            sealed,
            retired,
            seals,
            drops,
        } = &mut *lock;
        let (first, batch) = close_fifo(fifo, sealed, discard);
        *seals += usize::from(first);
        *drops += 1;
        if batch.is_some() {
            assert!(retired.is_none());
            *retired = batch;
        }
    }
    fn send(&self, value: u8) -> Result<(), TrySendError<u8>> {
        let mut lock = self.0.lock().unwrap();
        let State { fifo, sealed, .. } = &mut *lock;
        commit(fifo, *sealed, 2, value)
    }
}
struct Group<const SEND: bool>(Arc<Shared>);
impl<const SEND: bool> Drop for Group<SEND> {
    fn drop(&mut self) {
        self.0.close(final_endpoint(SEND));
    }
}

#[test]
fn final_read_drop_races_last_send_and_seal() {
    loom::model(|| {
        let shared = Arc::new(Shared(Mutex::new(State::default())));
        let reader = Arc::new(Group::<false>(shared.clone()));
        let writer = Group::<true>(shared.clone());
        writer.0.send(1).unwrap();
        let clone = reader.clone();
        let other = thread::spawn(move || {
            drop(clone);
            let result = writer.0.send(2);
            drop(writer);
            result
        });
        drop(reader);
        let result = other.join().unwrap();
        let state = shared.0.lock().unwrap();
        assert!(state.sealed && state.fifo.is_empty());
        assert_eq!(state.drops, 2);
        assert_eq!(state.seals, 1);
        let values = state.retired.as_ref().unwrap();
        match result {
            Ok(()) => assert_eq!(values, &[1, 2]),
            Err(TrySendError::Closed(2)) => assert_eq!(values, &[1]),
            _ => panic!("unexpected send outcome"),
        }
    });
}

#[test]
fn final_write_drop_preserves_reader_suffix() {
    loom::model(|| {
        let shared = Arc::new(Shared(Mutex::new(State::default())));
        let reader = Group::<false>(shared.clone());
        let writer = Arc::new(Group::<true>(shared.clone()));
        let clone = writer.clone();
        let other = thread::spawn(move || {
            clone.0.send(3).unwrap();
            clone.0.send(4).unwrap();
            drop(clone);
        });
        drop(writer);
        other.join().unwrap();
        {
            let mut state = shared.0.lock().unwrap();
            assert!(state.sealed && state.retired.is_none());
            assert_eq!(consume(&mut state.fifo, true), Ok(3));
        }
        drop(reader);
        let state = shared.0.lock().unwrap();
        assert_eq!(state.retired.as_ref().unwrap(), &[4]);
        assert_eq!(state.seals, 1);
        assert_eq!(state.drops, 2);
    });
}
