use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::VecDeque;
#[allow(dead_code)]
#[path = "../../src/channel_steps.rs"]
mod channel_steps;
use channel_steps::{commit, consume, seal, TrySendError};
include!("../../src/channel/actor_steps.rs");
#[path = "../../../verus-memory/src/transitions.rs"]
mod transitions;
use transitions::*;
macro_rules! run { ($($i:item)*)=>{$($i)*}; }
actor_steps!(run);

#[test]
fn accepted_call_racing_cancellation_has_one_response_owner() {
    loom::model(|| {
        let slot = Arc::new(Mutex::new(Slot::Empty));
        let mut q = VecDeque::new();
        let result = commit(&mut q, false, 1, (1, Some(slot.clone()))).map_err(|err| match err {
            TrySendError::Closed(item) | TrySendError::Full(item) => item,
        });
        let receipt = admitted(result, slot).unwrap();
        let mut closed = false;
        assert!(seal(&mut closed));
        let actor = thread::spawn(move || {
            let (message, port) = consume(&mut q, closed).unwrap();
            let port = port.unwrap();
            let result = publish(&mut port.lock().unwrap(), message + 1);
            result
        });
        let mut state = receipt.lock().unwrap();
        let retired = close(&mut state);
        assert_eq!(take(&mut state), Err(TryTakeError::Closed));
        drop(state);
        match actor.join().unwrap() {
            Ok(()) => assert!(matches!(retired, Slot::Full(2))),
            Err(2) => assert!(matches!(retired, Slot::Empty)),
            _ => unreachable!(),
        }
    });
}
