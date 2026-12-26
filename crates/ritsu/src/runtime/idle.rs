// A worker announces it will scan one last time before parking. A
// publisher fences after making work visible, then checks the marker.
// Two store/load fences forbid both sides missing the other's publication.
#[derive(Default)]
struct Idle(AtomicU8);
include!("idle_steps.rs");
macro_rules! idle_items { ($($i:item)*) => { $($i)* }; }
idle_steps!(idle_items);
impl Idle {
    fn arm(&self, available: bool) {
        self.0.store(registration(available), Ordering::Release);
        fence(Ordering::SeqCst);
    }
    fn leave(&self) {
        self.0.store(ACTIVE, Ordering::Release);
    }
    // Call on the worker after user code ran between arming and parking. The
    // park token belongs to the thread, so that code may have consumed a
    // signal. The marker is already ACTIVE then, and nobody signals again.
    fn restore_token() {
        thread::current().unpark();
    }
    fn published() {
        fence(Ordering::SeqCst);
    }
    fn should_signal(&self, thief: bool) -> bool {
        let seen = self.0.load(Ordering::Acquire);
        if !interested(seen, thief) {
            return false;
        }
        if thief {
            self.0
                .compare_exchange(AVAILABLE, ACTIVE, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        } else {
            self.0.swap(ACTIVE, Ordering::AcqRel) != ACTIVE
        }
    }
}
