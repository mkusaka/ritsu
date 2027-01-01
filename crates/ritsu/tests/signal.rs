#![cfg(all(unix, feature = "signal"))]
include!("cases/signal.rs");

#[test]
fn a_new_listener_receives_after_the_previous_owner_exits() {
    let _guard = exclusive();
    let mut signal = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    assert!(poll_once(signal.recv()).is_pending());
    drop(signal);
    // poll_once drops its driver; the next listener has a new registration.
    let mut signal = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    raise(SignalKind::USER_DEFINED1);
    within(signal.recv()).unwrap();
}
