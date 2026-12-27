use loom::{
    sync::{Arc, Mutex},
    thread,
};
include!("../../src/channel/pipe_steps.rs");
macro_rules! run { ($($i:item)*)=>{$($i)*}; }
pipe_steps!(run);

#[test]
fn first_wait_and_last_peer_drop_have_no_missing_wakeup() {
    for (write, exhausted) in [(false, false), (true, false), (false, true), (true, true)] {
        loom::model(move || {
            let state = Arc::new(Mutex::new((false, false)));
            let peer = state.clone();
            let close = thread::spawn(move || {
                let mut state = peer.lock().unwrap();
                state.0 = true;
                state.1
            });
            let step = {
                let mut state = state.lock().unwrap();
                let mut head = 0;
                let mut used = usize::from(write);
                let step = prefix(1, &mut head, &mut used, write, state.0, 1, exhausted);
                assert_eq!((head, used), (0, usize::from(write)));
                if step == Step::Wait {
                    state.1 = true;
                }
                step
            };
            assert_eq!(
                step,
                if close.join().unwrap() {
                    Step::Wait
                } else if exhausted {
                    Step::Yield
                } else {
                    Step::Closed
                }
            );
        });
    }
}
