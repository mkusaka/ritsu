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
