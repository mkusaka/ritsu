#![cfg(target_has_atomic = "64")]
use std::collections::VecDeque;
use verus_memory::tickets::{channel, RecvError, SendError, CAPACITY};

#[test]
fn all_tickets_match_bounded_fifo_through_reuse() {
    let (tx, mut rx) = channel();
    let mut model = VecDeque::new();
    for i in 0..=u8::MAX {
        assert_eq!(tx.try_send(i), Ok(()));
        assert_eq!(rx.try_recv(), Ok(i));
    }
    let mut seed = 37u64;
    for _ in 0..100_000 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        if seed >> 63 == 0 {
            let x = (seed >> 32) as u8;
            let outcome = if model.len() == CAPACITY {
                Err(SendError::Full(x))
            } else {
                model.push_back(x);
                Ok(())
            };
            assert_eq!(tx.try_send(x), outcome);
        } else {
            assert_eq!(rx.try_recv(), model.pop_front().ok_or(RecvError::Empty));
        }
    }
    assert!(tx.close());
    assert!(!tx.close());
    assert_eq!(tx.try_send(42), Err(SendError::Closed(42)));
    for x in model {
        assert_eq!(rx.try_recv(), Ok(x));
    }
    assert_eq!(rx.try_recv(), Err(RecvError::Closed));
}

#[test]
fn saturated_close_drains_in_order() {
    let (tx, mut rx) = channel();
    for x in 0..CAPACITY {
        tx.try_send(x as u8).unwrap();
    }
    assert_eq!(tx.try_send(9), Err(SendError::Full(9)));
    assert!(tx.close());
    assert_eq!(tx.try_send(9), Err(SendError::Closed(9)));
    for x in 0..CAPACITY {
        assert_eq!(rx.try_recv(), Ok(x as u8));
    }
    assert_eq!(rx.try_recv(), Err(RecvError::Closed));
    let (tx, rx) = channel();
    drop(rx);
    assert_eq!(tx.try_send(8), Err(SendError::Closed(8)));
}

#[test]
fn each_producer_preserves_order() {
    let (tx, mut rx) = channel();
    let mut progress = [0; 8];
    std::thread::scope(|scope| {
        for producer in 0..8 {
            let tx = tx.clone();
            scope.spawn(move || {
                for i in 0..2048 {
                    let ticket = producer * 32 + (i % 32) as u8;
                    while let Err(e) = tx.try_send(ticket) {
                        assert_eq!(e, SendError::Full(ticket));
                        std::thread::yield_now();
                    }
                }
            });
        }
        for _ in 0..8 * 2048 {
            let ticket = loop {
                match rx.try_recv() {
                    Ok(x) => break x,
                    Err(RecvError::Empty) => std::thread::yield_now(),
                    Err(RecvError::Closed) => panic!("closed early"),
                }
            };
            let next = &mut progress[(ticket / 32) as usize];
            assert_eq!(ticket % 32, (*next % 32) as u8);
            *next += 1;
        }
    });
    assert_eq!(progress, [2048; 8]);
    assert_eq!(rx.try_recv(), Err(RecvError::Empty));
}

#[test]
fn inline_words_hold_all_byte_values_and_close_independently() {
    use verus_memory::tickets::Word;
    let lanes: [Word; 8] = std::array::from_fn(|_| Word::new());
    for start in (0u16..256).step_by(8) {
        for (i, lane) in lanes.iter().enumerate() {
            lane.try_send((start + i as u16) as u8).unwrap();
        }
        for (i, lane) in lanes.iter().enumerate() {
            assert_eq!(lane.try_recv(), Ok((start + i as u16) as u8));
        }
    }
    for (i, lane) in lanes.iter().enumerate() {
        lane.try_send(i as u8).unwrap();
        assert!(lane.close());
        assert_eq!(lane.try_recv(), Ok(i as u8));
        assert!(lane.try_recv().is_err());
    }
}
