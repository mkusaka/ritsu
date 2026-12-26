// The counter stores the first ID that has never been issued. MAX is
// a permanent exhaustion sentinel. A failed CAS grants no identity.
macro_rules! issue_id {
    ($id:expr, $next:ident, $cas:expr) => {
        if $id == usize::MAX {
            Ok(None)
        } else {
            let $next = $id + 1;
            match $cas {
                Ok(_) => Ok(Some($id)),
                Err(actual) => Err(actual),
            }
        }
    };
}
