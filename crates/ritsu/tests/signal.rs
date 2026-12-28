#![cfg(all(unix, feature = "signal"))]
include!("cases/signal.rs");
use ritsu::internal::shutdown_idle_reactor;

// The new core has no such thread, so this stays here.
#[test]
fn dropped_listeners_let_the_reactor_stop() {
    let _guard = exclusive();
    let signal = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    assert!(!shutdown_idle_reactor().unwrap());
    drop(signal);
    assert!(shutdown_idle_reactor().unwrap());
    // Later listeners start a fresh driver.
    let mut signal = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    raise(SignalKind::USER_DEFINED1);
    within(signal.recv()).unwrap();
}
