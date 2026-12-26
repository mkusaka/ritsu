//! Local and ticket jobs that return a value to another future.
use crate::blocking::isolated;
use std::{
    future::Future,
    panic::{catch_unwind, resume_unwind, AssertUnwindSafe},
    pin::Pin,
    task::{Context, Poll},
};

include!("runtime/cleanup_steps.rs");
include!("runtime/reply/inline_steps.rs");
macro_rules! decision {
    ($item:item) => {
        $item
    };
}
cleanup_steps!(decision);
inline_steps!(decision);

pin_project_lite::pin_project! {
    struct Output<F, S> {
        #[pin]
        future: Option<F>,
        sender: Option<S>,
    }

    impl<F,S> PinnedDrop for Output<F,S> {
        fn drop(this: Pin<&mut Self>) {
            // A poll panic is already escaping. The child's destructor
            // cannot be allowed to replace it with a second failure.
            if std::thread::panicking() {
                let _ = isolated(|| this.project().future.set(None));
            }
        }
    }
}

pub(crate) fn returning<F: Future, S: FnOnce(F::Output)>(
    future: F,
    sender: S,
) -> impl Future<Output = ()> {
    Output {
        future: Some(future),
        sender: Some(sender),
    }
}

impl<F: Future, S: FnOnce(F::Output)> Future for Output<F, S> {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut this = self.project();
        let value = std::task::ready!(this.future.as_mut().as_pin_mut().unwrap().poll(cx));
        // Match .await by retiring the future before delivering its value.
        // A destructor failure cancels delivery. Guard result destruction
        // separately in case both user destructors panic.
        let clean = catch_unwind(AssertUnwindSafe(|| this.future.set(None)));
        let (deliver, rejected) = after_cleanup(Some(value), None, clean.is_ok());
        let action = settle_inline(this.sender, deliver);
        if let Err(primary) = clean {
            let _ = isolated(|| drop(rejected));
            resume_unwind(primary);
        }
        let (sender, value) = action.unwrap();
        sender(value);
        Poll::Ready(())
    }
}
