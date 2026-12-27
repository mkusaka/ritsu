//! Only released or aborted children may finish. Among eligible children the
//! scheduler chooses the order, so match each result by generation and value.
use proptest::prelude::*;
use ritsu::{
    channel::oneshot,
    runtime::{AbortHandle, JoinSet},
    time::timeout,
    Cancelled, LocalExecutor, Runtime,
};
use std::{
    future::Future,
    pin::pin,
    sync::{Arc, Mutex},
    task::{Context, Wake, Waker},
    time::Duration,
};
use verus_memory::Key;

struct Parent;
impl Wake for Parent {
    fn wake(self: Arc<Self>) {
        panic!("a dropped wait received a child notification");
    }
}

struct Capture(usize, Arc<Mutex<Vec<usize>>>);
impl Drop for Capture {
    fn drop(&mut self) {
        self.1.lock().unwrap().push(self.0);
    }
}

enum State {
    Held,
    Released,
    Aborted,
}

struct Member {
    id: usize,
    key: Key,
    abort: AbortHandle,
    trigger: Option<oneshot::Sender<()>>,
    state: State,
}

fn collect(
    ex: &LocalExecutor,
    set: &mut JoinSet<usize>,
    live: &mut Vec<Member>,
    stale: &mut Vec<(Key, AbortHandle)>,
) {
    let (key, result) = ex
        .run_until(timeout(Duration::from_secs(30), set.join_next()))
        .unwrap()
        .unwrap();
    let i = live.iter().position(|m| m.key == key).unwrap();
    let member = live.swap_remove(i);
    match member.state {
        State::Held => panic!("unreleased child finished"),
        State::Released => assert_eq!(result, Ok(member.id)),
        State::Aborted => assert_eq!(result, Err(Cancelled.into())),
    }
    assert!(set.abort_handle(key).is_none());
    stale.push((key, member.abort));
}

fn history(ops: Vec<(u8, usize, bool)>) {
    let runtime = Runtime::new(2, ops.len()).unwrap();
    let ex = LocalExecutor::new();
    let mut set = runtime.join_set();
    let mut live: Vec<Member> = Vec::new();
    let mut stale: Vec<(Key, AbortHandle)> = Vec::new();
    let drops = Arc::new(Mutex::new(Vec::new()));
    let mut spawned = Vec::new();
    for (id, (op, pick, compact)) in ops.into_iter().enumerate() {
        let i = pick % live.len().max(1);
        match op {
            0..=2 => {
                let (tx, rx) = oneshot::channel();
                let held = Capture(id, drops.clone());
                let key = set
                    .spawn(async move {
                        let _ = rx.await;
                        drop(held);
                        id
                    })
                    .unwrap();
                let abort = if compact {
                    set.compact_abort_handle(key).unwrap()
                } else {
                    set.abort_handle(key).unwrap()
                };
                assert!(live.iter().all(|m| m.key != key));
                assert!(stale.iter().all(|(old, _)| *old != key));
                spawned.push(id);
                live.push(Member {
                    id,
                    key,
                    abort,
                    trigger: Some(tx),
                    state: State::Held,
                });
            }
            3 if !live.is_empty() && matches!(live[i].state, State::Held) => {
                live[i].trigger.take().unwrap().send(()).unwrap();
                live[i].state = State::Released;
            }
            4 if !live.is_empty() && matches!(live[i].state, State::Held) => {
                // Keep the trigger until collection so closing it cannot race abort.
                live[i].abort.abort();
                live[i].state = State::Aborted;
            }
            5 if live.iter().all(|m| matches!(m.state, State::Held)) => {
                set.abort_all();
                for member in &mut live {
                    member.state = State::Aborted;
                }
            }
            6 if !stale.is_empty() => {
                let (key, old) = &stale[pick % stale.len()];
                old.abort();
                assert!(set.compact_abort_handle(*key).is_none());
            }
            _ if live.iter().any(|m| !matches!(m.state, State::Held)) => {
                collect(&ex, &mut set, &mut live, &mut stale);
            }
            _ => {
                let parent = Arc::new(Parent);
                {
                    let waker = Waker::from(parent.clone());
                    let mut wait = pin!(set.join_next());
                    let poll = wait.as_mut().poll(&mut Context::from_waker(&waker));
                    assert_eq!(poll.is_pending(), !live.is_empty());
                }
                assert_eq!(Arc::strong_count(&parent), 1);
            }
        }
        assert_eq!(set.len(), live.len());
        assert_eq!(set.is_empty(), live.is_empty());
    }
    drop(set);
    runtime.shutdown();
    let mut actual = drops.lock().unwrap();
    actual.sort_unstable();
    assert_eq!(*actual, spawned);
}

proptest! {
    #[test]
    fn generations_survive_abandoned_waits_abort_and_reuse(
        ops in prop::collection::vec((0u8..9, 0usize..80, any::<bool>()), 1..80),
    ) {
        history(ops);
    }
}
