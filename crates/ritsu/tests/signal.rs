#![cfg(all(unix, feature = "signal"))]
include!("cases/signal.rs");

// The new core has no such thread, so this stays here.
#[test]
fn dropped_listeners_let_the_reactor_stop() {
    let _guard = exclusive();
    let signal = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    drop(signal);
    // Later listeners start a fresh driver.
    let mut signal = Signal::new(SignalKind::USER_DEFINED1).unwrap();
    raise(SignalKind::USER_DEFINED1);
    within(signal.recv()).unwrap();
}
