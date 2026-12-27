use ritsu::primitives::{AutoResetEvent, ManualResetEvent};
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Wake, Waker},
};

fn ready<F: Future<Output = ()> + Unpin>(future: &mut F) -> bool {
    Pin::new(future)
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_ready()
}

#[test]
fn manual_pulse_survives_reset_before_poll() {
    let event = ManualResetEvent::default();
    let mut first = event.wait();
    let mut second = event.wait();
    assert!(!ready(&mut first));
    assert!(!event.reset());
    assert!(event.set());
    assert!(!event.set());
    let mut while_open = event.wait();
    assert!(event.reset());
    let mut after = event.wait();
    assert!(ready(&mut first));
    assert!(ready(&mut second));
    assert!(ready(&mut while_open));
    assert!(!ready(&mut after));
    assert!(event.set());
    assert!(ready(&mut after));
}

#[test]
fn manual_callback_can_reset_and_register_again() {
    struct Reset(ManualResetEvent);
    impl Wake for Reset {
        fn wake(self: Arc<Self>) {
            assert!(self.0.reset());
            assert!(!ready(&mut self.0.wait()));
        }
    }
    let gate = ManualResetEvent::new(true);
    assert!(gate.is_set());
    assert!(ready(&mut gate.wait()));
    assert!(gate.reset());
    let waker = Waker::from(Arc::new(Reset(gate.clone())));
    let mut first = gate.wait();
    assert!(Pin::new(&mut first)
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    let mut second = gate.wait();
    gate.set();
    assert!(!gate.is_set());
    assert!(ready(&mut first));
    assert!(ready(&mut second));
    assert!(!ready(&mut gate.wait()));
}

#[test]
fn auto_coalesces_without_bypassing_or_losing_selected_credit() {
    let event = AutoResetEvent::new(true);
    event.set();
    assert!(event.is_set());
    assert!(event.try_wait());
    assert!(!event.try_wait());
    let mut first = event.wait();
    let mut last = event.wait();
    assert!(!ready(&mut first));
    assert!(!ready(&mut last));
    event.set();
    assert!(!event.try_wait());
    drop(first);
    assert!(ready(&mut last));
    let mut selected = event.wait();
    assert!(!ready(&mut selected));
    event.set();
    event.set();
    drop(selected);
    assert!(ready(&mut event.wait()));
    assert!(!event.is_set());
}
