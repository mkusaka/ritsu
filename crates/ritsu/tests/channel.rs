use ritsu::{
    oneshot::{channel, Closed},
    LocalExecutor,
};

#[test]
fn remote_send_after_registration() {
    let ex = LocalExecutor::new();
    let (tx, rx) = channel();
    let task = ex.spawn_local(rx);
    assert!(ex.tick());
    std::thread::spawn(move || tx.send(42))
        .join()
        .unwrap()
        .unwrap();
    assert!(ex.tick());
    assert_eq!(ex.run_until(task), Ok(Ok(42)));
}

#[test]
fn abandoned_sender_wakes_task() {
    let ex = LocalExecutor::new();
    let (tx, rx) = channel::<()>();
    let task = ex.spawn_local(rx);
    assert!(ex.tick());
    drop(tx);
    assert!(ex.tick());
    assert_eq!(ex.run_until(task), Ok(Err(Closed)));
}

#[test]
fn receiver_drop_returns_payload() {
    let (tx, rx) = channel();
    drop(rx);
    assert_eq!(tx.send(5), Err(5));
}

#[test]
fn early_send_needs_no_wake() {
    let (tx, rx) = channel();
    tx.send(42).unwrap();
    assert_eq!(LocalExecutor::new().run_until(rx), Ok(42));
}
