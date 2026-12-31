//! Apart from marks.rs, which the Loom and Shuttle clients include as well: outside their
//! schedulers its atomics cannot be made.
use crate::marks::Marks;

#[test]
fn releasing_the_role_does_not_release_the_watcher() {
    let (marks, mut workers) = Marks::new(2);
    let [first, second] = &mut workers[..] else {
        unreachable!()
    };
    assert!(marks.try_role(first));
    assert!(!marks.try_role(second));
    assert!(marks.try_watch(second));
    assert_eq!(marks.waiter(), 1);
    marks.end_role(first);
    assert!(marks.is_watched(first));
    assert!(marks.try_role(second));
    assert_eq!(marks.waiter(), 2);
    marks.end_watch(second);
    assert!(!marks.is_watched(first));
    assert_eq!(marks.waiter(), 2);
    marks.end_role(second);
}
