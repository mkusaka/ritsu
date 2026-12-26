use ritsu::{primitives::VersionedEvent, LocalExecutor};
use std::{
    future::Future,
    sync::Arc,
    task::{Context, Wake, Waker},
};

#[test]
fn cancelled_selection_does_not_acknowledge_a_revision() {
    let event = VersionedEvent::new();
    let mut listener = event.subscribe();
    {
        let mut wait = std::pin::pin!(listener.changed());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert_eq!(event.notify(), Some(1));
    }
    assert_eq!(listener.last_seen(), 0);
    let clone = listener.clone();
    let later = event.subscribe();
    let ex = LocalExecutor::new();
    assert_eq!(ex.run_until(listener.changed()), Some(1));
    assert_eq!(later.last_seen(), 1);
    assert_eq!(event.notify(), Some(2));
    assert!(event.close());
    assert!(!event.close());
    assert_eq!(event.notify(), None);
    for mut cursor in [listener, clone, later] {
        assert_eq!(ex.run_until(cursor.changed()), Some(2));
        assert_eq!(ex.run_until(cursor.changed()), None);
        assert_eq!(cursor.last_seen(), 2);
    }
    assert_eq!(ex.run_until(event.subscribe().changed()), None);
}

#[test]
fn final_remote_publisher_drop_wakes_subscriber() {
    let event = VersionedEvent::new();
    let owner = event.clone();
    let mut listener = event.subscribe();
    drop(event);
    assert_eq!(owner.notify(), Some(1));
    let ex = LocalExecutor::new();
    assert_eq!(ex.run_until(listener.changed()), Some(1));
    let job = ex.spawn_local(async move { listener.changed().await });
    assert!(ex.tick());
    std::thread::spawn(move || drop(owner)).join().unwrap();
    assert_eq!(ex.run_until(job), Ok(None));
}

#[test]
fn callback_can_publish_another_revision() {
    struct Publish(VersionedEvent);
    impl Wake for Publish {
        fn wake(self: Arc<Self>) {
            assert_eq!(self.0.notify(), Some(2));
        }
    }
    let event = VersionedEvent::new();
    let mut listener = event.subscribe();
    let mut wait = std::pin::pin!(listener.changed());
    let waker = Waker::from(Arc::new(Publish(event.clone())));
    let mut cx = Context::from_waker(&waker);
    assert!(wait.as_mut().poll(&mut cx).is_pending());
    assert_eq!(event.notify(), Some(1));
    assert_eq!(wait.as_mut().poll(&mut cx), std::task::Poll::Ready(Some(2)));
}

#[test]
fn concurrent_publishers_produce_distinct_revisions() {
    let event = VersionedEvent::new();
    let mut listener = event.subscribe();
    let mut revisions = vec![];
    std::thread::scope(|s| {
        let publishers = (0..4)
            .map(|_| {
                s.spawn(|| {
                    (0..256)
                        .map(|_| event.notify().unwrap())
                        .collect::<Vec<_>>()
                })
            })
            .collect::<Vec<_>>();
        for p in publishers {
            revisions.extend(p.join().unwrap());
        }
    });
    revisions.sort_unstable();
    assert_eq!(revisions, (1..=1024).collect::<Vec<_>>());
    drop(event);
    let ex = LocalExecutor::new();
    assert_eq!(ex.run_until(listener.changed()), Some(1024));
    assert_eq!(ex.run_until(listener.changed()), None);
}
