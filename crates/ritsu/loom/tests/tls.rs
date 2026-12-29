//! Sender polls are serialized. The operation can wake outside that lock.
use loom::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::{
    sync::Arc,
    task::{Wake, Waker},
};

#[path = "../../../ritsu-tls/src/stream/wakers.rs"]
mod wakers;
use wakers::{Side, Wakers};

#[path = "../../../ritsu-tls/src/stream/loan.rs"]
mod loan;
use loan::{Home, Loan, Turn};
use std::{
    future::Future,
    pin::pin,
    task::{Context, Poll},
};

fn home() -> Arc<Mutex<Home<usize>>> {
    Arc::new(Mutex::new(Home {
        stream: None,
        next: None,
        waiting: [None, None],
        holder: None,
        reads: 0,
        paused: None,
    }))
}

#[test]
fn returning_a_loan_races_the_waiting_half() {
    loom::model(|| {
        let home = home();
        let writer = Arc::new(Signal::default());
        let reader = Arc::new(Signal::default());
        let waker = Waker::from(reader.clone());
        let mut cx = Context::from_waker(&waker);
        let turn = Turn {
            home: &home,
            side: 0,
        };
        let release = {
            let home = home.clone();
            let writer = writer.clone();
            loom::thread::spawn(move || {
                let loan = Loan {
                    home: &home,
                    side: 1,
                    stream: Some(7),
                };
                let waker = Waker::from(writer);
                let wanted = pin!(Loan::wanted(&home, 1)).poll(&mut Context::from_waker(&waker));
                drop(loan);
                wanted
            })
        };
        let first = turn.poll(&mut cx);
        let wanted = release.join().unwrap();
        if first.is_pending() {
            assert!(wanted.is_ready() || writer.0.load(Ordering::Acquire));
            assert!(reader.0.load(Ordering::Acquire));
            assert_eq!(turn.poll(&mut cx), Poll::Ready(7));
        } else {
            assert_eq!(first, Poll::Ready(7));
        }
    });
}

#[test]
fn cancelled_nomination_passes_the_loan_back() {
    loom::model(|| {
        let home = home();
        let reader = Turn {
            home: &home,
            side: 0,
        };
        assert!(reader
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        drop(Loan {
            home: &home,
            side: 1,
            stream: Some(7),
        });
        let writer = Arc::new(Signal::default());
        let waker = Waker::from(writer.clone());
        let mut cx = Context::from_waker(&waker);
        let turn = Turn {
            home: &home,
            side: 1,
        };
        assert!(turn.poll(&mut cx).is_pending());
        drop(reader);
        assert!(writer.0.load(Ordering::Acquire));
        assert_eq!(turn.poll(&mut cx), Poll::Ready(7));
    });
}

#[test]
fn paused_writer_observes_completed_read() {
    loom::model(|| {
        let home = home();
        let signal = Arc::new(Signal::default());
        let waker = Waker::from(signal.clone());
        let complete = {
            let home = home.clone();
            loom::thread::spawn(move || loan::read_done(&home))
        };
        let ready = pin!(loan::next_read(&home, 0)).poll(&mut Context::from_waker(&waker));
        complete.join().unwrap();
        assert!(ready.is_ready() || signal.0.load(Ordering::Acquire));
    });
}

#[derive(Default)]
struct Signal(AtomicBool);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}

fn race(register_first: bool) {
    loom::model(move || {
        let slots = Arc::new(Wakers::default());
        let writer = Arc::new(Signal::default());
        let reader = Arc::new(Signal::default());
        slots.register(Side::Write, &Waker::from(writer.clone()));
        let ready = Arc::new(Mutex::new(false));
        let notify = {
            let ready = ready.clone();
            let slots = slots.clone();
            loom::thread::spawn(move || {
                *ready.lock().unwrap() = true;
                slots.wake();
            })
        };
        let waker = Waker::from(reader.clone());
        if register_first {
            slots.register(Side::Read, &waker);
        }
        let complete = *ready.lock().unwrap();
        if complete {
            slots.finish(Side::Read);
        } else if !register_first {
            slots.register(Side::Read, &waker);
        }
        notify.join().unwrap();
        assert!(writer.0.load(Ordering::Acquire));
        if !complete {
            assert!(reader.0.load(Ordering::Acquire), "reader stranded");
            // A late registration can also clear the hint even when the
            // callback reached the reader. Isolate the missed callback control.
            if register_first {
                assert!(slots.is_woken());
            }
        }
    });
}

#[test]
fn both_halves_observe_a_send_wake() {
    race(true);
}

#[test]
#[should_panic(expected = "reader stranded")]
fn registering_after_poll_can_miss_the_wake() {
    race(false);
}

#[test]
fn completion_wakes_the_latest_other_half() {
    loom::model(|| {
        let slots = Wakers::default();
        let old = Arc::new(Signal::default());
        let current = Arc::new(Signal::default());
        slots.register(Side::Read, &Waker::from(old.clone()));
        slots.register(Side::Read, &Waker::from(current.clone()));
        slots.register(Side::Write, Waker::noop());
        slots.finish(Side::Write);
        assert!(current.0.load(Ordering::Acquire));
        assert!(!old.0.load(Ordering::Acquire));
    });
}
