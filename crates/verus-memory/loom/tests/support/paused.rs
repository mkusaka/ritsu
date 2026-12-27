// Inject only the pause. The inner cell performs the ordinary move
// and the outer transport drives admission, publication and rollback.
#[test]
fn close_interrupts_transport_push_after_placement() {
    use super::{thread, Arc};
    use loom::sync::{atomic::AtomicBool, mpsc, Mutex};

    struct Gate {
        placed: mpsc::Sender<()>,
        resume: Mutex<mpsc::Receiver<()>>,
    }

    struct Payload {
        gate: Arc<Gate>,
        on_drop: Option<Box<dyn FnOnce() + Send>>,
    }

    impl Drop for Payload {
        fn drop(&mut self) {
            if let Some(callback) = self.on_drop.take() {
                callback();
            }
        }
    }

    #[derive(Default)]
    struct Paused(PausedCell<Payload>);
    impl Transfer for Paused {
        type Value = Box<Payload>;

        fn place(&self, value: Self::Value) {
            let gate = value.gate.clone();
            self.0.place(value);
            gate.placed.send(()).unwrap();
            gate.resume.lock().unwrap().recv().unwrap();
        }

        fn remove(&self) -> Option<Self::Value> {
            self.0.remove()
        }
    }

    loom::model(|| {
        let queue = Arc::new(Transport::<Paused>::new());
        let (placed, ready) = mpsc::channel();
        let (wake, resume) = mpsc::channel();
        let observed = Arc::new(AtomicBool::new(false));
        let flag = observed.clone();
        let reentrant = queue.clone();
        let job = Box::new(Payload {
            gate: Arc::new(Gate {
                placed,
                resume: Mutex::new(resume),
            }),
            on_drop: Some(Box::new(move || {
                // Report outside Drop so a regression cannot double-panic.
                let returned = reentrant.free.load(Ordering::Acquire) == 255;
                let sealed = !reentrant.close() && reentrant.reserve().is_none();
                let empty = reentrant.fifo.try_pop().is_none();
                flag.store(returned && sealed && empty, Ordering::Release);
            })),
        });
        let address = std::ptr::from_ref(job.as_ref());
        let remote = queue.clone();
        let worker = thread::spawn(move || remote.push(job, true));
        ready.recv().unwrap();
        assert!(queue.fifo.is_empty());
        assert_eq!(queue.free.load(Ordering::Acquire), 126);
        assert!(queue.close());
        assert_eq!(queue.free.load(Ordering::Acquire), 254);
        wake.send(()).unwrap();
        let returned = worker.join().unwrap().unwrap_err();
        assert_eq!(address, std::ptr::from_ref(returned.as_ref()));
        assert!(!observed.load(Ordering::Acquire));
        drop(returned);
        assert!(observed.load(Ordering::Acquire));
        assert_eq!(queue.free.load(Ordering::Acquire), 255);
        assert!(queue.fifo.try_pop().is_none());
        assert!(queue.cells[0].0.remove().is_none());
    });
}
