// Linux descriptor interests already have a shared owner. Listeners
// borrow that owner rather than acquiring another strong reference.
#[cfg(all(
    any(target_os = "linux", target_os = "macos"),
    not(feature = "inline-readiness")
))]
#[derive(Default)]
pub(crate) struct BorrowedEvent(Mutex<EventQueue>);

#[cfg(all(
    any(target_os = "linux", target_os = "macos"),
    not(feature = "inline-readiness")
))]
impl BorrowedEvent {
    pub(crate) fn retire(&self) {
        let (head, tail) = self.0.lock().unwrap().batch();
        for (_, waker) in head.into_iter().chain(tail) {
            retire_committed(waker);
        }
    }

    #[inline]
    pub(crate) fn listen(&self) -> impl Future<Output = ()> + '_ {
        Enrollment {
            ticket: EventQueue::subscribe(&self.0),
            queue: &self.0,
        }
    }
    pub(crate) fn notify_guarded(&self) {
        EventQueue::notify_guarded(&self.0);
    }
}
