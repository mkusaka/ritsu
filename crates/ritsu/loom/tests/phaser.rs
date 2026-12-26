use loom::{
    sync::{Arc, Mutex},
    thread,
};
include!("../../src/sync/phaser_steps.rs");
macro_rules! run {($($i:item)*)=>{$($i)*};}
phaser_steps!(run);

#[test]
fn arrival_racing_peer_departure_completes_exactly_once() {
    loom::model(|| {
        let mut registered = 0;
        assert!(enroll(0, &mut registered));
        assert!(enroll(0, &mut registered));
        let state = Arc::new(Mutex::new((0, registered, 0)));
        let peer = state.clone();
        let departing = thread::spawn(move || {
            let mut state = peer.lock().unwrap();
            let (phase, count, arrived) = &mut *state;
            phase_step(phase, count, arrived, &mut None, true)
        });
        let mut seat = None;
        let final_arrival = {
            let mut state = state.lock().unwrap();
            let (phase, count, arrived) = &mut *state;
            phase_step(phase, count, arrived, &mut seat, false)
        };
        assert_ne!(departing.join().unwrap(), final_arrival);
        assert_eq!(seat, Some(0));
        let mut state = state.lock().unwrap();
        let (phase, count, arrived) = &mut *state;
        assert!(!phase_step(phase, count, arrived, &mut seat, false));
        assert_eq!(*state, (1, 1, 0));
    });
}
#[test]
fn final_phase_terminates_without_wrap() {
    let mut phase = u64::MAX - 1;
    let mut parties = 1;
    let mut arrived = 0;
    let mut seat = None;
    assert!(phase_step(
        &mut phase,
        &mut parties,
        &mut arrived,
        &mut seat,
        false
    ));
    assert_eq!(phase, u64::MAX);
    assert!(!enroll(phase, &mut parties));
    assert!(!phase_step(
        &mut phase,
        &mut parties,
        &mut arrived,
        &mut seat,
        true
    ));
    assert_eq!((parties, arrived), (0, 0));
}
