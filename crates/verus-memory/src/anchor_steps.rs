// A successful CAS preserves the anchor and at least one other owner.
// The slow path serializes with upgrade if this could be the last owner.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures out.is_some() == (previous > 2),
        out.is_some() ==> out.unwrap() + 1 == previous && out.unwrap() >= 2,
))]
fn shared_release(previous: usize) -> Option<usize> {
    if previous > 2 {
        Some(previous - 1)
    } else {
        None
    }
}

macro_rules! release_attempt {
    ($previous:expr, $next:ident, $cas:expr) => {
        match shared_release($previous) {
            None => false,
            Some($next) => $cas.is_ok(),
        }
    };
}

// The successful CAS has already consumed one physical credit.
// Suppress Drop exactly on that branch. Both failure modes return the
// original handle so the caller can serialize with weak upgrades.
#[allow(unused_macros)]
macro_rules! release_handle {
    ($owner:expr, $previous:expr, $next:ident, $cas:expr, $spent:ident => $consume:expr $(,)?) => {{
        if release_attempt!($previous, $next, $cas) {
            let $spent = $owner;
            $consume;
            Ok(())
        } else {
            Err($owner)
        }
    }};
}
