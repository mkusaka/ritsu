//! Actual sticky decision, B-tree actions and subscriber recheck. A u8
//! identifies a borrowed observer. Callback invocation is outside the lock.
#![forbid(unsafe_code)]
use loom::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
};
use std::collections::BTreeMap;
include!("../../../verus-async/src/cancellation.rs");
#[allow(dead_code)]
#[path = "../../src/primitives/wait_steps.rs"]
mod wait_steps;
use wait_steps::*;
#[allow(dead_code)]
#[path = "../../src/primitives/grant_steps.rs"]
mod grant_steps;
use grant_steps::*;
#[path = "../../src/primitives/subscription_steps.rs"]
mod subscription_steps;
use subscription_steps::poll_retry;
macro_rules! items { ($($i:item)*) => { $(#[allow(dead_code)] $i)* }; }
include!("../../src/sync/token_steps.rs");
token_steps!(items);

#[derive(Default)]
struct Flag {
    cancelled: AtomicBool,
    listeners: Mutex<(BTreeMap<u128, u8>, u128)>,
}
impl Flag {
    fn cancel(&self) -> Option<BTreeMap<u128, u8>> {
        sticky_broadcast!(publish set_token(&self.cancelled),
            detach(&mut self.listeners.lock().unwrap().0))
    }
    fn poll(&self, ticket: &mut Option<u128>, observer: u8, recheck: bool) -> (bool, Option<u8>) {
        let mut listeners = self.listeners.lock().unwrap();
        let (q, next) = &mut *listeners;
        sticky_broadcast!(listen recheck && read_token(&self.cancelled),observer,
            poll_retry(q,next,ticket,observer,false))
    }
}
fn check_registration(recheck: bool) {
    loom::model(move || {
        let flag = Arc::new(Flag::default());
        let writer = flag.clone();
        let notifier = thread::spawn(move || writer.cancel().unwrap());
        let mut ticket = None;
        let waiting = !read_token(&flag.cancelled) && !flag.poll(&mut ticket, 1, recheck).0;
        let mut batch = notifier.join().unwrap();
        if waiting {
            assert_eq!(
                withdraw(&mut batch, ticket.unwrap()),
                Some(1),
                "lost cancellation notification"
            );
        }
        assert!(flag.cancel().is_none());
        assert!(read_token(&flag.cancelled));
        assert!(flag.listeners.lock().unwrap().0.is_empty());
    });
}

#[test]
fn cancellation_races_listener_registration() {
    check_registration(true);
}

#[test]
#[should_panic(expected = "lost cancellation notification")]
fn missing_recheck_can_strand_a_listener() {
    check_registration(false);
}

#[test]
fn two_publishers_race_repoll_and_withdrawal() {
    loom::model(|| {
        let flag = Arc::new(Flag::default());
        let mut ticket = None;
        assert_eq!(flag.poll(&mut ticket, 1, true), (false, None));
        let a = flag.clone();
        let b = flag.clone();
        let first = thread::spawn(move || a.cancel());
        let second = thread::spawn(move || b.cancel());
        let (_, displaced) = flag.poll(&mut ticket, 2, true);
        let retired = withdraw(&mut flag.listeners.lock().unwrap().0, ticket.unwrap());
        let a = first.join().unwrap();
        let b = second.join().unwrap();
        assert_ne!(a.is_some(), b.is_some());
        let mut batch = a.or(b).unwrap();
        let detached = withdraw(&mut batch, ticket.unwrap());
        let mut observers: Vec<_> = [retired, displaced, detached]
            .into_iter()
            .flatten()
            .collect();
        observers.sort_unstable();
        assert_eq!(observers, [1, 2]);
        assert!(batch.is_empty());
    });
}
