use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
include!("../../src/primitives/wait_steps.rs");
include!("../../src/primitives/grant_steps.rs");
include!("../../src/primitives/reset_steps.rs");
include!("../../src/permit_steps.rs");
include!("../../src/primitives/credit_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
wait_steps!(run);
ticket_map!(run);
grant_steps!(run);
reset_steps!(run);
permit_steps!(run);
credit_steps!(run);

#[derive(Default)]
struct State {
    q: BTreeMap<u128, usize>,
    free: usize,
    next: u128,
}
impl State {
    fn poll(&mut self, ticket: &mut Option<u128>, id: usize) -> bool {
        poll_credit(&mut self.q, &mut self.next, ticket, &mut self.free, id).0
    }
    fn release(&mut self, merge: bool) -> Option<(u128, usize)> {
        give(&mut self.q, &mut self.free, merge)
    }
    fn cancel(&mut self, ticket: &mut Option<u128>, merge: bool) -> Option<(u128, usize)> {
        cancel_credit(&mut self.q, ticket, &mut self.free, merge).1
    }
}

#[test]
fn two_releases_and_a_cancellation_conserve_two_independent_grants() {
    loom::model(|| {
        let mut pool = State::default();
        let mut first = None;
        let mut second = None;
        let mut third = None;
        assert!(!pool.poll(&mut first, 10));
        assert!(!pool.poll(&mut second, 20));
        assert!(!pool.poll(&mut third, 30));
        let state = Arc::new(Mutex::new(pool));
        let tasks = [state.clone(), state.clone()]
            .map(|remote| thread::spawn(move || remote.lock().unwrap().release(false)));
        let forwarded = state.lock().unwrap().cancel(&mut first, false);
        assert!(first.is_none());
        let mut deliveries = tasks
            .into_iter()
            .filter_map(|task| task.join().unwrap())
            .chain(forwarded)
            .collect::<Vec<_>>();
        deliveries.sort_unstable();
        assert!(deliveries == [(1, 20), (2, 30)] || deliveries == [(0, 10), (1, 20), (2, 30)]);
        let mut pool = state.lock().unwrap();
        assert!(pool.poll(&mut second, 21));
        assert!(pool.poll(&mut third, 31));
        assert!(second.is_none() && third.is_none() && pool.q.is_empty());
        assert_eq!(pool.free, 0);
        assert!(pool.cancel(&mut second, false).is_none());
        pool.release(false);
        pool.release(false);
        assert_eq!(pool.free, 2);
    });
}

#[test]
fn selected_signal_cancellation_merges_with_concurrent_set() {
    loom::model(|| {
        let mut pool = State::default();
        let mut first = None;
        assert!(!pool.poll(&mut first, 7));
        assert_eq!(pool.release(true), Some((0, 7)));
        let state = Arc::new(Mutex::new(pool));
        let remote = state.clone();
        let producer = thread::spawn(move || remote.lock().unwrap().release(true));
        assert!(state.lock().unwrap().cancel(&mut first, true).is_none());
        assert!(producer.join().unwrap().is_none());
        let mut pool = state.lock().unwrap();
        assert_eq!(pool.free, 1);
        let mut other = None;
        assert!(pool.poll(&mut other, 8));
        assert_eq!(pool.free, 0);
    });
}
