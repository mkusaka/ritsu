use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::BTreeMap;
include!("../../src/primitives/wait_steps.rs");
include!("../../src/primitives/grant_steps.rs");
include!("../../src/primitives/mutex_steps.rs");
macro_rules! run {
    ($($i:item)*) => { $(#[allow(dead_code)] $i)* };
}
wait_steps!(run);
ticket_map!(run);
grant_steps!(run);
mutex_steps!(run);
include!("../../src/sync/lock_steps.rs");
include!("../../src/sync/guard_steps.rs");
macro_rules! restore_only {
    ($take:item $restore:item $exclusive:item) => {
        $restore
    };
}
lock_steps!(restore_only);
guard_steps!(run);

#[derive(Default)]
struct State {
    value: Option<usize>,
    reserved: bool,
    queue: BTreeMap<u128, usize>,
    next: u128,
}
impl State {
    fn poll(&mut self, key: &mut Option<u128>, observer: usize) -> (Option<usize>, Option<usize>) {
        poll_lock(
            &mut self.value,
            &mut self.reserved,
            &mut self.queue,
            &mut self.next,
            key,
            observer,
        )
    }
}

#[test]
fn cancellation_and_late_registration_cannot_steal_the_value() {
    loom::model(|| {
        let mut state = State::default();
        let mut a = None;
        let mut b = None;
        assert_eq!(state.poll(&mut a, 1), (None, None));
        assert_eq!(state.poll(&mut b, 2), (None, None));
        let shared = Arc::new(Mutex::new(state));
        let releasing = shared.clone();
        let release = thread::spawn(move || {
            let mut live = releasing.lock().unwrap();
            let State {
                value,
                queue,
                reserved,
                ..
            } = &mut *live;
            let mut guard = Some(42);
            restore_guard(value, &mut guard);
            assert!(guard.is_none());
            select_lock(queue, reserved)
        });
        let cancelling = shared.clone();
        let cancel = thread::spawn(move || {
            let mut live = cancelling.lock().unwrap();
            let State {
                queue, reserved, ..
            } = &mut *live;
            let (withdrawn, forwarded) = cancel_lock(queue, reserved, &mut a);
            assert!(a.is_none());
            assert_eq!(cancel_lock(queue, reserved, &mut a), (None, None));
            (withdrawn, forwarded)
        });
        let mut c = None;
        {
            let mut live = shared.lock().unwrap();
            let reserved = live.reserved;
            assert!(take_unreserved(&mut live.value, reserved).is_none());
            assert_eq!(live.poll(&mut c, 3), (None, None));
        }
        let selected = release.join().unwrap();
        let (withdrawn, forwarded) = cancel.join().unwrap();
        assert_eq!(forwarded.or(selected), Some((1, 2)));
        assert_eq!(withdrawn.or(selected.map(|(_, w)| w)), Some(1));
        let mut live = shared.lock().unwrap();
        assert_eq!(live.poll(&mut b, 4), (Some(42), Some(4)));
        assert_eq!(live.poll(&mut c, 5), (None, Some(3)));
        assert!(!live.reserved);
        assert!(live.value.is_none());
    });
}
