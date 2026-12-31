//! Exhaust all prefixes after one ready output: optional buffer drop, peer
//! registration and one send. No concurrent polls. Rebuild futures per path.
use ritsu::{
    channel,
    stream::{self, Stream},
    LocalExecutor,
};
use stateright::{Checker, Model, Property};
use std::{
    future::{poll_fn, ready, Future},
    num::NonZeroUsize,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc,
    },
    task::{Context, Wake},
};

struct Notice(AtomicBool);
impl Wake for Notice {
    fn wake(self: Arc<Self>) {
        self.0.store(true, SeqCst);
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
enum Action {
    Register,
    Drop,
    Send,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct State {
    ordered: bool,
    capacity: NonZeroUsize,
    path: Vec<Action>,
}

struct Place {
    skip_release: bool,
}

impl Place {
    fn served(&self, s: &State) -> bool {
        if !s.path.contains(&Action::Send) {
            return true;
        }
        let (tx, rx) = channel::unbounded();
        tx.try_send(ready(1)).unwrap();
        let source = stream::from_receiver(rx.clone());
        let mut buffer: Pin<Box<dyn Stream<Item = i32>>> = if s.ordered {
            Box::pin(source.buffered(s.capacity))
        } else {
            Box::pin(source.buffer_unordered(s.capacity))
        };
        let executor = LocalExecutor::new();
        // ddb2b526: raw poll without Next's release after a ready element.
        let value = if self.skip_release {
            executor.run_until(poll_fn(|cx| buffer.as_mut().poll_next(cx)))
        } else {
            executor.run_until(buffer.next())
        };
        assert_eq!(value, Some(1));
        let mut buffer = Some(buffer);
        let mut peer = std::pin::pin!(rx.recv());
        let notice = Arc::new(Notice(AtomicBool::new(false)));
        let wake = notice.clone().into();
        let mut cx = Context::from_waker(&wake);
        for op in &s.path {
            match op {
                Action::Drop => drop(buffer.take()),
                Action::Register => assert!(peer.as_mut().poll(&mut cx).is_pending()),
                Action::Send => tx.try_send(ready(2)).unwrap(),
            }
        }
        if !notice.0.load(SeqCst) {
            return false;
        }
        match peer.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Ok(value)) => value.into_inner() == 2,
            _ => false,
        }
    }
}

impl Model for Place {
    type State = State;
    type Action = Action;
    fn init_states(&self) -> Vec<State> {
        [true, false]
            .into_iter()
            .flat_map(|ordered| {
                (1..=3).map(move |n| State {
                    ordered,
                    capacity: NonZeroUsize::new(n).unwrap(),
                    path: vec![],
                })
            })
            .collect()
    }
    fn actions(&self, s: &State, out: &mut Vec<Action>) {
        if s.path.contains(&Action::Send) {
            return;
        }
        if !s.path.contains(&Action::Drop) {
            out.push(Action::Drop);
        }
        out.push(if s.path.contains(&Action::Register) {
            Action::Send
        } else {
            Action::Register
        });
    }
    fn next_state(&self, s: &State, a: Action) -> Option<State> {
        let mut next = s.clone();
        next.path.push(a);
        Some(next)
    }
    fn properties(&self) -> Vec<Property<Self>> {
        vec![Property::always("peer served", Self::served)]
    }
}

fn main() {
    for skip_release in [false, true] {
        let checked = Place { skip_release }.checker().spawn_bfs().join();
        if skip_release {
            checked.assert_any_discovery("peer served");
        } else {
            checked.assert_properties();
        }
        println!(
            "Stateright: {} states, omitted release rejected={skip_release}",
            checked.unique_state_count()
        );
    }
}
