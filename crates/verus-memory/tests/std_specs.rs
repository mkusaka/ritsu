//! Differential checks for proofs/support/std_specs.rs, not proofs of std.
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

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
