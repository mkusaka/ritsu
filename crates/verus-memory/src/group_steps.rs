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

// Under the lookup lock, a retired entry cannot acquire either kind
// of credit. Complete every fallible physical hold before admission.
#[allow(unused_macros)]
macro_rules! group_claim {
    ($entry:ident, $hold:expr, $key:ident) => {
        group_claim!(
            @steps $entry.retired,
            arena = $hold,
            node = $entry.node.clone(),
            () = node.retain(),
            Claim { $key, node, arena },
        )
    };
    (@steps $retired:expr, $arena:ident = $hold:expr, $node:ident = $clone:expr,
     $ticket:pat = $retain:expr, $finish:expr $(,)?) => {{
        if $retired {
            None
        } else {
            let $arena = $hold;
            let $node = $clone;
            let $ticket = $retain;
            Some($finish)
        }
    }};
}

// Evaluate the arena expression only on the last release. End the
// removal statement before returning an entry to its destructor so a
// temporary lock guard cannot survive into user code.
#[allow(unused_macros)]
macro_rules! group_remove {
    ($right:expr, $arena:expr) => {
        group_remove!(@steps $right, key, $arena.remove(key))
    };
    (@steps $right:expr, $key:ident, $remove:expr) => {
        match $right {
            None => None,
            Some($key) => {
                let removed = $remove;
                Some(removed)
            }
        }
    };
}
