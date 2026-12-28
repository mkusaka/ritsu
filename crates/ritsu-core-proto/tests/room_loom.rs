//! An order of a room with a stock that the generated programs of room_check.rs do not reach.
#![cfg(not(miri))]
use loom::thread;
use ritsu_core_loom::room::Room;
use std::sync::Arc;

/// One unit is always free, but it moves: the other thread gives its own back at one part and takes
/// the one at the other part. Three moves keep it ahead of somebody who looks at both parts twice.
#[test]
fn a_unit_that_moves_while_somebody_looks_is_found() {
    let mut model = loom::model::Builder::new();
    model.preemption_bound = Some(6);
    model.check(|| {
        let room = Arc::new(Room::with_batch(2, 2, 2));
        assert!(room.try_take(2));
        room.give_back_at(1).run();
        let shared = room.clone();
        let taker = thread::spawn(move || assert!(shared.try_take_at(0), "there was always one"));
        for part in [0, 1, 0] {
            room.give_back_at(part).run();
            // The other thread can have it by now.
            if !room.try_take_at(1 - part) {
                break;
            }
        }
        taker.join().unwrap();
    });
}
