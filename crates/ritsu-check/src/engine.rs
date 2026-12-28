//! Threads from the standard library, Loom or Shuttle.

pub(crate) trait Engine: 'static {
    // Reads can be older than the clock of the history suggests.
    const WEAK: bool;
    type Thread: Send + 'static;
    type Handle;
    fn spawn(run: Box<dyn FnOnce() + Send>) -> Self::Handle;
    fn join(handle: Self::Handle);
    fn current() -> Self::Thread;
    fn park();
    fn unpark(thread: Self::Thread);
    fn pause();
}

macro_rules! engine {
    ($name:ident, $library:ident, $weak:literal) => {
        pub(crate) struct $name;
        impl Engine for $name {
            const WEAK: bool = $weak;
            type Thread = $library::thread::Thread;
            type Handle = $library::thread::JoinHandle<()>;
            fn spawn(run: Box<dyn FnOnce() + Send>) -> Self::Handle {
                $library::thread::spawn(run)
            }
            fn join(handle: Self::Handle) {
                handle.join().expect("a worker panicked");
            }
            fn current() -> Self::Thread {
                $library::thread::current()
            }
            fn park() {
                $library::thread::park();
            }
            fn unpark(thread: Self::Thread) {
                thread.unpark();
            }
            fn pause() {
                $library::thread::yield_now();
            }
        }
    };
}
engine!(Threads, std, false);
engine!(Loom, loom, true);
engine!(Shuttle, shuttle, false);
