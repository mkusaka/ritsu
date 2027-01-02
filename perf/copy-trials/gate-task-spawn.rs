// Deterministic exercise of the moving scheduler's task state, without a worker queue.
fn task_spawn(n: usize) {
    use ritsu_core_proto::task::{self, Runnable, Schedule};
    use std::{pin::Pin, task::Waker};

    struct Inline;
    impl Schedule for Inline {
        fn schedule(_: Runnable<Self>) {
            panic!("a self-wake must retain the current runnable");
        }
    }

    let mut joiner = Context::from_waker(Waker::noop());
    for value in 0..n {
        let mut paused = false;
        let (first, mut handle) = task::new(
            poll_fn(move |cx| {
                if std::mem::replace(&mut paused, true) {
                    Poll::Ready(black_box(value))
                } else {
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            }),
            Inline,
        );
        assert!(Pin::new(&mut handle).poll(&mut joiner).is_pending());
        let second = first.run().expect("self-woken task");
        assert!(second.run().is_none());
        assert_eq!(
            Pin::new(&mut handle).poll(&mut joiner),
            Poll::Ready(Ok(value))
        );
    }
}
