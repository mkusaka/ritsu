// Evaluate the anchor retain first. A panic there must not leave a
// provisional payload credit visible to a concurrent fast release.
macro_rules! upgrade_pair {
    ($slot:expr, $payload:ident, $anchor:expr, $retain:expr) => {{
        match ($slot).as_ref() {
            None => None,
            Some($payload) => {
                let root = $anchor;
                let owner = $retain;
                Some((root, owner))
            }
        }
    }};
}

// Preserve the detached credit through the unlock. Its destructor may
// re-enter the same anchor via a Weak handle.
macro_rules! detach_then_unlock {
    ($count:expr, $slot:expr, $unlock:expr, $last:ident => $finish:expr $(,)?) => {{
        let remaining = $count;
        let $last = detach_last($slot, remaining);
        $unlock;
        $finish
    }};
}

// A fast debit is terminal. Only its returned, still-live credit can
// enter the locked path, including if a weak upgrade won in between.
macro_rules! release_or_lock {
    ($probe:expr, $done:expr, $active:ident => $locked:expr $(,)?) => {{
        match $probe {
            Ok(()) => $done,
            Err($active) => $locked,
        }
    }};
}
