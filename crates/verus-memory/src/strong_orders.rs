// Retention borrows an existing owner. Physical release acquires the
// preceding owners' views before destruction.
#[cfg_attr(verus_only, verus_verify)]
const RETAIN: Ordering = Ordering::Relaxed;
#[cfg_attr(verus_only, verus_verify)]
const RELEASE: Ordering = Ordering::AcqRel;
#[cfg_attr(verus_only, verus_verify)]
const OBSERVE: Ordering = Ordering::Relaxed;
#[cfg_attr(verus_only, verus_verify)]
const COUNT_READ: Ordering = Ordering::Acquire;
