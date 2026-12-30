//! Model the ready-lock cut and one sticky kernel token. A nonblocking
//! look can consume a token only before the owner rechecks the FIFO.
use loom::{
    sync::{Arc, Condvar, Mutex},
    thread,
};

#[test]
fn publish_before_during_or_after_park() {
    loom::model(|| {
        let ready = Arc::new(Mutex::new((false, false)));
        let bell = Arc::new((Mutex::new(false), Condvar::new()));
        let publisher = {
            let ready = ready.clone();
            let bell = bell.clone();
            thread::spawn(move || {
                let parked = {
                    let mut state = ready.lock().unwrap();
                    state.0 = true;
                    state.1
                };
                if parked {
                    *bell.0.lock().unwrap() = true;
                    bell.1.notify_one();
                }
            })
        };
        *bell.0.lock().unwrap() = false;
        let sleep = {
            let mut state = ready.lock().unwrap();
            state.1 = !state.0;
            state.1
        };
        if sleep {
            let mut token = bell.0.lock().unwrap();
            while !*token {
                token = bell.1.wait(token).unwrap();
            }
            *token = false;
        }
        publisher.join().unwrap();
        assert!(ready.lock().unwrap().0);
    });
}
