use ritsu::{sync::Phaser, LocalExecutor};
use std::{
    future::Future,
    task::{Context, Waker},
};

#[test]
fn retry_cannot_double_arrive_or_skip_a_completed_phase() {
    let phaser = Phaser::new();
    let mut a = phaser.register().unwrap();
    let mut b = phaser.register().unwrap();
    for _ in 0..2 {
        let mut wait = std::pin::pin!(a.arrive_and_wait());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert_eq!(phaser.phase(), 0);
    }
    let c = phaser.register().unwrap();
    assert_eq!(phaser.registered(), 3);
    {
        let mut wait = std::pin::pin!(b.arrive_and_wait());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    c.deregister();
    assert_eq!(phaser.phase(), 1);
    let driver = LocalExecutor::new();
    assert_eq!(driver.run_until(a.arrive_and_wait()), Some(1));
    assert_eq!(driver.run_until(b.arrive_and_wait()), Some(1));
    assert_eq!(phaser.phase(), 1);
    drop(b);
    assert_eq!(driver.run_until(a.arrive_and_wait()), Some(2));
    drop(a);
    assert_eq!(phaser.phase(), 3);
    assert_eq!(phaser.registered(), 0);
    let mut replacement = phaser.register().unwrap();
    assert_eq!(driver.run_until(replacement.arrive_and_wait()), Some(4));
}

#[test]
fn deregistering_arrived_party_removes_its_arrival() {
    let phaser = Phaser::new();
    let mut first = phaser.register().unwrap();
    let mut second = phaser.register().unwrap();
    let third = phaser.register().unwrap();
    {
        let mut wait = std::pin::pin!(first.arrive_and_wait());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    drop(first);
    assert_eq!(phaser.registered(), 2);
    drop(third);
    assert_eq!(phaser.phase(), 0);
    assert_eq!(
        LocalExecutor::new().run_until(second.arrive_and_wait()),
        Some(1)
    );
}

#[test]
fn repeated_arrivals_across_independent_drivers() {
    let phaser = Phaser::new();
    let count = if cfg!(miri) { 3 } else { 100 };
    let parties = [(); 3].map(|_| phaser.register().unwrap());
    std::thread::scope(|scope| {
        for mut party in parties {
            scope.spawn(move || {
                let driver = LocalExecutor::new();
                for phase in 1..=count {
                    assert_eq!(driver.run_until(party.arrive_and_wait()), Some(phase));
                }
            });
        }
    });
    assert_eq!(phaser.registered(), 0);
    assert_eq!(phaser.phase(), count + 1);
}
