// The logical count is distinct from Strong's physical header.
#[cfg_attr(verus_only, verus_verify)]
const READ: Ordering = Ordering::Relaxed;
#[cfg_attr(verus_only, verus_verify)]
const CLAIM: Ordering = Ordering::Relaxed;
#[cfg_attr(verus_only, verus_verify)]
const DEBIT: Ordering = Ordering::AcqRel;

#[cfg_attr(verus_only, verus_verify)]
struct Node<T> {
    count: AtomicUsize,
    value: T,
}
