// Revisions never wrap. Committing the last representable revision
// simultaneously seals the event, so exhausted subscribers cannot wait.
macro_rules! version_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn advance(revision: u64, closed: bool) -> (u64, bool, bool) {
                if closed || revision == u64::MAX {
                    (revision, true, false)
                } else {
                    let next = revision + 1;
                    (next, next == u64::MAX, true)
                }
            }

            // Outer None means register or keep waiting. Some(None) is EOF.
            fn observe(revision: u64, closed: bool, seen: &mut u64) -> Option<Option<u64>> {
                if *seen < revision {
                    *seen = revision;
                    Some(Some(revision))
                } else if closed {
                    Some(None)
                } else {
                    None
                }
            }
        }
    };
}
