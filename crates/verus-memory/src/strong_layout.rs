// The header and payload share the same allocation. The verifier uses
// a permissioned atomic in the same field position.
macro_rules! strong_layout {
    ($emit:ident) => {
        $emit! {
            struct Allocation<T> {
                owners: AtomicUsize,
                value: T,
            }
        }
    };
}

// One owner supplies both the counted header and the pointer passed to
// the finalizer. Verus adds a borrow permission, atomic resources and
// a projection from the weak-atomic result to the previous count.
macro_rules! release_owner {
    (@debit $counter:expr, $n:literal, $order:ident, []) => {
        $counter.fetch_sub($n, $order)
    };
    (@debit $counter:expr, $n:literal, $order:ident, [$count:expr]) => {
        $counter.fetch_sub($count, $n)
    };
    (@debit $counter:expr, $n:literal, $order:ident, [$view:expr, $rel:expr, $count:expr]) => {
        $counter.fetch_sub_wrapping($n, $order, $view, $rel, $count)
    };
    ($owner:expr, $raw:ident, $last:expr $(,)?) => {
        release_owner!($owner, $raw, [], [], previous => previous, $last, ())
    };
    ($owner:expr, $raw:ident, [$($loan:expr),*], [$($permission:expr),*],
        $receipt:ident => $previous:expr, $last:expr, $other:expr) => {{
        let owner = $owner;
        let $raw = owner.as_ptr();
        let $receipt = release_owner!(@debit owner.allocation($($loan),*).owners, 1, RELEASE, [$($permission),*]);
        if owns_allocation($previous) {
            $last
        } else {
            $other
        }
    }};
}

// A failed retain and a failed fast debit observe with the same order.
// The SC projection uses a leading permission instead of ordering
// arguments. The weak projection adds three trailing permissions.
#[allow(unused_macros)] // Drop-only clients only exercise release_owner.
macro_rules! owner_cas {
    (retain $owners:expr, $previous:expr, $permissions:tt) => {
        retain_attempt!(
            $previous,
            next,
            owner_cas!(@apply $owners, $previous, next, RETAIN, $permissions)
        )
    };
    (release $owners:expr, $previous:expr, $next:expr, $permissions:tt) => {
        owner_cas!(@apply $owners, $previous, $next, RELEASE, $permissions)
    };
    (@apply $owners:expr, $previous:expr, $next:expr, $order:ident, [$count:expr]) => {
        $owners.compare_exchange($count, $previous, $next)
    };
    (@apply $owners:expr, $previous:expr, $next:expr, $order:ident, [$($arg:expr),*]) => {
        $owners.compare_exchange($previous, $next, $order, OBSERVE $(, $arg)*)
    };
}

// The weak atomic returns a result and two receipts. The SC and Rust
// projections bind just the result. Only a successful CAS mints a
// new handle. Exhaustion and retries never transfer ownership.
#[allow(unused_macros)]
macro_rules! clone_attempt {
    ($count:expr, $current:ident, $permissions:tt, $receipt:pat => $reply:expr,
        $exhausted:expr, $retry:expr, $mint:expr $(,)?) => {{
        match owner_cas!(retain $count, $current, $permissions) {
            None => $exhausted,
            Some($receipt) => {
                if refresh_word!($current, $reply).is_some() {
                    $mint
                } else {
                    $retry
                }
            }
        }
    }};
}

// Both permissioned atomics return receipts alongside the counter.
// Bind those without changing the initial count or payload placement.
macro_rules! owner_init {
    (@bind $owners:ident, [], $init:expr) => { let $owners = $init; };
    (@bind $owners:ident, [$($receipt:ident),+], $init:expr) => {
        let ($owners, $($receipt),+) = $init;
    };
    ($value:expr, [$($receipt:ident),*]) => {{
        owner_init!(@bind owners, [$($receipt),*], AtomicUsize::new(1));
        (Allocation { owners, value: $value } $(, $receipt)*)
    }};
}

macro_rules! owner_value {
    ($owner:expr, [$($loan:expr),*]) => {
        &$owner.allocation($($loan),*).value
    };
}

#[allow(unused_macros)]
macro_rules! owner_count {
    (@read $counter:expr, [sc $permission:expr]) => {
        $counter.load($permission)
    };
    (@read $counter:expr, [$($arg:expr),*]) => {
        $counter.load(COUNT_READ $(, $arg)*)
    };
    ($owner:expr, [$($loan:expr),*], $args:tt) => {
        owner_count!(@read $owner.allocation($($loan),*).owners, $args)
    };
}

// A fresh credit follows the exact original pointer, including provenance.
#[allow(unused_macros)]
macro_rules! cloned_owner {
    ($kind:ident, $source:expr, $credit:expr) => {
        $kind {
            ptr: $source.ptr,
            ownership: $credit,
        }
    };
}

// Preserve the allocated pointer and its provenance in the handle.
#[allow(unused_macros)]
macro_rules! owner_pointer {
    (new $raw:expr) => {
        core::ptr::NonNull::new($raw).unwrap()
    };
    (raw $ptr:expr) => {
        $ptr.as_ptr()
    };
}
