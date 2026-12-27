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
