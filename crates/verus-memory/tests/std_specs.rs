//! Differential checks for proofs/support/std_specs.rs, not proofs of std.
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

#[test]
fn a_poisoned_guard_is_not_a_successful_lock() {
    let shared = Mutex::new(0);
    let failure = std::panic::catch_unwind(|| {
        let mut guard = shared.lock().unwrap();
        *guard = 7;
        panic!("interrupt the update");
    });
    assert!(failure.is_err());
    let mut recovered = shared.lock().unwrap_err().into_inner();
    assert_eq!(*recovered, 7);
    *recovered = 9;
    shared.clear_poison();
    drop(recovered);
    assert_eq!(*shared.lock().unwrap(), 9);
}

#[test]
fn partial_drains_repair_both_ends_even_for_zero_sized_items() {
    let mut v = vec![(); 8];
    let mut q = VecDeque::from([(); 8]);
    let mut from_vec = v.drain(1..=6);
    let mut from_queue = q.drain(1..=6);
    for _ in 0..2 {
        assert_eq!(from_vec.next_back(), Some(()));
        assert_eq!(from_queue.next(), Some(()));
    }
    assert_eq!((from_vec.len(), from_queue.len()), (4, 4));
    drop((from_vec, from_queue));
    assert_eq!((v.len(), q.len()), (2, 2));
    v.extend(q.drain(..));
    assert_eq!((v.len(), q.len()), (4, 0));
}

#[test]
fn reservation_and_wrapped_rotation_preserve_the_sequence() {
    let mut q = VecDeque::with_capacity(8);
    q.rotate_left(0);
    q.extend(0u8..8);
    q.drain(..5);
    q.extend(8..13);
    for cut in 0..=q.len() {
        let mut bytes: Vec<_> = (5..13).collect();
        bytes.reserve_exact(65_536 - bytes.len());
        q.rotate_left(cut);
        assert!(q.iter().eq(bytes[cut..].iter().chain(&bytes[..cut])));
        q.rotate_right(cut);
    }
}

#[test]
fn a_full_word_wraps_and_a_failed_exchange_reports_the_observation() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let word = AtomicUsize::new(usize::MAX);
    assert_eq!(word.fetch_add(1, SeqCst), usize::MAX);
    assert_eq!(word.compare_exchange_weak(1, 2, SeqCst, SeqCst), Err(0));
    // With a matching operand both outcomes are legal, including spurious failure.
    match word.compare_exchange_weak(0, 2, SeqCst, SeqCst) {
        Ok(0) => assert_eq!(word.load(SeqCst), 2),
        Err(0) => assert_eq!(word.load(SeqCst), 0),
        other => panic!("unexpected observation: {other:?}"),
    }
}

#[test]
fn drain_extend_and_unlock() {
    let shared = Mutex::new(VecDeque::with_capacity(7));
    let mut model = Vec::new();
    let mut seed = 1859u32;
    for i in 0..4096 {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let mut queue = shared.lock().unwrap();
        assert!(queue.iter().eq(&model));
        assert!(shared.try_lock().is_err());
        queue.push_back(i);
        model.push(i);
        let a = seed as usize % (model.len() + 1);
        let b = a + (seed >> 8) as usize % (model.len() - a + 1);
        let mut moved = vec![-1];
        let mut expected = vec![-1];
        expected.extend_from_slice(&model[a..b]);
        model = [&model[..a], &model[b..]].concat();
        match seed % 3 {
            0 => {
                let drained: Vec<_> = queue.drain(a..b).collect();
                assert_eq!(drained, expected[1..]);
                queue.extend(drained);
                model.extend_from_slice(&expected[1..]);
            }
            1 => {
                moved.extend(queue.drain(a..b));
                assert_eq!(moved, expected);
                queue.extend(moved.drain(..));
                assert!(moved.is_empty());
                model.extend(expected);
            }
            _ => {
                let mut drain = queue.drain(a..b);
                assert_eq!(drain.len(), b - a);
                assert_eq!(drain.next(), expected.get(1).copied());
                assert_eq!(drain.len(), (b - a).saturating_sub(1));
            }
        }
        drop(queue);
        assert!(shared.try_lock().unwrap().iter().eq(&model));
    }
}

#[test]
fn least_binding_is_kept_or_removed() {
    let mut map = BTreeMap::new();
    let mut slots = [None; 64];
    let mut seed = 1u32;
    for i in 0..4096 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let k = (seed >> 26) as usize;
        if seed & 4 != 0 {
            map.insert(k as u64, i);
            slots[k] = Some(i);
        }
        let first = slots.iter().position(Option::is_some);
        let entry = map.first_entry();
        assert_eq!(entry.is_some(), first.is_some());
        if let Some(entry) = entry {
            let j = first.unwrap();
            assert_eq!(Some(*entry.get()), slots[j]);
            if seed & 8 != 0 {
                assert_eq!(entry.remove_entry(), (j as u64, slots[j].take().unwrap()));
            }
        }
        for (key, slot) in slots.iter().enumerate() {
            assert_eq!(map.get(&(key as u64)), slot.as_ref());
        }
    }
}
