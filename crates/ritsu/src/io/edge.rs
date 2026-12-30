//! The common single waiter borrows its registration from the descriptor.
use crate::primitives::{Event, Listener};
use std::{
    future::Future,
    pin::Pin,
    sync::{Mutex, OnceLock},
    task::{Context, Poll, Waker},
};

include!("edge_steps.rs");
macro_rules! emit { ($($i:item)*) => { $($i)* }; }
edge_steps!(emit);
refresh_steps!(emit);

#[derive(Default)]
struct State {
    high: u64,
    slot: Option<(u64, Option<Waker>)>,
}

#[derive(Default)]
pub(super) struct Edge {
    state: Mutex<State>,
    overflow: OnceLock<Event>,
}

pub(super) enum Registration<'a> {
    Direct(&'a Edge, u64),
    Shared(Listener),
}

impl Edge {
    pub(super) fn retire(&self) {
        // Overflow listeners own their queue. Only the direct slot borrows.
        let held = {
            let State { high, slot } = &mut *self.state.lock().unwrap();
            detach_edge(slot, *high)
        };
        crate::primitives::retire_committed(held);
    }

    pub(super) fn listen(&self) -> Registration<'_> {
        let id = {
            let mut state = self.state.lock().unwrap();
            let State { high, slot } = &mut *state;
            enroll(high, slot)
        };
        match id {
            Some(id) => Registration::Direct(self, id),
            None => Registration::Shared(self.overflow.get_or_init(Event::new).listen()),
        }
    }

    pub(super) fn notify_guarded(&self) {
        // Each path enrolls before its syscall recheck. An edge between
        // the two detachments may cause a harmless extra syscall.
        let held = {
            let mut state = self.state.lock().unwrap();
            let id = state.high;
            detach_edge(&mut state.slot, id)
        };
        if let Some(other) = self.overflow.get() {
            other.notify_guarded();
        }
        if let Some(waker) = held {
            let _ = crate::blocking::isolated(|| waker.wake());
        }
    }
}

impl Future for Registration<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        match self.get_mut() {
            Self::Shared(wait) => Pin::new(wait).poll(cx),
            Self::Direct(edge, id) => {
                let next = cx.waker().clone();
                let (pending, retired) =
                    refresh_edge(&mut edge.state.lock().unwrap().slot, *id, next);
                // The old observer can reenter the reactor while being retired.
                crate::primitives::retire_observer(retired);
                if pending {
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            }
        }
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        if let Self::Direct(edge, id) = self {
            let old = detach_edge(&mut edge.state.lock().unwrap().slot, *id);
            crate::primitives::retire_observer(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        task::Wake,
    };
    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }
    #[test]
    fn direct_and_shared_waiters_survive_stale_drop_and_repoll() {
        let edge = Edge::default();
        let first = Arc::new(Count::default());
        let second = Arc::new(Count::default());
        let a = Waker::from(first.clone());
        let b = Waker::from(second.clone());
        let mut cx = Context::from_waker(&b);
        let mut old = edge.listen();
        assert!(Pin::new(&mut old)
            .poll(&mut Context::from_waker(&a))
            .is_pending());
        assert!(Pin::new(&mut old).poll(&mut cx).is_pending());
        let mut shared = edge.listen();
        assert!(Pin::new(&mut shared).poll(&mut cx).is_pending());
        let mut abandoned = edge.listen();
        assert!(Pin::new(&mut abandoned).poll(&mut cx).is_pending());
        drop(abandoned);
        edge.notify_guarded();
        let mut current = edge.listen();
        assert!(Pin::new(&mut old).poll(&mut cx).is_ready());
        drop(old);
        assert!(Pin::new(&mut shared).poll(&mut cx).is_ready());
        assert!(Pin::new(&mut current).poll(&mut cx).is_pending());
        edge.notify_guarded();
        assert!(Pin::new(&mut current).poll(&mut cx).is_ready());
        assert_eq!(first.0.load(Ordering::Relaxed), 0);
        assert_eq!(second.0.load(Ordering::Relaxed), 3);
    }
    #[test]
    fn refreshing_during_unwind_preserves_the_original_panic() {
        struct Hostile;
        impl Wake for Hostile {
            fn wake(self: Arc<Self>) {
                drop(self);
            }
        }
        impl Drop for Hostile {
            fn drop(&mut self) {
                panic!("retired during repoll")
            }
        }
        struct Refresh<'a>(Registration<'a>);
        impl Drop for Refresh<'_> {
            fn drop(&mut self) {
                let mut cx = Context::from_waker(Waker::noop());
                let _ = Pin::new(&mut self.0).poll(&mut cx);
            }
        }
        let edge = Edge::default();
        let err = std::panic::catch_unwind(|| {
            let mut refresh = Refresh(edge.listen());
            let old = Waker::from(Arc::new(Hostile));
            assert!(Pin::new(&mut refresh.0)
                .poll(&mut Context::from_waker(&old))
                .is_pending());
            drop(old);
            panic!("primary failure");
        })
        .unwrap_err();
        assert_eq!(err.downcast_ref::<&str>(), Some(&"primary failure"));
        assert!(matches!(edge.listen(), Registration::Direct(_, _)));
    }

    #[test]
    fn cancel_during_unwind() {
        let edge = Edge::default();
        struct Hostile;
        impl std::task::Wake for Hostile {
            fn wake(self: Arc<Self>) {
                drop(self)
            }
        }
        impl Drop for Hostile {
            fn drop(&mut self) {
                panic!("observer retired")
            }
        }
        let primary = std::panic::catch_unwind(|| {
            let waker = Waker::from(Arc::new(Hostile));
            let mut pending = std::pin::pin!(edge.listen());
            assert!(pending
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            drop(waker);
            panic!("primary")
        })
        .unwrap_err();
        assert_eq!(primary.downcast_ref::<&str>(), Some(&"primary"));
        assert!(matches!(edge.listen(), Registration::Direct(..)));
    }
    #[test]
    fn exhausted_generation_never_wraps() {
        let edge = Edge::default();
        edge.state.lock().unwrap().high = u64::MAX - 1;
        let mut last = edge.listen();
        edge.notify_guarded();
        let mut later = edge.listen();
        assert!(matches!(later, Registration::Shared(_)));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(Pin::new(&mut last).poll(&mut cx).is_ready());
        assert!(Pin::new(&mut later).poll(&mut cx).is_pending());
        edge.notify_guarded();
        assert!(Pin::new(&mut later).poll(&mut cx).is_ready());
    }
}
