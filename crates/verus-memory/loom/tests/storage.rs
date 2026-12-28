use loom::{sync, thread};
use sync::Arc;
#[allow(dead_code)]
#[path = "../../../verus-async/src/join.rs"]
mod join;
#[allow(dead_code)]
#[path = "../../../verus-async/src/remote.rs"]
mod remote;
mod storage {
    include!("../../src/storage.rs");
}
use storage::Arena;
#[test]
fn arena_reuse() {
    let mut arena = Arena::new();
    assert!(arena.is_empty());
    let key = arena.insert(9);
    *arena.get_mut(key).unwrap() += 1;
    assert_eq!(arena.remove(key), Some(10));
    assert!(arena.get_mut(key).is_none());
    assert_eq!(storage::physical(1, 1, 2), 0);
}

mod admission {
    use super::{storage::remove, sync::Mutex, thread, Arc};

    const END: usize = usize::MAX;
    include!("../../src/admission_steps.rs");
    include!("../../src/admission_links.rs");

    #[test]
    fn stealing_around_a_reused_owner_hole_preserves_the_pin() {
        loom::model(|| {
            let mut entries = AdmissionDeque::with_capacity(3);
            entries.push_back(Box::new(1u8), true);
            entries.push_back(Box::new(2), false);
            entries.push_back(Box::new(3), true);
            let shared = Arc::new(Mutex::new(entries));
            let other = shared.clone();
            let thief = thread::spawn(move || other.lock().unwrap().steal().unwrap());
            let owner = shared.lock().unwrap().pop_front().unwrap();
            assert_eq!(*owner, 1);
            shared.lock().unwrap().push_back(Box::new(4), true);
            let stolen = thief.join().unwrap();
            let mut queue = shared.lock().unwrap();
            assert_eq!(queue.len(), 2);
            let last = queue.steal().unwrap();
            assert!(matches!((*stolen, *last), (3, 4) | (4, 3)));
            assert!(queue.steal().is_none());
            assert_eq!(queue.pop_front().as_deref(), Some(&2));
            assert!(queue.is_empty());
        });
    }

    use super::remote::transfer_live;

    #[test]
    fn pinned_destination_races_transfer_under_paired_locks() {
        loom::model(|| {
            let mut entries = AdmissionDeque::with_capacity(2);
            entries.push_back(1u8, true);
            entries.push_back(2, false);
            let source = Arc::new(Mutex::new((entries, 2usize)));
            let destination = Arc::new(Mutex::new((AdmissionDeque::with_capacity(1), 0usize)));
            let first = source.clone();
            let second = destination.clone();
            let thief = thread::spawn(move || {
                let mut src = first.lock().unwrap();
                let mut dst = second.lock().unwrap();
                if !dst.0.is_empty() {
                    return None;
                }
                let item = src.0.steal().unwrap();
                transfer_live(&mut src.1, &mut dst.1);
                Some(item)
            });
            {
                let mut dst = destination.lock().unwrap();
                dst.0.push_back(3u8, false);
                dst.1 += 1;
            }
            let stolen = thief.join().unwrap();
            let mut src = source.lock().unwrap();
            let mut dst = destination.lock().unwrap();
            assert_eq!(src.1 + dst.1, 3);
            assert_eq!(src.1, src.0.len());
            assert_eq!(dst.1, dst.0.len() + usize::from(stolen.is_some()));
            assert_eq!(stolen.or_else(|| src.0.steal()), Some(1));
            assert_eq!(src.0.pop_front(), Some(2));
            assert!(src.0.is_empty());
            assert_eq!(dst.0.pop_front(), Some(3));
            assert!(dst.0.is_empty());
        });
    }
}
