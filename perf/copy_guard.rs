//! Standalone test fixture for the shared memory assertion protocol.
#[cfg(all(test, feature = "copy-guard"))]
#[path = "memory/mod.rs"]
mod memory;

#[cfg(all(test, feature = "copy-guard"))]
mod guard {
    use super::memory::{self, Level, Metric, Verdict};

    fn verdict(name: &str, level: Level, limit: usize, bytes: usize, clones: usize) -> Verdict {
        let limits = [
            Metric {
                unit: "linked copy bytes",
                observed: bytes,
                limit,
            },
            Metric {
                unit: "Arc increments",
                observed: clones,
                limit: 0,
            },
        ];
        let verdict = if limits
            .iter()
            .all(|metric| memory::compare(metric) == Verdict::Pass)
        {
            Verdict::Pass
        } else {
            Verdict::Over
        };
        memory::enforce(name, level, verdict, |out| {
            use std::fmt::Write;
            for metric in &limits {
                let _ = write!(out, "\n{metric}");
            }
        });
        verdict
    }

    #[test]
    fn both_limits_are_enforced() {
        for (bytes, clones, expected) in [
            (32, 0, Verdict::Pass),
            (33, 0, Verdict::Over),
            (0, 1, Verdict::Over),
        ] {
            assert_eq!(
                verdict("fixture", Level::Allow, 32, bytes, clones),
                expected
            );
        }
    }

    #[cfg(not(miri))]
    mod native {
        use super::{memory, verdict, Level, Verdict};

        unsafe extern "C" {
            fn ritsu_copy_guard_begin() -> std::ffi::c_int;
            fn ritsu_copy_guard_end(bytes: *mut usize, increments: *mut usize);
        }

        struct Window(bool);
        impl Window {
            fn finish(&mut self) -> (usize, usize) {
                let (mut bytes, mut increments) = (0, 0);
                // SAFETY: the pointers refer to distinct writable usize values, the window
                // started on this thread, and the same diagnostic object supplies both calls.
                unsafe { ritsu_copy_guard_end(&mut bytes, &mut increments) };
                self.0 = false;
                (bytes, increments)
            }
        }
        impl Drop for Window {
            fn drop(&mut self) {
                if self.0 {
                    self.finish();
                }
            }
        }

        pub(crate) fn check<T>(
            name: &str,
            level: Level,
            limit: usize,
            work: impl FnOnce() -> T,
        ) -> (T, Verdict) {
            // Enter the shared measurement window before arming the copy/refcount counters.
            let (result, (bytes, clones)) = memory::heap::Scope::new().enter(|| {
                // SAFETY: this starts only this thread's counters, with no borrowed storage.
                let started = unsafe { ritsu_copy_guard_begin() } != 0;
                assert!(started, "nested copy guard windows are unsupported");
                let mut window = Window(true);
                let result = work();
                (result, window.finish())
            });
            (result, verdict(name, level, limit, bytes, clones))
        }
    }

    #[cfg(not(miri))]
    pub(crate) use native::check;
}

#[cfg(all(test, feature = "copy-guard", not(miri)))]
macro_rules! assert_copy_budget {
    ($name:expr, $bytes:expr, $work:block) => {
        guard::check($name, memory::Level::Deny, $bytes, || $work).0
    };
}

#[inline(never)]
fn operation(n: u64) -> u64 {
    let work = || std::hint::black_box(n).wrapping_add(1);
    #[cfg(all(test, feature = "copy-guard", not(miri)))]
    let result = assert_copy_budget!("release fixture", 0, { work() });
    #[cfg(not(all(test, feature = "copy-guard", not(miri))))]
    let result = work();
    result
}

fn main() {
    assert_eq!(operation(41), 42);
}

#[cfg(all(test, feature = "copy-guard", not(miri)))]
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
        #[cfg_attr(target_os = "macos", link_name = "__wrap_memcpy")]
        fn memcpy(dst: *mut c_void, src: *const c_void, n: usize) -> *mut c_void;
    }
    main();
    let source = black_box([42u8; 32]);
    let copy = || {
        let mut target = [0u8; 32];
        let hook = black_box(memcpy);
        // SAFETY: arrays are distinct and both contain 32 bytes valid for the call.
        unsafe { hook(target.as_mut_ptr().cast(), source.as_ptr().cast(), 32) };
        assert_eq!(black_box(&target), &source);
    };
    assert_copy_budget!("allowed copy", 32, { copy() });
    fail(
        || assert_copy_budget!("extra copy", 31, { copy() }),
        "extra copy",
        "linked copy bytes: observed 32, limit 31",
    );
    let owner = Arc::new(9);
    fail(
        || {
            assert_copy_budget!("balanced clone", 0, {
                drop(black_box(owner.clone()));
            })
        },
        "balanced clone",
        "Arc increments: observed 1, limit 0",
    );
    assert_eq!(Arc::strong_count(&owner), 1);
    assert!(catch_unwind(|| assert_copy_budget!("unwind", 0, { panic!("user") })).is_err());
    main();
}
