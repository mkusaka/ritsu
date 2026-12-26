use ritsu::io::BufferPool;
#[test]
fn exact_length_and_aligned_reuse() {
    for (len, align) in [(1, 1), (3, 64), (32, 512), (4096, 4096), (4097, 8192)] {
        let pool = BufferPool::new_aligned(2, len, align).unwrap();
        let mut a = pool.try_acquire().unwrap();
        let b = pool.try_acquire().unwrap();
        let address = a.as_ptr().addr();
        assert_eq!(address % align, 0);
        assert_eq!(b.as_ptr().addr() % align, 0);
        assert_ne!(address, b.as_ptr().addr());
        assert_eq!(a.len(), len);
        a.fill(42);
        drop(a);
        let c = pool.try_acquire().unwrap();
        assert_eq!(address, c.as_ptr().addr());
        assert_eq!(c.len(), len);
        assert!(c.iter().all(|&v| v == 0));
    }
}

#[test]
fn invalid_layouts_are_rejected_before_allocation() {
    for (count, size, align) in [
        (0, 32, 8),
        (1, 0, 8),
        (1, 1, 0),
        (1, 8, 3),
        (1, usize::MAX, 2),
        (usize::MAX, 4, 4),
    ] {
        assert_eq!(
            BufferPool::new_aligned(count, size, align)
                .err()
                .unwrap()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
    }
}

#[test]
fn cancellation_forwards_a_clean_grant_without_barging() {
    use std::{
        future::Future,
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        },
        task::{Context, Wake, Waker},
    };
    struct Inspect(BufferPool, AtomicUsize);
    impl Wake for Inspect {
        fn wake(self: Arc<Self>) {
            assert_eq!(self.0.available(), 0);
            assert!(self.0.try_acquire().is_none());
            self.1.fetch_add(1, Ordering::Relaxed);
        }
    }
    let pool = BufferPool::new_aligned(1, 13, 32).unwrap();
    let mut buf = pool.try_acquire().unwrap();
    let address = buf.as_ptr().addr();
    buf.fill(99);
    let observer = Arc::new(Inspect(pool.clone(), AtomicUsize::new(0)));
    let waker = Waker::from(observer.clone());
    let mut cx = Context::from_waker(&waker);
    let mut first = Box::pin(pool.acquire());
    let mut second = std::pin::pin!(pool.acquire());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    drop(buf);
    drop(first);
    assert_eq!(observer.1.load(Ordering::Relaxed), 2);
    let std::task::Poll::Ready(next) = second.as_mut().poll(&mut cx) else {
        panic!("lost grant")
    };
    assert_eq!(next.as_ptr().addr(), address);
    assert_eq!(&*next, &[0; 13]);
    drop(next);
    assert_eq!(pool.available(), 1);
}
