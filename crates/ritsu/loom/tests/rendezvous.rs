use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
include!("../../src/primitives/wait_steps.rs");
include!("../../src/channel/rendezvous_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
wait_steps!(run);
ticket_map!(run);
rendezvous_steps!(run);

#[test]
fn either_a_match_or_withdrawal_recovers_the_offer() {
    loom::model(|| {
        let mut writers = BTreeMap::new();
        let mut next = 0;
        let id = book(&mut writers, &mut next, 1);
        let mut offers = BTreeMap::new();
        deposit(&mut offers, id, 42);
        let state = Arc::new(Mutex::new((writers, offers)));
        let remote = state.clone();
        let receive = thread::spawn(move || {
            let mut state = remote.lock().unwrap();
            let (writers, offers) = &mut *state;
            accept(writers, offers)
        });
        let remote = state.clone();
        let close = thread::spawn(move || detach(&mut remote.lock().unwrap().0));
        let (cancelled, returned) = {
            let mut state = state.lock().unwrap();
            (withdraw(&mut state.0, id), withdraw(&mut state.1, id))
        };
        let received = receive.join().unwrap();
        let closed = close.join().unwrap().remove(&id);
        assert_eq!(
            [closed, cancelled, received.map(|x| x.0)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(
            [returned, received.map(|x| x.1)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>(),
            vec![42]
        );
    });
}

#[test]
fn cancellation_before_or_after_delivery_never_loses_ownership() {
    loom::model(|| {
        let mut readers = BTreeMap::new();
        let mut next = 0;
        let id = book(&mut readers, &mut next, 10);
        let state = Arc::new(Mutex::new((readers, BTreeMap::new())));
        let remote = state.clone();
        let send = thread::spawn(move || {
            let mut state = remote.lock().unwrap();
            let (readers, delivered) = &mut *state;
            deliver(readers, delivered, 42)
        });
        let pair = {
            let mut state = state.lock().unwrap();
            (withdraw(&mut state.0, id), withdraw(&mut state.1, id))
        };
        match send.join().unwrap() {
            Ok(10) => assert_eq!(pair, (None, Some(42))),
            Err(42) => assert_eq!(pair, (Some(10), None)),
            _ => unreachable!(),
        }
    });
}
