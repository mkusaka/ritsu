//! Compare the production slot protocol with a set keyed by full CQE tags.
//! No kernel access or trusted callback is needed to generate the histories.
use super::{claim_active, data_tag, resolve_slot};
use proptest::prelude::*;
use std::collections::BTreeSet;

proptest! {
    #[test]
    fn receipts_preserve_live_credits(
        epoch in 1u64..u64::MAX / 256,
        live in prop::collection::vec(any::<bool>(), 0..=256),
        events in prop::collection::vec((any::<u8>(), 0u8..6, any::<i32>()), 1..96),
    ) {
        let mut model = BTreeSet::new();
        let mut batch = Vec::new();
        for (index, &present) in live.iter().enumerate() {
            let tag = data_tag(epoch, index).unwrap();
            prop_assert_eq!(tag, epoch * 256 + index as u64);
            if present {
                model.insert(tag);
            }
            batch.push(present.then_some(tag));
        }
        let mut left = model.len();
        let mut previous = u64::MAX;
        for (byte, kind, rc) in events {
            let index = usize::from(byte) % live.len().max(1);
            let tag = match kind {
                0 => u64::MAX,
                1 => (epoch - 1) * 256 + index as u64,
                2 => previous,
                3 => epoch * 256 + u64::from(byte),
                _ => epoch * 256 + index as u64,
            };
            previous = tag;
            let expected = model.remove(&tag).then_some(tag);
            let taken = claim_active(&mut batch, tag, |value| *value, &mut left);
            prop_assert_eq!(taken, expected);
            let status = usize::try_from(rc).map_err(|_| rc.saturating_abs());
            prop_assert_eq!(resolve_slot(taken, rc), expected.map(|value| (value, status)));
            prop_assert_eq!(left, model.len());
            for (i, slot) in batch.iter().enumerate() {
                let key = epoch * 256 + i as u64;
                prop_assert_eq!(*slot, model.get(&key).copied());
            }
        }
    }
}

proptest! {
    // Exercise both ends of the actual slot array. Reacquire each returned
    // loan immediately so duplicate completion would corrupt a new owner.
    #[test]
    fn disconnected_windows_recycle_only_witnessed_loans(
        windows in prop::collection::vec(
            (any::<bool>(), prop::collection::vec(0u8..10, 0..12)), 1..9),
    ) {
        use super::{active_window, outstanding, reap_window, Recovery};

        let (pool, mut batch, epoch) = super::tests::detached_boundary_pair();
        let first = epoch * 256;
        let last = first + 255;
        let mut live = BTreeSet::from([first, last]);
        let monitor = Recovery::default();
        let mut held = Vec::new();
        let mut left = live.len();
        for (round, (armed, raw)) in windows.into_iter().enumerate() {
            let events: Vec<_> = raw.into_iter().map(|kind| match kind {
                0 => (first, 0),
                1 => (last, 0),
                2 => (first, -5),
                3 => (last, -5),
                4 => (first - 256, 0),
                5 => (last - 256, 0),
                6 => (u64::MAX, 0),
                7 => (u64::MAX, -5),
                8 => (u64::MAX, 1),
                _ => (first + 1, 0),
            }).collect();
            let mut iter = events.iter().copied();
            let mut cut = 0;
            if round == 0 {
                let mut failed = false;
                for &(tag, _) in &events {
                    cut += 1;
                    if !live.remove(&tag) {
                        failed = true;
                        break;
                    }
                }
                let result = active_window(&mut batch, &mut iter, &mut left);
                prop_assert_eq!(result.is_err(), failed);
                prop_assert_eq!(left, live.len());
                prop_assert_eq!(iter.len(), events.len() - cut);
            }
            let mut drain = false;
            for &(tag, rc) in &events[cut..] {
                drain |= armed && tag == u64::MAX && rc == 0;
                live.remove(&tag);
            }
            let retired = if drain { live.len() } else { 0 };
            if drain {
                live.clear();
            }
            prop_assert_eq!(reap_window(&mut batch, armed, iter, &monitor), retired);
            prop_assert_eq!(outstanding(&batch), live.len());
            prop_assert_eq!(batch[0].is_some(), live.contains(&first));
            prop_assert_eq!(batch[255].is_some(), live.contains(&last));
            prop_assert_eq!(pool.available() + held.len() + live.len(), 2);
            while let Some(mut loan) = pool.try_acquire() {
                prop_assert!(loan.iter().all(|&byte| byte == 0));
                loan.fill(9);
                held.push(loan);
            }
            prop_assert!(held.iter().all(|loan| loan.iter().all(|&byte| byte == 9)));
        }
        let end = std::iter::once((u64::MAX, 0));
        prop_assert_eq!(reap_window(&mut batch, true, end, &monitor), live.len());
        drop(held);
        prop_assert_eq!(pool.available(), 2);
    }
}
