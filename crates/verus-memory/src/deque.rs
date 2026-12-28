use super::storage::remove;

// No allocated vector can have this index for a nonzero-sized Link.
const END: usize = usize::MAX;
include!("admission_steps.rs");
include!("admission_links.rs");

impl<T> Default for AdmissionDeque<T> {
    fn default() -> Self {
        Self::with_capacity(0)
    }
}

#[test]
fn admission_storage_reuses_holes_before_growing() {
    let mut queue = AdmissionDeque::with_capacity(7);
    let base = queue.cells.as_ptr();
    let capacity = queue.cells.capacity();
    for mask in 0u8..128 {
        for id in 0..7 {
            queue.push_back(id, mask & (1 << id) != 0);
        }
        for id in (0..7).rev() {
            if mask & (1 << id) != 0 {
                assert_eq!(queue.steal(), Some(id));
            }
        }
        assert_eq!(queue.steal(), None);
        while queue.len() < 7 {
            queue.push_back(7, true);
        }
        assert_eq!(queue.cells.len(), 7);
        assert_eq!(queue.cells.capacity(), capacity);
        assert_eq!(queue.cells.as_ptr(), base);
        while queue.pop_front().is_some() {}
        assert!(queue.is_empty());
    }
}

#[test]
fn refilled_link_discards_stale_mobility_with_the_old_box_still_live() {
    for pinned in [false, true] {
        let mut queue = AdmissionDeque::with_capacity(3);
        queue.push_back(Box::new(1u8), true);
        queue.push_back(Box::new(2), false);
        queue.push_back(Box::new(3), true);
        let id = queue.head;
        let original = queue.pop_front().unwrap();
        assert_eq!(queue.free, id);
        queue.push_back(Box::new(1), !pinned);
        assert_eq!(queue.tail, id);
        assert_eq!(queue.cells.len(), 3);
        let replacement = if pinned {
            assert_eq!(queue.steal().as_deref(), Some(&3));
            assert!(queue.steal().is_none());
            assert_eq!(queue.pop_front().as_deref(), Some(&2));
            queue.pop_front().unwrap()
        } else {
            let latest = queue.steal().unwrap();
            assert_eq!(queue.steal().as_deref(), Some(&3));
            assert!(queue.steal().is_none());
            assert_eq!(queue.pop_front().as_deref(), Some(&2));
            latest
        };
        assert_eq!(original, replacement);
        assert!(!std::ptr::eq(original.as_ref(), replacement.as_ref()));
        assert!(queue.is_empty());
    }
}
