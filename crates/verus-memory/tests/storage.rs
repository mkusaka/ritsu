use std::collections::VecDeque;
use verus_memory::Arena;

#[test]
fn stale_and_foreign_keys_never_alias() {
    let mut a = Arena::new();
    let mut b = Arena::new();
    let old = a.insert(String::from("first"));
    let foreign = b.insert(23);
    assert!(a.get(foreign).is_none());
    assert_eq!(a.remove(old).unwrap(), "first");
    let key = a.insert(String::from("second"));
    assert!(a.get_mut(old).is_none());
    assert!(a.remove(old).is_none());
    assert_eq!(a.get(key).unwrap(), "second");
}

#[test]
fn admission_matches_oldest_local_and_newest_movable_across_recycling() {
    use verus_memory::AdmissionDeque;
    let mut pool = AdmissionDeque::default();
    let mut reference = VecDeque::new();
    let mut seed = 2027u32;
    for id in 0..if cfg!(miri) { 256 } else { 100_000 } {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        match seed >> 29 {
            0..=3 if reference.len() < 64 => {
                let movable = seed & 32 != 0;
                pool.push_back(id, movable);
                reference.push_back((id, movable));
            }
            4..=5 => {
                let expected = reference
                    .iter()
                    .rposition(|&(_, m)| m)
                    .and_then(|i| reference.remove(i));
                assert_eq!(pool.steal(), expected.map(|(v, _)| v));
            }
            _ => assert_eq!(pool.pop_front(), reference.pop_front().map(|(v, _)| v)),
        }
        assert_eq!(pool.len(), reference.len());
        assert_eq!(pool.is_empty(), reference.is_empty());
    }
    while let Some((expected, _)) = reference.pop_front() {
        assert_eq!(pool.pop_front(), Some(expected));
    }
    assert!(pool.steal().is_none());
}

#[test]
fn arena_values_skip_holes_and_follow_reused_slots() {
    let mut arena = Arena::new();
    assert_eq!(arena.values().count(), 0);
    let first = arena.insert(1);
    let second = arena.insert(2);
    let _third = arena.insert(3);
    assert_eq!(arena.remove(second), Some(2));
    assert!(arena.values().copied().eq([1, 3]));
    assert_eq!(arena.remove(first), Some(1));
    let _fourth = arena.insert(4);
    assert!(arena.values().copied().eq([4, 3]));
}

#[test]
fn arena_mutation_preserves_every_other_key_across_sparse_reuse() {
    for mask in 0u8..64 {
        let mut arena = Arena::new();
        let mut foreign = Arena::new();
        let mut keys: [_; 6] = std::array::from_fn(|i| arena.insert(i));
        let old = keys;
        let mut model = [0, 1, 2, 3, 4, 5];
        let mut gaps = Vec::new();
        for (i, key) in old.into_iter().enumerate() {
            let other = foreign.insert(i);
            assert!(arena.get_mut(other).is_none());
            assert!(arena.remove(other).is_none());
            if mask & (1 << i) != 0 {
                assert_eq!(arena.remove(key), Some(i));
                gaps.push(i);
            }
        }
        assert_eq!(arena.len(), keys.len() - gaps.len());
        assert_eq!(arena.is_empty(), mask == 63);
        while let Some(i) = gaps.pop() {
            model[i] += 10;
            keys[i] = arena.insert(model[i]);
            assert_ne!(keys[i], old[i]);
            assert!(arena.get_mut(old[i]).is_none());
            assert!(arena.remove(old[i]).is_none());
        }
        for (i, key) in keys.into_iter().enumerate() {
            *arena.get_mut(key).unwrap() += 100;
            model[i] += 100;
            for (index, current) in keys.into_iter().enumerate() {
                assert_eq!(arena.get(current), Some(&model[index]));
            }
            assert!(arena.values().copied().eq(model));
            assert_eq!(arena.len(), keys.len());
        }
    }
}
