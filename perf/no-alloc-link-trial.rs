//! Disposable optimized link trial; see docs/no-alloc-protocol.md.
use ritsu::{channel, time::Timer, LocalExecutor};
use ritsu_http_proto::{encode_response, BodyLength, Headers, Status};
use ritsu_ws::frame::{Encoder, Opcode, Role};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    future::{poll_fn, Future},
    hint::black_box,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    task::{Poll, Wake, Waker},
    time::Duration,
};

struct Refuse;
static CHECKING: AtomicBool = AtomicBool::new(false);
unsafe extern "C" {
    fn ritsu_link_trial_allocation();
}

// SAFETY: All operations delegate to System with the original arguments.
// The unresolved symbol in the refusal arm is a link diagnostic, not code to run.
unsafe impl GlobalAlloc for Refuse {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if option_env!("RITSU_LINK_REFUSE").is_some() && CHECKING.load(Relaxed) {
            unsafe { ritsu_link_trial_allocation() };
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: Refuse = Refuse;

fn checked<T>(run: impl FnOnce() -> T) -> T {
    CHECKING.store(true, Relaxed);
    let result = run();
    CHECKING.store(false, Relaxed);
    result
}

#[inline(never)]
fn wake(waker: &Waker) {
    waker.wake_by_ref();
}

struct AllocatingWake;
impl Wake for AllocatingWake {
    fn wake(self: Arc<Self>) {
        std::mem::drop(black_box(Box::new(1_u64)));
    }
}

#[test]
fn named_cuts() {
    if option_env!("RITSU_LINK_EMPTY").is_some() {
        // No protocol or runtime call, and no bare allocation in the cut.
        checked(|| black_box(42));
        return;
    }
    let mut bytes = Vec::with_capacity(128);
    let mut encoder = Encoder::new(Role::Server);
    checked(|| encoder.encode(true, Opcode::Binary, b"trial", None, &mut bytes)).unwrap();
    assert_eq!(bytes, b"\x82\x05trial");

    let headers = Headers::new();
    bytes.clear();
    checked(|| encode_response(&mut bytes, Status::OK, &headers, BodyLength::Fixed(0), None))
        .unwrap();
    assert_eq!(bytes, b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");

    let (tx, rx) = channel::bounded(1);
    tx.try_send(7).unwrap();
    assert_eq!(checked(|| rx.try_recv()).unwrap(), 7);

    let allocates = Waker::from(Arc::new(AllocatingWake));
    checked(|| wake(black_box(Waker::noop())));
    checked(|| wake(black_box(&allocates)));

    LocalExecutor::new().run_until(async {
        let mut timer = Timer::after(Duration::from_secs(60));
        poll_fn(|cx| {
            assert!(checked(|| Pin::new(&mut timer).poll(cx)).is_pending());
            Poll::Ready(())
        })
        .await;
    });
}
