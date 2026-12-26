// The CAS is attempted only for a valid successor. On contention the
// caller keeps the existing release right and uses the observed count.
macro_rules! group_update {
    ($seen:expr, $step:ident, $next:ident, $cas:expr) => {
        match $step($seen) {
            None => None,
            Some($next) => Some($cas),
        }
    };
}

macro_rules! group_steps {
    ($emit:ident) => {
        $emit! {
            fn retire_once(retired: &mut bool) -> bool {
                if *retired {
                    false
                } else {
                    *retired = true;
                    true
                }
            }
        }
    };
}
