//! Cancellation at every point where a future waits.

/// Wait for a future, or drop it whenever it is pending and begin again.
macro_rules! finish {
    ($cancel:expr, $future:expr) => {
        loop {
            if !$cancel {
                break $future.await;
            }
            let poll = {
                let mut future = std::pin::pin!($future);
                std::future::poll_fn(|cx| {
                    std::task::Poll::Ready(std::future::Future::poll(future.as_mut(), cx))
                })
                .await
            };
            match poll {
                std::task::Poll::Ready(result) => break result,
                std::task::Poll::Pending => ritsu::coop::yield_now().await,
            }
        }
    };
}
