use ritsu::{
    channel::{
        actor::{bounded, AskError},
        TryRecvError, TrySendError,
    },
    LocalExecutor,
};
use std::{
    future::Future,
    task::{Context, Poll, Waker},
};

#[test]
fn accepted_replies_can_be_reordered_and_drain_after_closing() {
    let (addr, mut inbox) = bounded::<u8, u16>(3);
    let ex = LocalExecutor::new();
    ex.run_until(async {
        addr.tell(0).await.unwrap();
        let first = addr.request(1).await.unwrap();
        let second = addr.request(2).await.unwrap();
        assert_eq!(addr.try_tell(3), Err(TrySendError::Full(3)));
        assert!(!addr.is_closed());
        assert!(inbox.close());
        assert!(addr.is_closed());
        assert_eq!(addr.ask(4).await, Err(AskError::Closed(4)));
        let note = inbox.recv().await.unwrap();
        assert_eq!(note.message, 0);
        assert!(note.reply.is_none());
        let a = inbox.recv().await.unwrap();
        let b = inbox.recv().await.unwrap();
        b.reply.unwrap().send(200).unwrap();
        a.reply.unwrap().send(100).unwrap();
        assert_eq!(first.await, Ok(100));
        assert_eq!(second.await, Ok(200));
        assert!(inbox.recv().await.is_err());
    });
}

#[test]
fn cancelled_call_does_not_retract_an_accepted_message() {
    let (addr, mut inbox) = bounded::<u8, u8>(1);
    let cx = &mut Context::from_waker(Waker::noop());
    {
        let mut accepted = std::pin::pin!(addr.ask(11));
        assert!(accepted.as_mut().poll(cx).is_pending());
    }
    {
        let mut blocked = std::pin::pin!(addr.ask(12));
        assert!(blocked.as_mut().poll(cx).is_pending());
    }
    let item = inbox.try_recv().unwrap();
    assert_eq!(item.message, 11);
    assert_eq!(item.reply.unwrap().send(13), Err(13));
    assert!(matches!(inbox.try_recv(), Err(TryRecvError::Empty)));
}

#[test]
fn dropped_inbox_resolves_queued_and_unadmitted_callers_differently() {
    let (addr, inbox) = bounded::<u8, u8>(1);
    let cx = &mut Context::from_waker(Waker::noop());
    let mut a = std::pin::pin!(addr.ask(1));
    let mut b = std::pin::pin!(addr.ask(2));
    assert!(a.as_mut().poll(cx).is_pending());
    assert!(b.as_mut().poll(cx).is_pending());
    drop(inbox);
    assert_eq!(a.as_mut().poll(cx), Poll::Ready(Err(AskError::Abandoned)));
    assert_eq!(b.as_mut().poll(cx), Poll::Ready(Err(AskError::Closed(2))));
}

#[test]
fn actor_and_callers_on_independent_drivers_keep_responses_separate() {
    let (addr, mut inbox) = bounded::<usize, usize>(1);
    let limit = if cfg!(miri) { 2 } else { 128 };
    std::thread::scope(|scope| {
        for client in 0..2 {
            let addr = addr.clone();
            scope.spawn(move || {
                let ex = LocalExecutor::new();
                for i in 0..limit {
                    let value = i * 2 + client;
                    assert_eq!(ex.run_until(addr.ask(value)), Ok(value + 1));
                }
            });
        }
        drop(addr);
        let ex = LocalExecutor::new();
        while let Ok(item) = ex.run_until(inbox.recv()) {
            item.reply.unwrap().send(item.message + 1).unwrap();
        }
    });
}
