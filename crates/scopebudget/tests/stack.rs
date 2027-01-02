use scopebudget::{assert_stack, stack, Level::Warn, Scope, Verdict::*};
use std::hint::black_box;

#[inline(never)]
fn cold(visit: bool) {
    if visit {
        cold_array();
    }
}

#[cold]
#[inline(never)]
fn cold_array() {
    let mut bytes = [0x39u8; 8192];
    black_box(&mut bytes);
}

#[inline(never)]
fn recurse(n: usize) {
    let mut bytes = [0x36u8; 1024];
    black_box(&mut bytes);
    if n > 0 {
        recurse(n - 1);
    }
    black_box(&bytes);
}

#[test]
fn stack_controls() {
    let probe = |name, limit, f: fn()| assert_stack!(Scope::new(name, Warn), limit, { f() }).1;
    if stack::NATIVE {
        assert_eq!(
            probe("cold branch not entered", 4096, || cold(black_box(false))),
            Pass
        );
        assert_eq!(probe("cold array", 4096, || cold(black_box(true))), Over);
        assert_eq!(
            probe("single small frame", 4096, || recurse(black_box(0))),
            Pass
        );
        assert_eq!(
            probe("eight recursive calls", 4096, || recurse(black_box(8))),
            Over
        );
    } else {
        assert_eq!(
            probe("unsupported stack", 4096, || cold(false)),
            Inconclusive
        );
    }
}
