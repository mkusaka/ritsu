use scopebudget::{assert_wakes, Level::Allow, Scope, Verdict::*};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[test]
fn observes_the_window_not_the_counter_total() {
    let scope = Scope::new("observer", Allow);
    let wakes = AtomicUsize::new(9);
    assert_eq!(assert_wakes!(scope, &wakes, 0, { 42 }), (42, Pass));
    assert_eq!(
        assert_wakes!(scope, &wakes, 0, { wakes.fetch_add(1, Relaxed) }).1,
        Over
    );
    assert_eq!(
        assert_wakes!(scope, &wakes, 0, { wakes.store(0, Relaxed) }).1,
        Inconclusive
    );
}
