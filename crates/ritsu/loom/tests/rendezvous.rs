use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
include!("../../src/channel/rendezvous_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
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
fn racing_receivers_take_an_offer_once() {
    loom::model(|| {
        let mut writers = BTreeMap::new();
        let mut next = 0;
        let id = book(&mut writers, &mut next, 1);
        let mut offers = BTreeMap::new();
        deposit(&mut offers, id, 42);
        let state = Arc::new(Mutex::new((writers, offers)));
        let peers = [(); 2].map(|_| {
            let state = state.clone();
            thread::spawn(move || {
                let mut state = state.lock().unwrap();
                let (writers, offers) = &mut *state;
                accept(writers, offers)
            })
        });
        let taken: Vec<_> = peers
            .into_iter()
            .filter_map(|peer| peer.join().unwrap())
            .collect();
        assert_eq!(taken, [(1, 42)]);
        let state = state.lock().unwrap();
        assert!(state.0.is_empty() && state.1.is_empty());
    });
}
