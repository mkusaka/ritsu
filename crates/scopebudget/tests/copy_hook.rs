#![cfg(all(feature = "copy", scopebudget_copy_hook, not(miri)))]
use scopebudget::{assert_copy_budget, Level::Deny, Scope, Verdict};

#[test]
fn optimized_copy_and_arc_faults() {
    use std::{
        ffi::c_void,
        hint::black_box,
        panic::{catch_unwind, UnwindSafe},
        sync::Arc,
    };
    fn fail(work: impl FnOnce() + UnwindSafe, name: &str, metric: &str) {
        let error = catch_unwind(work).unwrap_err();
        let message = error.downcast_ref::<String>().unwrap();
        assert!(message.contains(&format!("{name}: Over")), "{message}");
        assert!(message.contains(metric), "{message}");
    }
    unsafe extern "C" {
        fn __wrap_memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    }
    assert_eq!(
        assert_copy_budget!(Scope::new("empty", Deny), 0, 0, { 42 }),
        (42, Verdict::Pass)
    );
    let source = black_box([42u8; 32]);
    let copy = || {
        let mut target = [0u8; 32];
        // SAFETY: arrays are distinct and both contain 32 bytes valid for the call.
        // Use the wrapper directly; the C control separately verifies link redirection.
        unsafe { __wrap_memcpy(target.as_mut_ptr().cast(), source.as_ptr().cast(), 32) };
        assert_eq!(black_box(&target), &source);
    };
    assert_copy_budget!(Scope::new("allowed copy", Deny), 32, 0, { copy() });
    fail(
        || {
            assert_copy_budget!(Scope::new("extra copy", Deny), 31, 0, { copy() });
        },
        "extra copy",
        "linked copy bytes: observed 32, limit 31",
    );
    let owner = Arc::new(9);
    fail(
        || {
            assert_copy_budget!(Scope::new("balanced clone", Deny), 0, 0, {
                drop(black_box(owner.clone()));
            });
        },
        "balanced clone",
        "Arc increments: observed 1, limit 0",
    );
    assert_eq!(Arc::strong_count(&owner), 1);
    assert!(
        catch_unwind(|| assert_copy_budget!(Scope::new("unwind", Deny), 0, 0, { panic!("user") }))
            .is_err()
    );
    assert_eq!(
        assert_copy_budget!(Scope::new("empty", Deny), 0, 0, { 42 }),
        (42, Verdict::Pass)
    );
}
