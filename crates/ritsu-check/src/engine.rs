//! Threads from the standard library, Loom or Shuttle.

pub(crate) trait Engine: 'static {
    type Thread: Send + 'static;
    type Handle;
    fn spawn(run: Box<dyn FnOnce() + Send>) -> Self::Handle;
    fn join(handle: Self::Handle);
    fn current() -> Self::Thread;
    fn park();
    fn unpark(thread: Self::Thread);
}

macro_rules! engine {
    ($name:ident, $library:ident) => {
        pub(crate) struct $name;
        impl Engine for $name {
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
        }
    };
}
engine!(Threads, std);
engine!(Loom, loom);
engine!(Shuttle, shuttle);
