//! An Arc allocation gives the pinned payload a stable address. Worker
//! and observer handles expose disjoint operations on the same allocation.
use super::*;
use crate::runtime::atomic_pool::Lease;
enum Credit {
    Legacy(Reservation),
    Atomic(Lease),
    Embedded(Lease),
}
use crate::ticket_executor::Signal;
use std::sync::{OnceLock, TryLockError};
use std::task::Wake;

include!("inline_steps.rs");
macro_rules! items { ($($i:item)*)=>{ $($i)* }; }
inline_steps!(items);
include!("transfer_steps.rs");
transfer_steps!(items);

struct Allocation<F: Future, O> {
    // The hidden lock supplies Sync for a Send-only future and rejects any
    // overlapping projection. Neither receipt nor cancellation uses it.
    body: Mutex<Option<F>>,
    control: Mutex<Pair<F::Output, O>>,
}
impl<F: Future, O> Cancel for Allocation<F, O> {
    fn request(&self) {
        self.control.request();
    }
}
impl<F: Future + Send, O: Observer> Receipt<F::Output, O> for Allocation<F, O>
where
    F::Output: Send,
{
    fn state(&self) -> &Mutex<Pair<F::Output, O>> {
        &self.control
    }
}

trait Runner: Send + Sync {
    fn route(&self) -> &OnceLock<Signal> {
        unreachable!("separate wake route")
    }
    fn waker(self: Arc<Self>) -> Waker {
        unreachable!("separate wake route")
    }
    fn step(&self, cx: Option<&mut Context<'_>>, reservation: &mut Option<Credit>) -> Poll<()>;
}

// A waker reaches only this immutable, one-time route. The route is
// installed after stealing, so it always points at the final owner.
// The worker disarms its own stored waker on every terminal path.
struct Embedded<F: Future, O> {
    task: Allocation<F, O>,
    signal: OnceLock<Signal>,
}
impl<F: Future, O> Cancel for Embedded<F, O> {
    fn request(&self) {
        self.task.request()
    }
}
impl<F: Future + Send, O: Observer> Receipt<F::Output, O> for Embedded<F, O>
where
    F::Output: Send,
{
    fn state(&self) -> &Mutex<Pair<F::Output, O>> {
        &self.task.control
    }
}
impl<F: Future, O> Wake for Embedded<F, O> {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.signal.get().expect("bound route").notify();
    }
}
impl<F: Future + Send + 'static, O: Observer> Runner for Embedded<F, O>
where
    F::Output: Send,
{
    fn route(&self) -> &OnceLock<Signal> {
        &self.signal
    }
    fn waker(self: Arc<Self>) -> Waker {
        Waker::from(self)
    }
    fn step(&self, cx: Option<&mut Context<'_>>, reservation: &mut Option<Credit>) -> Poll<()> {
        self.task.step(cx, reservation)
    }
}

// The only type that can call Runner::step. Never implement Clone or
// export its runner. Inbox, thief and executor transfer the whole value.
pub(crate) struct Inline {
    runner: Arc<dyn Runner>,
    reservation: Option<Credit>,
}

impl Inline {
    pub(in crate::runtime) fn new<F: Future + Send + 'static, O: Observer>(
        future: F,
        reservation: Reservation,
    ) -> (Self, Handle<F::Output, O>)
    where
        F::Output: Send + 'static,
    {
        Self::allocate(future, Credit::Legacy(reservation))
    }
    pub(in crate::runtime) fn atomic<F: Future + Send + 'static, O: Observer>(
        future: F,
        lease: Lease,
        limit: usize,
    ) -> (Self, Handle<F::Output, O>)
    where
        F::Output: Send + 'static,
    {
        if std::mem::size_of::<Embedded<F, O>>() > limit {
            return Self::allocate(future, Credit::Atomic(lease));
        }
        let storage = Arc::new(Embedded {
            task: Allocation {
                body: Mutex::new(Some(future)),
                control: empty(),
            },
            signal: OnceLock::new(),
        });
        (
            Self {
                runner: storage.clone(),
                reservation: Some(Credit::Embedded(lease)),
            },
            Handle(Some(storage)),
        )
    }
    pub(in crate::runtime) fn embedded(&self) -> bool {
        matches!(self.reservation, Some(Credit::Embedded(_)))
    }
    pub(crate) fn bind(&self, signal: Signal) {
        assert!(self.runner.route().set(signal).is_ok(), "one wake route");
    }
    pub(crate) fn signal(&self) -> &Signal {
        self.runner.route().get().expect("bound route")
    }
    pub(crate) fn waker(&self) -> Waker {
        self.runner.clone().waker()
    }
    fn allocate<F: Future + Send + 'static, O: Observer>(
        future: F,
        reservation: Credit,
    ) -> (Self, Handle<F::Output, O>)
    where
        F::Output: Send + 'static,
    {
        let storage = Arc::new(Allocation {
            body: Mutex::new(Some(future)),
            control: empty(),
        });
        (
            Self {
                runner: storage.clone(),
                reservation: Some(reservation),
            },
            Handle(Some(storage)),
        )
    }
    pub(in crate::runtime) fn reservation(&mut self) -> &mut Reservation {
        let Some(Credit::Legacy(reservation)) = &mut self.reservation else {
            unreachable!("legacy inbox")
        };
        reservation
    }
    pub(in crate::runtime) fn transfer(&mut self, replacement: Lease) {
        let Some(Credit::Atomic(lease) | Credit::Embedded(lease)) = &mut self.reservation else {
            unreachable!("atomic inbox")
        };
        drop(transfer_credit(lease, replacement));
    }
    pub(crate) fn poll(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        self.runner.step(Some(cx), &mut self.reservation)
    }
}
impl Drop for Inline {
    fn drop(&mut self) {
        if self.reservation.is_some() {
            let _ = self.runner.step(None, &mut self.reservation);
        }
    }
}

impl<F: Future + Send, O: Observer> Runner for Allocation<F, O>
where
    F::Output: Send,
{
    #[allow(unsafe_code)]
    fn step(&self, cx: Option<&mut Context<'_>>, reservation: &mut Option<Credit>) -> Poll<()> {
        if reservation.is_none() {
            return Poll::Ready(());
        }
        let cx = cx.filter(|context| begin(&self.control, context));
        let mut body = match self.body.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => unreachable!("unique worker"),
        };
        // SAFETY: private Allocation is constructed in Arc before projection.
        // No handle exposes its allocation, unwraps it, moves the body, or
        // lets an unpinned reference escape. Every subsequent access through
        // this sole projection uses as_pin_mut or in-place Pin::set. Dropping
        // the final Arc would also destroy a remaining payload in place.
        let mut pinned = unsafe { Pin::new_unchecked(&mut *body) };
        let result = match cx {
            None => Some(Err(Cancelled)),
            Some(cx) => {
                let future = pinned.as_mut().as_pin_mut().expect("live worker");
                match isolated(|| future.poll(cx)) {
                    Ok(Poll::Pending) => None,
                    Ok(Poll::Ready(value)) => Some(Ok(value)),
                    Err(_) => Some(Err(Cancelled)),
                }
            }
        };
        // Pin::set drops the payload in place, including on cancellation.
        // With no way to poll again, even a panicking destructor must not
        // cause a second poll or prevent release of the admission credit.
        let Some((credit, result)) = settle_inline(reservation, result) else {
            return Poll::Pending;
        };
        let clean = destroy(pinned);
        drop(body);
        drop(credit);
        let (result, rejected) = after_cleanup(result, Err(Cancelled), clean);
        resolve(&self.control, result);
        discard(rejected);
        Poll::Ready(())
    }
}
