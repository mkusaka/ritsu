use std::{collections::BTreeMap, num::NonZeroUsize};
use verus_memory::TimingWheel;

#[test]
fn horizon_is_inclusive_and_never_wraps() {
    let mut wheel = TimingWheel::new(u64::MAX - 2, NonZeroUsize::MIN);
    assert_eq!(wheel.insert(u64::MAX, 10), Err(10));
    assert_eq!(wheel.insert(u64::MAX - 2, 11), Err(11));
    let expired = wheel.insert(u64::MAX - 1, 12).unwrap();
    assert!(wheel.advance(1).is_empty());
    assert_eq!(wheel.advance(u64::MAX - 1), [12]);
    wheel.insert(u64::MAX, 13).unwrap();
    assert_eq!(wheel.cancel(expired), None);
    assert_eq!(wheel.advance(u64::MAX), [13]);
    assert_eq!(wheel.insert(0, 15), Err(15));
    assert_eq!(wheel.insert(u64::MAX, 14), Err(14));
}

#[test]
fn unlink_both_ends_and_middle() {
    let size = NonZeroUsize::new(7).unwrap();
    let mut wheel = TimingWheel::new(0, size);
    let mut other = TimingWheel::new(0, size);
    let keys = [1, 2, 3, 4, 5].map(|i| wheel.insert(7, i).unwrap());
    assert_eq!(wheel.cancel(other.insert(7, 1).unwrap()), None);
    for i in [2, 0, 4] {
        assert_eq!(wheel.cancel(keys[i]), Some(i + 1));
        assert_eq!(wheel.cancel(keys[i]), None);
    }
    wheel.insert(6, 8).unwrap();
    assert_eq!(wheel.advance(u64::MAX), [8, 2, 4]);
    assert!(wheel.is_empty());
}

#[test]
fn differential_against_ordered_deadlines() {
    for width in [1, 7, 64, 65, 193] {
        let mut wheel = TimingWheel::new(0, NonZeroUsize::new(width).unwrap());
        let mut oracle = BTreeMap::new();
        let mut handles = Vec::new();
        let mut now = 0;
        let mut seed = 13u64;
        for i in 0..if cfg!(miri) { 120 } else { 25000 } {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            let bits = seed >> 8;
            match seed >> 60 {
                0..=2 => {
                    now += bits % (width as u64 + 2);
                    let rest = oracle.split_off(&(now + 1, 0));
                    assert_eq!(wheel.advance(now), oracle.into_values().collect::<Vec<_>>());
                    oracle = rest;
                    assert_eq!(wheel.now(), now);
                }
                3..=5 if !handles.is_empty() => {
                    let (key, stamp) = handles.swap_remove(bits as usize % handles.len());
                    assert_eq!(wheel.cancel(key), oracle.remove(&stamp));
                }
                _ => {
                    let t = now + bits % (width as u64 + 2);
                    let result = wheel.insert(t, i);
                    if t > now && t - now <= width as u64 {
                        handles.push((result.unwrap(), (t, i)));
                        oracle.insert((t, i), i);
                    } else {
                        assert_eq!(result, Err(i));
                    }
                }
            }
            assert_eq!(wheel.len(), oracle.len());
        }
        assert_eq!(
            wheel.advance(u64::MAX),
            oracle.into_values().collect::<Vec<_>>()
        );
    }
}
